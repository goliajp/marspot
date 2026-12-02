#!/usr/bin/env bash
#
# A window closed while the app keeps running is gone for good, and a
# quit keeps every window it closes.
#
# Two windows, a 2-pane one and a 1-pane one.
#
# Close the second window, then the first (the last close quits):
#   1. The second window's session ends when its window closes; the
#      first window's two stay through the quit.
#   2. The relaunch reattaches those two and opens one window: the
#      closed window does not come back.
#   3. A silent update (a core swap) opens no window and leaves the
#      sessions as they were.
#
# Quit outright with both windows open:
#   4. Every session survives and both windows come back, reattached.
#
# The red button cannot be pressed from a script, so the shell presses
# it for itself in a given order (`MARSPOT_DEV_CLOSE_SEQUENCE`).
#
# Sandbox-only: MARSPOT_STATE_DIR is redirected and the installed app
# is never touched.  Exits 0 on pass, non-zero on the first failure.

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"

RUNLOG="$(dev_run_log test-close-order)"
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
SHELL_BIN="$ROOT/target/release/marspot-shell"
CORE_BIN="$ROOT/target/release/marspot-core"
SESSION_BIN="$ROOT/target/release/marspot-session"
TREE="$MARSPOT_STATE_DIR/binaries"

fail() {
  echo "FAIL: $*"
  echo "  --- last 40 lines of $APPLOG:"
  tail -40 "$APPLOG" 2>/dev/null | sed 's/^/    /'
  exit 1
}

cleanup() { dev_kill_shell_core; }
trap cleanup EXIT

if [[ ! -x "$SHELL_BIN" || ! -x "$CORE_BIN" || ! -x "$SESSION_BIN" ]]; then
  echo "==> building release binaries"
  ( cd "$ROOT" && cargo build --release \
      --bin marspot-shell --bin marspot-core --bin marspot-session 2>&1 | tail -3 )
fi

wait_for() { # tag, seconds
  local tag="$1" secs="$2" i
  for (( i = 0; i < secs * 10; i++ )); do
    grep -q "$tag" "$APPLOG" 2>/dev/null && return 0
    sleep 0.1
  done
  return 1
}

# Every live session's pid, from the registry entries.
session_pids() {
  python3 - "$MARSPOT_STATE_DIR" <<'PY'
import pathlib, re, sys
root = pathlib.Path(sys.argv[1]) / 'sessions'
out = []
for entry in sorted(root.glob('*/entry.toml')):
    text = entry.read_text()
    sid = re.search(r'^id = (\d+)', text, re.M)
    pid = re.search(r'^pid = (\d+)', text, re.M)
    if sid and pid:
        out.append(f'{sid.group(1)}:{pid.group(1)}')
print(' '.join(out))
PY
}

all_alive() { # "sid:pid sid:pid …"
  local pair pid
  for pair in $1; do
    pid="${pair#*:}"
    kill -0 "$pid" 2>/dev/null || return 1
  done
  return 0
}

seed_two_windows() {
  cleanup
  dev_wipe_state
  rm -rf "$MARSPOT_STATE_DIR/sessions" "$MARSPOT_STATE_DIR/retired" "${TREE:?}"
  mkdir -p "$MARSPOT_STATE_DIR/logs"
  rm -f "$APPLOG"
  > "$RUNLOG"
  # sid 0 = every pane spawns fresh, which is what makes the pids new
  python3 - "$MARSPOT_STATE_DIR" <<'PY' || exit 1
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1]); d.mkdir(parents=True, exist_ok=True)
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
def pane(sid=0): return struct.pack('<Q', sid) + s('') + s('')
body  = struct.pack('<II', 0xA5505010, 2)
body += struct.pack('<HH', 0, 2)
body += struct.pack('<HHHH', 2, 1, 0, 2) + pane() + pane()
body += struct.pack('<HHHH', 1, 1, 0, 1) + pane()
(d / 'shell-state.bin').write_bytes(body)
frames  = struct.pack('<IIH', 0xA5505011, 2, 2)
frames += struct.pack('<Idddd', 0, 100.0, 400.0, 900.0, 600.0)
frames += struct.pack('<Idddd', 0, 1050.0, 400.0, 700.0, 500.0)
(d / 'window-state.bin').write_bytes(frames)
PY
}

launch() { # [VAR=value ...]
  MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" \
    env "$@" nohup "$SHELL_BIN" >>"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
  disown
}

count() { # tag
  local n
  n=$(grep -c $'\t'"$1"$'\t' "$APPLOG" 2>/dev/null)
  echo "${n:-0}"
}

# How many windows the saved layout and the saved geometry hold.
saved_windows() {
  python3 - "$MARSPOT_STATE_DIR" <<'PY'
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1])
layout = (d / 'shell-state.bin').read_bytes()
frames = (d / 'window-state.bin').read_bytes()
print(struct.unpack_from('<H', layout, 10)[0], struct.unpack_from('<H', frames, 8)[0])
PY
}

windows_painted() {
  grep 'WINDOW_FIRST_FRAME' "$APPLOG" | grep -o 'window_id=[0-9]*' | sort -u | grep -c 'window_id='
}

quit_to_resident() { # label
  wait_for SHELL_QUIT_CLEANUP 60 || fail "[$1] the app never quit"
  sleep 2
  RESIDENT="$(dev_shell_pid)"
  [[ -n "$RESIDENT" ]] || fail "[$1] the shell exited with sessions kept"
  wait_for SHELL_RESIDENT 10 || fail "[$1] the shell did not become a resident"
  sleep 1
  [[ -z "$(dev_windows_of "$RESIDENT")" ]] || fail "[$1] the resident shell still has a window"
  [[ -z "$(dev_core_pids)" ]] || fail "[$1] a core is still running after the quit"
}

relaunch() { # label
  rm -f "$APPLOG"
  launch
  wait_for HELLO_ACK 40 || fail "[$1] the relaunch never got its core"
  sleep 6
  [[ "$(dev_shell_pid)" == "$RESIDENT" ]] \
    || fail "[$1] the relaunch is another process ($(dev_shell_pid)), not the resident $RESIDENT"
}

no_window_came_back() { # label
  (( $(count WINDOW_RESTORE) == 0 )) || fail "[$1] L1 was asked to reopen a saved window"
  (( $(count WINDOW_RESTORED) == 0 )) || fail "[$1] a saved window was assembled"
  (( $(windows_painted) == 1 )) || fail "[$1] $(windows_painted) windows painted, wanted 1"
  [[ "$(saved_windows)" == "1 1" ]] || fail "[$1] saved layout/geometry windows: $(saved_windows)"
}

close_one_then_restart_and_update() {
  local label="close the second window, then the first"
  echo
  echo "════ $label; relaunch; silent update ════"
  seed_two_windows
  launch MARSPOT_DEV_CLOSE_SEQUENCE=2,1
  wait_for WINDOW_RESTORED 40 || fail "[$label] the second window never assembled"
  sleep 1
  local before
  before="$(session_pids)"
  (( $(wc -w <<<"$before") == 3 )) || fail "[$label] expected 3 sessions, got [$before]"
  all_alive "$before" || fail "[$label] a session was already dead before we started"
  echo "==> sessions before the closes: $before"

  wait_for "closed one window; app keeps running" 60 || fail "[$label] the second window never closed"
  quit_to_resident "$label"
  grep $'\tWINDOW_CLOSED\t' "$APPLOG" | grep -q $'\tpanes_ended=1' \
    || fail "[$label] the core did not end the closed window's pane"

  local kept pair gone="" i
  # the closed window's session dir goes a moment after its process
  for (( i = 0; i < 100; i++ )); do
    kept="$(session_pids)"
    (( $(wc -w <<<"$kept") <= 2 )) && break
    sleep 0.1
  done
  (( $(wc -w <<<"$kept") == 2 )) || fail "[$label] expected the first window's 2 sessions, got [$kept]"
  for pair in $kept; do
    [[ " $before " == *" $pair "* ]] || fail "[$label] session $pair was not there before the closes"
  done
  for pair in $before; do
    [[ " $kept " == *" $pair "* ]] || gone="$gone $pair"
  done
  [[ -n "$gone" ]] || fail "[$label] no session ended with the closed window"
  [[ -s "$MARSPOT_STATE_DIR/closed-windows.bin" ]] \
    || fail "[$label] L1 did not write the closed window's key down"
  ! all_alive "$gone" || fail "[$label] the closed window's session [$gone] still runs"
  [[ "$(saved_windows)" == "1 1" ]] || fail "[$label] saved layout/geometry windows after the quit: $(saved_windows)"
  echo "==> the closed window's session ended; the first window's two kept through the quit"

  relaunch "$label"
  no_window_came_back "relaunch"
  [[ "$(session_pids)" == "$kept" ]] || fail "[relaunch] sessions changed: [$kept] -> [$(session_pids)]"
  (( $(grep -c 'L3_REATTACHED' "$APPLOG") >= 2 )) || fail "[relaunch] the kept sessions were not reattached"
  echo "==> relaunch: one window, the two kept sessions reattached"

  mkdir -p "$TREE/pending"
  cp "$CORE_BIN" "$TREE/pending/marspot-core"
  "$SHELL_BIN" --trigger >/dev/null
  wait_for $'\tUPDATE_STABLE\t' 300 || fail "[update] the silent update never became stable"
  sleep 4
  no_window_came_back "update"
  (( $(count WINDOW_RESTORE_IGNORED) == 0 )) \
    || fail "[update] the new core held a record of a window L1 does not have"
  [[ "$(session_pids)" == "$kept" ]] || fail "[update] sessions changed: [$kept] -> [$(session_pids)]"
  all_alive "$kept" || fail "[update] a kept session died over the swap"
  ! all_alive "$gone" || fail "[update] the closed window's session came back"
  echo "==> silent update: one window, the same two sessions"
  cleanup
}

quit_with_both_open() {
  local label="quit outright with both windows open"
  echo
  echo "════ $label ════"
  seed_two_windows
  launch MARSPOT_DEV_QUIT_AFTER_PAINT=2
  wait_for WINDOW_RESTORED 40 || fail "[$label] the second window never assembled"
  sleep 3
  local before
  before="$(session_pids)"
  (( $(wc -w <<<"$before") == 3 )) || fail "[$label] expected 3 sessions, got [$before]"
  quit_to_resident "$label"
  all_alive "$before" || fail "[$label] sessions died with the app"
  rm -f "$APPLOG"
  launch
  wait_for WINDOW_RESTORED 40 || fail "[$label] the second window did not come back"
  sleep 3
  [[ "$(dev_shell_pid)" == "$RESIDENT" ]] || fail "[$label] the relaunch is not the resident $RESIDENT"
  [[ "$(session_pids)" == "$before" ]] \
    || fail "[$label] session pids changed: before [$before] after [$(session_pids)]"
  (( $(grep -c 'L3_REATTACHED' "$APPLOG") >= 3 )) || fail "[$label] not every session reattached"
  (( $(windows_painted) >= 2 )) || fail "[$label] only $(windows_painted) window(s) came back"
  echo "==> both windows back, all 3 sessions reattached, same pids"
  cleanup
}

close_one_then_restart_and_update
quit_with_both_open

echo
echo "PASS — a window closed while the app runs ends its sessions and never"
echo "       comes back over a relaunch or a silent update; a quit keeps"
echo "       both windows and all three sessions."
