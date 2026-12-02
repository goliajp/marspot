#!/usr/bin/env bash
# bin/soak-relay.sh — the relay's memory stays flat under load.
#
# Builds the relay and its load (marspot-relay-soak) in release, starts
# the relay as it is deployed (MALLOC_ARENA_MAX=2) on loopback, and runs
# the load against it for SOAK_SECONDS: one studio echoing every message,
# SOAK_DEVICES devices sending 64 B to 16 KiB messages and opening a new
# session every few hundred.  The relay prints its resident set and its
# live heap (glibc's in-use bytes) every minute.  Passes when, after a
# five-minute warm-up, the mean of the last ten minutes is within
# SOAK_GROWTH percent plus 1 MiB of the mean of the first ten, for both.
#
# Linux only (the heap reading is glibc's).  On a runner:
#   /usr/local/bin/bench-lock heavy --key marspot:relay:soak nice -n 19 bin/soak-relay.sh
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SECONDS_TOTAL="${SOAK_SECONDS:-3900}"
DEVICES="${SOAK_DEVICES:-4}"
GROWTH="${SOAK_GROWTH:-5}"
OUT="${SOAK_OUT:-$(mktemp -d /tmp/marspot-relay-soak.XXXXXX)}"
mkdir -p "$OUT"

cd "$ROOT" && cargo build --release -p marspot-relay --bins >"$OUT/build.log" 2>&1 || { tail -20 "$OUT/build.log"; echo "FAIL: build"; exit 2; }
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 30 -subj /CN=localhost \
  -addext subjectAltName=DNS:localhost -addext basicConstraints=critical,CA:FALSE \
  -keyout "$OUT/key.pem" -out "$OUT/cert.pem" >/dev/null 2>&1 || { echo "FAIL: no certificate"; exit 2; }
PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"

MALLOC_ARENA_MAX=2 "$ROOT/target/release/marspot-relay" --wt "127.0.0.1:$PORT" --ws "127.0.0.1:$PORT" \
  --cert "$OUT/cert.pem" --key "$OUT/key.pem" --stats 60 >"$OUT/relay.log" 2>&1 &
RELAY=$!
trap 'kill "$RELAY" 2>/dev/null' EXIT
sleep 1
kill -0 "$RELAY" 2>/dev/null || { cat "$OUT/relay.log"; echo "FAIL: the relay did not start"; exit 2; }

echo "soak: relay pid $RELAY on 127.0.0.1:$PORT, $DEVICES devices, ${SECONDS_TOTAL}s, logs in $OUT"
"$ROOT/target/release/marspot-relay-soak" "127.0.0.1:$PORT" "127.0.0.1:$PORT" "$OUT/cert.pem" "$DEVICES" "$SECONDS_TOTAL" >"$OUT/soak.log" 2>&1
load=$?
tail -2 "$OUT/soak.log"
(( load == 0 )) || { echo "FAIL: the load stopped (exit $load)"; exit 1; }

python3 - "$OUT/relay.log" "$SECONDS_TOTAL" "$GROWTH" <<'PY'
import re, sys
rows = []
for line in open(sys.argv[1]):
    m = re.match(r"stats t=(\d+)s rss_kib=(\d+) heap_bytes=(\d+) .* joined=(\d+) bytes=(\d+)", line)
    if m:
        rows.append(tuple(int(x) for x in m.groups()))
total, growth = int(sys.argv[2]), float(sys.argv[3]) / 100
first = [r for r in rows if 300 <= r[0] < 900]
last = [r for r in rows if r[0] >= total - 600]
if len(first) < 5 or len(last) < 5:
    print(f"FAIL: too few readings ({len(first)} early, {len(last)} late)")
    sys.exit(2)
mean = lambda rs, i: sum(r[i] for r in rs) / len(rs)
ok = True
for name, i, scale, unit in (("rss", 1, 1, "KiB"), ("live heap", 2, 1024, "KiB")):
    a, b = mean(first, i) / scale, mean(last, i) / scale
    flat = b <= a * (1 + growth) + 1024
    ok &= flat
    print(f"{name}: {a:.0f} {unit} in minutes 5-15, {b:.0f} {unit} in the last ten ({(b - a) / a * 100:+.1f}%) {'flat' if flat else 'GROWING'}")
end = rows[-1]
print(f"relay: {end[3]} sessions joined, {end[4] / 2**20:.0f} MiB forwarded, {len(rows)} readings")
print("PASS" if ok else "FAIL: the relay's memory grows")
sys.exit(0 if ok else 1)
PY
