#!/usr/bin/env bash
# bin/soak-relay.sh — the relay's memory stays flat under load.
#
# Builds the relay and its load (marspot-relay-soak) in release, starts
# the relay as it is deployed (MALLOC_ARENA_MAX=2) on loopback, and runs
# the load against it for SOAK_SECONDS: one studio echoing every message,
# SOAK_DEVICES devices sending 64 B to 16 KiB messages and opening a new
# session every few hundred, and next to them a round every few seconds
# through the other paths (a route nobody holds, a burst past a route's
# session cap at a studio that joins nobody, devices leaving while they
# wait, a message over the size cap, a device that does not read).  The
# relay prints its resident set and its live heap (glibc's in-use bytes)
# every minute.
#
# Passes when, for both, the straight line fitted through the readings
# of the last SOAK_WINDOW seconds (30 minutes) rises by at most
# SOAK_GROWTH percent of their mean plus SOAK_FLOOR_KIB per hour.
#
# Every party runs from loopback, one source address to the relay, so
# the relay is started with per-source shares as large as its global
# caps.
#
# Linux only (the heap reading is glibc's).  On a runner:
#   /usr/local/bin/bench-lock heavy --key marspot:relay:soak nice -n 19 bin/soak-relay.sh
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SECONDS_TOTAL="${SOAK_SECONDS:-3900}"
DEVICES="${SOAK_DEVICES:-4}"
WINDOW="${SOAK_WINDOW:-1800}"
GROWTH="${SOAK_GROWTH:-2}"
FLOOR="${SOAK_FLOOR_KIB:-256}"
OUT="${SOAK_OUT:-$(mktemp -d /tmp/marspot-relay-soak.XXXXXX)}"
mkdir -p "$OUT"

cd "$ROOT" && cargo build --release -p marspot-relay -p marspot-relay-tools --bins >"$OUT/build.log" 2>&1 || { tail -20 "$OUT/build.log"; echo "FAIL: build"; exit 2; }
"$ROOT/bin/_relay-cert.sh" "$OUT" || { echo "FAIL: no certificate"; exit 2; }
PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"

MALLOC_ARENA_MAX=2 "$ROOT/target/release/marspot-relay" --wt "127.0.0.1:$PORT" --ws "127.0.0.1:$PORT" \
  --cert "$OUT/cert.pem" --key "$OUT/key.pem" --per-source 100000:4096:256 --stats 60 >"$OUT/relay.log" 2>&1 &
RELAY=$!
trap 'kill "$RELAY" 2>/dev/null' EXIT
sleep 1
kill -0 "$RELAY" 2>/dev/null || { cat "$OUT/relay.log"; echo "FAIL: the relay did not start"; exit 2; }

echo "soak: relay pid $RELAY on 127.0.0.1:$PORT, $DEVICES devices, ${SECONDS_TOTAL}s, logs in $OUT"
"$ROOT/target/release/marspot-relay-soak" "127.0.0.1:$PORT" "127.0.0.1:$PORT" "$OUT/cert.pem" "$DEVICES" "$SECONDS_TOTAL" >"$OUT/soak.log" 2>&1
load=$?
tail -2 "$OUT/soak.log"
(( load == 0 )) || { echo "FAIL: the load stopped (exit $load)"; exit 1; }

python3 - "$OUT/relay.log" "$SECONDS_TOTAL" "$WINDOW" "$GROWTH" "$FLOOR" <<'PY'
import re, sys
rows = []
for line in open(sys.argv[1]):
    m = re.match(r"stats t=(\d+)s rss_kib=(\d+) heap_bytes=(\d+) .* joined=(\d+) bytes=(\d+) offline=(\d+) refused=(\d+)", line)
    if m:
        rows.append(tuple(int(x) for x in m.groups()))
total, window, growth, floor = int(sys.argv[2]), int(sys.argv[3]), float(sys.argv[4]) / 100, float(sys.argv[5])
last = [r for r in rows if r[0] >= total - window]
first = [r for r in rows if 300 <= r[0] < 900]
if len(last) < window // 120 or len(first) < 5:
    print(f"FAIL: too few readings ({len(last)} in the last {window}s, {len(first)} in minutes 5-15)")
    sys.exit(2)

def fit(xs, ys):
    n = len(xs)
    mx, my = sum(xs) / n, sum(ys) / n
    return sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sum((x - mx) ** 2 for x in xs), my

ok = True
for name, i, scale in (("rss", 1, 1), ("live heap", 2, 1024)):
    slope, mean = fit([r[0] for r in last], [r[i] / scale for r in last])
    per_hour = slope * 3600
    allowed = mean * growth + floor
    early = sum(r[i] / scale for r in first) / len(first)
    flat = per_hour <= allowed
    ok &= flat
    print(f"{name}: mean {mean:.0f} KiB over the last {window // 60} min, slope {per_hour:+.0f} KiB/h "
          f"(allowed {allowed:.0f}); minutes 5-15 mean {early:.0f} KiB; {'flat' if flat else 'GROWING'}")
end = rows[-1]
print(f"relay: {end[3]} sessions joined, {end[4] / 2**20:.0f} MiB forwarded, {end[5]} offline, {end[6]} refused, {len(rows)} readings")
print("PASS" if ok else "FAIL: the relay's memory grows")
sys.exit(0 if ok else 1)
PY
