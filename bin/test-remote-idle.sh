#!/usr/bin/env bash
# bin/test-remote-idle.sh — switching remote access on costs the app
# nothing while no device is connected.
#
# Measures a sandbox window of four idle panes twice, as
# bin/test-idle-wakeups.sh does: with remote access off, then on with no
# device.  The shell, core and sessions must wake as often in both (the
# remote process holds no subscription without a device), and the remote
# process itself, measured alone, must not wake on a clock.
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

rc=0
for c in 1 2 3; do
  if [[ $off == "$c" || $on == "$c" ]]; then rc=$c; break; fi
done
if (( rc == 0 )); then
  python3 - "$OUT/off.json" "$OUT/on.json" "$MAX_GAP" <<'PY'
import json, sys
off, on = (json.load(open(p))["readings"][0]["intr_wakeups_per_sec"] for p in sys.argv[1:3])
gap = float(sys.argv[3])
print(f"shell, core and sessions: {off:.2f} wake-ups/s with remote access off, {on:.2f} on with no device")
sys.exit(0 if on - off <= gap else 1)
PY
  rc=$?
  (( rc == 0 )) && echo "PASS: remote access with no device adds no wake-ups to the app" \
    || echo "FAIL: remote access with no device adds wake-ups to the app"
fi
rm -rf "${OUT:?}"
exit "$rc"
