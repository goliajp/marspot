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
# wait, a message over the size cap, a device that does not read), and
# SOAK_SOURCES (40) device calls a second from new addresses (198.18.0.0
# onward, twice the relay's source cap of them in turn), so the relay's
# source table runs at its hard cap for the whole run.  The relay prints
# its resident set and its live heap (glibc's in-use bytes) every
# SOAK_EVERY seconds (10).
#
# What the new addresses exercise: each call comes on a QUIC connection
# of its own, which the relay admits for its source (its handshake rate,
# its open connections; the source is a holder while it is open), and
# then counts as one of that source's calls.  They cannot be loopback
# addresses: those are the front end to the relay, whose connections
# belong to no source.  The run therefore happens in a network namespace
# of its own where 198.18.0.0/18 is local; nothing of the machine's
# network is changed, and the namespace goes with the run.  What they do
# not exercise: TCP connections from many sources, and X-Forwarded-For.
#
# Each minute gives one value per reading: the live heap's lowest, what
# the relay holds between bursts of in-flight messages, and the resident
# set's median (its lowest is wherever glibc last gave pages back, which
# scatters by 1.9 MiB).  A leak lifts both.  Passes when, for both, the
# straight line fitted through those minute values over the last
# SOAK_WINDOW seconds (180 minutes) rises by at most SOAK_GROWTH percent
# of their mean plus SOAK_FLOOR_KIB per hour.  Their own scatter around
# that line gives the slope a standard error (widened when neighbouring
# minutes lean the same way); a run where three of those exceed the
# allowed rise cannot tell growth from noise and judges nothing (exit 2),
# so a pass or a fail always rests on a slope measured finer than the
# threshold.  Measured on a Linux runner over a 165-minute run: the
# minute medians of the resident set scatter by about 1.0 MiB and the
# heap's minute floors by about 0.1 MiB; over its last 150 minutes three
# standard errors came to 482 and 33 KiB/h against an allowed 538 and
# 348, and 665 and 41 over 120 minutes.  180 minutes leaves the resident
# set about a third of its allowed rise in hand.
#
# The echo load and the edge rounds run from 127.0.0.1, the front end to
# the relay and one source for all their calls, so the relay is started
# with per-source shares as large as its global caps; the calls from new
# addresses each stay within the default shares.  The table is judged
# too: the most sources it held at once must equal its cap (reached,
# never passed), sources other than 127.0.0.1 must have been seen
# holding a connection, and no call or connection may be refused for a
# full table, which would mean the sources holding nothing were not
# dropped.  Set SOAK_SOURCES=0 to leave it out.
#
# Warm-up: the first SECONDS_TOTAL - SOAK_WINDOW seconds (15 minutes)
# are not judged, and the verdict says so.  In them the relay's tables
# grow to their working size by design (the source table reaches its
# cap after 2 * cap / SOAK_SOURCES seconds, about 7 minutes; the
# allocator's arenas and the runtimes' buffers settle), growth that is
# bounded and stops; a leak shows as a slope over the window after it.
# Minutes 5-15 are printed for comparison only.
#
# Linux only (the heap reading is glibc's, the namespace is unshare's).
# On a runner:
#   /usr/local/bin/bench-lock heavy --key marspot:relay:soak nice -n 19 bin/soak-relay.sh
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SECONDS_TOTAL="${SOAK_SECONDS:-11700}"
DEVICES="${SOAK_DEVICES:-4}"
WINDOW="${SOAK_WINDOW:-10800}"
EVERY="${SOAK_EVERY:-10}"
GROWTH="${SOAK_GROWTH:-2}"
FLOOR="${SOAK_FLOOR_KIB:-256}"
SOURCES="${SOAK_SOURCES:-40}"
OUT="${SOAK_OUT:-$(mktemp -d /tmp/marspot-relay-soak.XXXXXX)}"
mkdir -p "$OUT"

if [[ ${1:-} != --in-namespace ]]; then
  cd "$ROOT" && cargo build --release -p marspot-relay -p marspot-relay-tools --bins >"$OUT/build.log" 2>&1 || { tail -20 "$OUT/build.log"; echo "FAIL: build"; exit 2; }
  "$ROOT/bin/_relay-cert.sh" "$OUT" || { echo "FAIL: no certificate"; exit 2; }
  SOAK_OUT="$OUT" exec unshare --map-root-user --net "$ROOT/bin/soak-relay.sh" --in-namespace
fi
ip link set lo up && ip route add local 198.18.0.0/18 dev lo || { echo "FAIL: no addresses for the new sources"; exit 2; }
PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"

MALLOC_ARENA_MAX=2 "$ROOT/target/release/marspot-relay" --wt "127.0.0.1:$PORT" --ws "127.0.0.1:$PORT" \
  --cert "$OUT/cert.pem" --key "$OUT/key.pem" --per-source 100000:4096:256 --stats "$EVERY" >"$OUT/relay.log" 2>&1 &
RELAY=$!
trap 'kill "$RELAY" 2>/dev/null' EXIT
sleep 1
kill -0 "$RELAY" 2>/dev/null || { cat "$OUT/relay.log"; echo "FAIL: the relay did not start"; exit 2; }

echo "soak: relay pid $RELAY on 127.0.0.1:$PORT, $DEVICES devices, $SOURCES new sources/s, ${SECONDS_TOTAL}s, logs in $OUT"
"$ROOT/target/release/marspot-relay-soak" "127.0.0.1:$PORT" "127.0.0.1:$PORT" "$OUT/cert.pem" "$DEVICES" "$SECONDS_TOTAL" "$SOURCES" >"$OUT/soak.log" 2>&1
load=$?
tail -2 "$OUT/soak.log"
(( load == 0 )) || { echo "FAIL: the load stopped (exit $load)"; exit 1; }

python3 - "$OUT/relay.log" "$SECONDS_TOTAL" "$WINDOW" "$GROWTH" "$FLOOR" "$EVERY" "$SOURCES" <<'PY'
import re, statistics, sys
rows = []
for line in open(sys.argv[1]):
    m = re.match(r"stats t=(\d+)s rss_kib=(\d+) heap_bytes=(\d+) .* joined=(\d+) bytes=(\d+) offline=(\d+) refused=(\d+)", line)
    if m:
        rows.append(tuple(int(x) for x in m.groups()))
total, window, growth, floor, every, sources = int(sys.argv[2]), int(sys.argv[3]), float(sys.argv[4]) / 100, float(sys.argv[5]), int(sys.argv[6]), int(sys.argv[7])
table, holders = {}, 0
for line in open(sys.argv[1]):
    if line.startswith("stats "):
        table = dict(kv.split("=", 1) for kv in line.split()[1:] if "=" in kv)
        holders = max(holders, int(table["source_holders"]))
last = [r for r in rows if r[0] >= total - window]
first = [r for r in rows if 300 <= r[0] < 900]
if len(last) < window // every // 2 or len(first) < 5:
    print(f"FAIL: too few readings ({len(last)} in the last {window}s, {len(first)} in minutes 5-15)")
    sys.exit(2)

def fit(xs, ys):
    n = len(xs)
    mx, my = sum(xs) / n, sum(ys) / n
    sxx = sum((x - mx) ** 2 for x in xs)
    slope = sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / sxx
    res = [y - my - slope * (x - mx) for x, y in zip(xs, ys)]
    ss = sum(r * r for r in res)
    # neighbours leaning the same way carry less news: widen by AR(1)
    r1 = max(0.0, sum(a * b for a, b in zip(res, res[1:])) / ss) if ss else 0.0
    return slope, my, (ss / (n - 2) / sxx * (1 + r1) / (1 - min(r1, 0.9))) ** 0.5

per = max(1, 60 // every)

def minutes(i, scale, pick):
    xs, ys = [], []
    for k in range(0, len(last) - per + 1, per):
        c = last[k:k + per]
        xs.append(sum(r[0] for r in c) / per)
        ys.append(pick([r[i] for r in c]) / scale)
    return xs, ys

ok, judged = True, True
for name, i, scale, pick, what in (("rss", 1, 1, statistics.median, "medians"), ("live heap", 2, 1024, min, "floors")):
    slope, mean, se = fit(*minutes(i, scale, pick))
    per_hour, se_hour = slope * 3600, se * 3600
    allowed = mean * growth + floor
    early = sum(r[i] / scale for r in first) / len(first)
    flat = per_hour <= allowed
    sharp = 3 * se_hour < allowed
    ok &= flat
    judged &= sharp
    print(f"{name}: minute {what} mean {mean:.0f} KiB over the last {window // 60} min, slope {per_hour:+.0f} ± {se_hour:.0f} KiB/h "
          f"(allowed {allowed:.0f}, 3 standard errors {3 * se_hour:.0f}); minutes 5-15 mean {early:.0f} KiB; "
          f"{'flat' if flat else 'GROWING'}{'' if sharp else ', too noisy to judge'}")
end = rows[-1]
print(f"relay: {end[3]} sessions joined, {end[4] / 2**20:.0f} MiB forwarded, {end[5]} offline, {end[6]} refused, {len(rows)} readings")
print(f"warm-up: the first {(total - window) // 60} min are not judged (the tables grow to their working size there by design)")
peak, cap, full, conns = (int(table[k]) for k in ("sources_peak", "source_cap", "source_refused", "connection_refused"))
print(f"source table: {table['sources']} now, at most {peak} of its cap {cap}, up to {holders} holding something at a reading (127.0.0.1 is one); "
      f"{full} calls refused for a full table or no address, {conns} connections refused at the gate")
wrong = [what for what, bad in (
    ("the source table did not run at its cap", peak != cap),
    ("no source but 127.0.0.1 was seen holding a connection", holders < 2),
    ("calls or connections were refused at the source table", full + conns != 0)) if bad]
if sources and wrong:
    print("FAIL: " + "; ".join(wrong))
    sys.exit(1)
if not judged:
    print("NO VERDICT: the readings scatter more than the allowed rise; soak longer (SOAK_SECONDS, SOAK_WINDOW)")
    sys.exit(2)
print("PASS" if ok else "FAIL: the relay's memory grows")
sys.exit(0 if ok else 1)
PY
