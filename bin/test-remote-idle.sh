#!/usr/bin/env bash
# bin/test-remote-idle.sh — switching remote access on costs the app
# nothing while no device is connected.
#
# Measures a sandbox window of four idle panes three times, as
# bin/test-idle-wakeups.sh does: with remote access off, then on with no
# device, then on and registered with a relay (marspot-relay on loopback)
# with no device.  The shell, core and sessions must wake as often in
# all three (the remote process holds no subscription without a device),
# and the remote process itself, measured alone, must not wake on a
# clock: its standing connection to the relay is a ping every few
# minutes.
#
# Exit codes as bin/measure-idle-marspot.sh: 0 pass, 1 over budget on a
# quiet host, 2 no reading, 3 the host was busy.
#
# Opens a real window, so it runs on the runner:
#   bin/test-e2e-remote.sh test-remote-idle.sh
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

export IDLE_COLS=2 IDLE_ROWS=2 IDLE_SETTLE="${IDLE_SETTLE:-110}" IDLE_WINDOW=30 IDLE_READINGS=1
export IDLE_WAKEUP_BUDGET="${IDLE_WAKEUP_BUDGET:-1.2}"
# what the two readings of the app may differ by: the measured spread of
# one idle window at rest is a few tenths
MAX_GAP="${REMOTE_IDLE_MAX_GAP:-0.3}"
OUT="$(mktemp -d /tmp/marspot-remote-idle.XXXXXX)"

echo "════ remote access off ════"
IDLE_JSON="$OUT/off.json" "$ROOT/bin/measure-idle-marspot.sh"
off=$?
echo "════ remote access on, no device ════"
IDLE_REMOTE=1 IDLE_JSON="$OUT/on.json" "$ROOT/bin/measure-idle-marspot.sh"
on=$?
echo "════ remote access on, registered with a relay, no device ════"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 -subj /CN=localhost \
  -addext subjectAltName=DNS:localhost -addext basicConstraints=critical,CA:FALSE \
  -keyout "$OUT/key.pem" -out "$OUT/cert.pem" >/dev/null 2>&1 || { echo "no certificate for the relay"; exit 2; }
RELAY_AT="127.0.0.1:$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
"$ROOT/target/release/marspot-relay" --wt "$RELAY_AT" --ws "$RELAY_AT" --cert "$OUT/cert.pem" --key "$OUT/key.pem" \
  >"$OUT/relay.log" 2>&1 < /dev/null &
RELAY_PID=$!
IDLE_REMOTE=1 IDLE_REMOTE_RELAY="$RELAY_AT" IDLE_JSON="$OUT/relay.json" "$ROOT/bin/measure-idle-marspot.sh"
relay=$?
kill "$RELAY_PID" 2>/dev/null

rc=0
for c in 1 2 3; do
  if [[ $off == "$c" || $on == "$c" || $relay == "$c" ]]; then rc=$c; break; fi
done
if (( rc == 0 )); then
  python3 - "$OUT/off.json" "$OUT/on.json" "$OUT/relay.json" "$MAX_GAP" <<'PY'
import json, sys
off, on, relay = (json.load(open(p))["readings"][0]["intr_wakeups_per_sec"] for p in sys.argv[1:4])
gap = float(sys.argv[4])
print(f"shell, core and sessions: {off:.2f} wake-ups/s with remote access off, {on:.2f} on with no device, {relay:.2f} on with a relay and no device")
sys.exit(0 if max(on, relay) - off <= gap else 1)
PY
  rc=$?
  (( rc == 0 )) && echo "PASS: remote access with no device adds no wake-ups to the app" \
    || echo "FAIL: remote access with no device adds wake-ups to the app"
fi
rm -rf "${OUT:?}"
exit "$rc"
