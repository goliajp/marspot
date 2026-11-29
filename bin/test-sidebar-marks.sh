#!/usr/bin/env bash
# bin/test-sidebar-marks.sh — the sidebar's marks beside its rows, read
# from the window's own buffers at 1x and 2x: a kept pane whose agent
# does not run has a ring round its dot, a pane not shown has a hollow
# dot, a plain pane a filled one, and the ring and the hollow dot are
# told apart by colour and by size.
#
# For each scale: a sandbox of one window of a 2 by 1 grid with three
# panes (sessions 11, 12 and 13; the third is past the grid, so not
# shown), drawn at that scale whatever the runner's screen is
# (MARSPOT_DEV_BACKING_SCALE), its sidebar opened by the menu bar's item
# (MARSPOT_DEV_MENU).  kept-panes.tsv keeps pane 11 with codex
# on account 99, which no machine has, so the keeper can never start an
# agent there; every pane's shell runs a stand-in program in front (a
# loop printing a line twice a second), so the keeper leaves pane 11 to
# its person and marks it.  No agent CLI runs.  Once the core logged the
# mark (PANE_KEPT_MARK) and drew a few frames more, both buffers of the
# window (ids logged at MARSPOT_LOG=debug) are read and measured by
# bin/_sidebar_marks_check.py: the rows must be, top to bottom, kept,
# dot, hollow.  The buffers go to target/sidebar-marks-shots/.
#
# Opens real windows: bin/test-e2e-remote.sh only.
set -uo pipefail
trap 'exit 1' HUP INT TERM

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"

BIN="${SIDEBAR_MARKS_BIN:-$ROOT/target/release}"
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
RUNLOG="$(dev_run_log test-sidebar-marks)"
SHOTS="$ROOT/target/sidebar-marks-shots"
CHECK="$ROOT/bin/_sidebar_marks_check.py"
PANE_SH="$MARSPOT_STATE_DIR/sidebar-marks-pane.sh"
DIRS="$MARSPOT_STATE_DIR/panes"

fail() {
  echo "FAIL: $*"
  grep -aE $'\t(PANE_KEPT_MARK|WINDOW_FIRST_FRAME|kept[.a-z_]*|plugin.kept[.a-z_]*)\t' "$APPLOG" 2>/dev/null | tail -12 | cut -c1-300 | sed 's/^/    /'
  pane_trees
  exit 1
}

# each pane's shell and what runs under it, with the terminal's
# foreground group: the keeper marks a pane whose front job is not its agent
pane_trees() {
  local f pid kid
  for f in "$MARSPOT_STATE_DIR"/sessions/*/entry.toml; do
    [[ -f $f ]] || continue
    pid=$(sed -n 's/^shell_child_pid = //p' "$f")
    echo "    ${f%/entry.toml}: shell $pid"
    [[ -n $pid ]] || continue
    ps -o pid=,ppid=,pgid=,tpgid=,stat=,command= -p "$pid" 2>/dev/null | sed 's/^/      /'
    for kid in $(pgrep -P "$pid" 2>/dev/null); do
      ps -o pid=,ppid=,pgid=,tpgid=,stat=,command= -p "$kid" 2>/dev/null | sed 's/^/      /'
    done
  done
}
trap dev_kill_shell_core EXIT

for b in marspot-shell marspot-core marspot-session; do
  [[ -x $BIN/$b ]] || fail "$BIN/$b is not built"
done
mkdir -p "$SHOTS" "$DIRS/a" "$DIRS/b" "$DIRS/c"

# the program in front of the shell has a process group of its own and
# the terminal, as one a person started at the prompt; it ends by itself
cat > "$PANE_SH" <<'EOF'
#!/bin/bash
set -m
bash -c 'for i in $(seq 1 300); do echo "stand-in $i"; sleep 0.5; done'
EOF
chmod +x "$PANE_SH"

wait_line() { # pattern, seconds
  local i
  for (( i = 0; i < $2 * 5; i++ )); do
    grep -aq "$1" "$APPLOG" 2>/dev/null && return 0
    sleep 0.2
  done
  return 1
}

# one window of 1000 by 700 points, a 2 by 1 grid, panes 11 and 12 in
# it and 13 past it; the second pane in use
write_state() {
  python3 - "$MARSPOT_STATE_DIR" "$DIRS" <<'PY' || fail "could not write the layout"
import struct, sys, pathlib
d, dirs = pathlib.Path(sys.argv[1]), sys.argv[2]
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
body = struct.pack('<II', 0xA5505010, 3) + struct.pack('<HH', 0, 1)
body += struct.pack('<HHHH', 2, 1, 1, 3)
for sid, sub in ((11, 'a'), (12, 'b'), (13, 'c')):
    body += struct.pack('<QB', sid, 0) + s('') + s(f'{dirs}/{sub}')
(d / 'shell-state.bin').write_bytes(body)
frames = struct.pack('<IIH', 0xA5505011, 2, 1) + struct.pack('<Idddd', 0, 80.0, 200.0, 1000.0, 700.0)
(d / 'window-state.bin').write_bytes(frames)
(d / 'kept-panes.tsv').write_text(f'\t{dirs}/a\tcodex\t99\t\t11\n')
PY
}

one_scale() {
  local scale=$1 ids id out n=0
  dev_kill_shell_core
  dev_wipe_state
  rm -rf "${MARSPOT_STATE_DIR:?}/sessions" "${MARSPOT_STATE_DIR:?}/plugins/kept"
  mkdir -p "$MARSPOT_STATE_DIR/logs"
  write_state
  env SHELL="$PANE_SH" MARSPOT_SESSION_BIN="$BIN/marspot-session" MARSPOT_CORE_BIN="$BIN/marspot-core" \
    MARSPOT_DEV_BACKING_SCALE="$scale" MARSPOT_LOG=debug MARSPOT_DEV_MENU='wait:3000;ToggleSidebar' \
    nohup "$BIN/marspot-shell" >"$RUNLOG" 2>&1 < /dev/null &
  dev_record_pid $!
  disown

  wait_line $'\tWINDOW_FIRST_FRAME\t' 60 || fail "${scale}x: the window was never drawn"
  # the sidebar starts collapsed: the menu bar's item opens it
  wait_line $'\tDEV_MENU_DONE\t' 60 || fail "${scale}x: the sidebar was never opened"
  wait_line $'\tPANE_KEPT_MARK\t.*[[:space:]]session=11[[:space:]].*marked=1' 60 || fail "${scale}x: kept pane 11 was never marked"
  grep -aqE $'\tPANE_KEPT_MARK\t.*[[:space:]]session=1[23]([[:space:]]|$)' "$APPLOG" && fail "${scale}x: a pane that is not kept was marked"
  # frames after the mark go to both buffers: the panes print twice a second
  sleep 3
  ids=$(grep -a 'create_pair' "$APPLOG" | tail -1 | grep -oE '(front|back)_id=[0-9]+' | cut -d= -f2)
  [[ -n $ids ]] || fail "${scale}x: no buffers were logged"
  for id in $ids; do
    out="$SHOTS/${scale}x-surface-$id.png"
    python3 "$ROOT/bin/_surface-png.py" "$id" "$out" || fail "${scale}x: buffer $id unread"
    python3 "$CHECK" "$out" "$scale" kept,dot,hollow | sed "s/^/  ${scale}x buffer $id: /"
    (( PIPESTATUS[0] == 0 )) || fail "${scale}x: buffer $id does not show the marks"
    n=$((n + 1))
  done
  (( n == 2 )) || fail "${scale}x: $n buffers read, want 2"
  grep -aq $'\tERROR\t' "$APPLOG" && fail "${scale}x: an error was logged"
  echo "  ok: ${scale}x"
  dev_kill_shell_core
}

echo "==> $(sw_vers -productVersion) $(sw_vers -buildVersion), load1 $(sysctl -n vm.loadavg | awk '{print $2}')"
one_scale 1
one_scale 2
echo "ALL PASS"
