# shellcheck shell=bash
# bin/_panel-wheel.sh — the last run of bin/test-panel-behaviour.sh:
# a real wheel event moves an open panel's content the way it moves a
# pane, and as many rows.  Sourced; uses that script's fail, wait_for,
# cleanup and paths.
#
# The shell turns the wheel itself (`wheel:<lines>` in the file
# MARSPOT_DEV_INPUT names): a scroll-wheel CGEvent in lines, made in the
# process and never posted to the system, sent to the window as an
# NSEvent, so it goes through the view's scrollWheel: and the delta the
# core gets is AppKit's.  The core logs each wheel event with where the
# settings panel's content and the pane's view were before and after
# (DEV_WHEEL).  In a window short enough that the settings panel
# scrolls: two lines down take the panel's content toward its bottom,
# then one line up -- a positive delta -- must take it back toward its
# top, by the rows the wheel is worth, and still short of the top.  With
# the panel closed, the same line up must take the pane that many rows
# into its history.

cleanup
dev_wipe_state
rm -rf "$MARSPOT_STATE_DIR/sessions" "$MARSPOT_STATE_DIR/retired"
mkdir -p "$MARSPOT_STATE_DIR/logs"
rm -f "$APPLOG"
WHEEL_INPUT="$MARSPOT_STATE_DIR/dev-input"
python3 - "$MARSPOT_STATE_DIR" <<'PY' || exit 1
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1])
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
body = struct.pack('<II', 0xA5505010, 2) + struct.pack('<HH', 0, 1)
body += struct.pack('<HHHH', 1, 1, 0, 1) + struct.pack('<Q', 0) + s('') + s('')
(d / 'shell-state.bin').write_bytes(body)
frames = struct.pack('<IIH', 0xA5505011, 2, 1) + struct.pack('<Idddd', 0, 100.0, 200.0, 900.0, 360.0)
(d / 'window-state.bin').write_bytes(frames)
PY
# the pane's program: four hundred lines of history, then quiet
LINES_SH="$MARSPOT_STATE_DIR/lines.sh"
printf '#!/bin/sh\nstty -echo\nseq 1 400\nexec cat > /dev/null\n' > "$LINES_SH"
chmod +x "$LINES_SH"

wheel() { printf '%s' "$1" > "$WHEEL_INPUT.tmp" && mv "$WHEEL_INPUT.tmp" "$WHEEL_INPUT"; }
wheels_logged() { # count, seconds
  local i
  for (( i = 0; i < $2 * 10; i++ )); do
    (( $(grep -ac $'\tDEV_WHEEL\t' "$APPLOG") >= $1 )) && return 0
    sleep 0.1
  done
  return 1
}

echo "==> launching for the wheel: settings open, then closed"
SHELL="$LINES_SH" MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" \
  MARSPOT_DEV_PANELS="button:settings;until:wheel-panel-done;esc" MARSPOT_DEV_INPUT="$WHEEL_INPUT" \
  nohup "$SHELL_BIN" >"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
disown
wait_for $'\tPANEL_OPEN\t' 90 || fail "the settings panel never opened for the wheel"
wheel 'wheel:-2;wheel:1'
wheels_logged 2 30 || fail "the core logged $(grep -ac $'\tDEV_WHEEL\t' "$APPLOG") of 2 wheel turns over the panel"
: > "$MARSPOT_STATE_DIR/wheel-panel-done"
wait_for $'\tPANEL_CLOSE\t' 30 || fail "the settings panel did not close after the wheel"
wheel 'wheel:1'
wheels_logged 3 30 || fail "the core logged $(grep -ac $'\tDEV_WHEEL\t' "$APPLOG") of 3 wheel turns"

echo "==> the wheel, as the window turned it and as the core took it:"
grep -aE $'\t(DEV_MENU_WHEEL|DEV_WHEEL|DEV_MENU_STEP_FAILED)\t' "$APPLOG" | cut -f7- | sed 's/^/    /'
python3 - "$APPLOG" <<'PY' || fail "a real wheel event did not move the panel and the pane alike"
import sys
def events(tag):
    out = []
    for line in open(sys.argv[1], errors='replace'):
        cols = line.rstrip('\n').split('\t')
        if len(cols) > 6 and cols[6] == tag:
            out.append(dict(c.split('=', 1) for c in cols[8:] if '=' in c))
    return out
turned, took = events('DEV_MENU_WHEEL'), events('DEV_WHEEL')
if [t['lines'] for t in turned] != ['-2', '1', '1']:
    sys.exit(f"the window turned {[t['lines'] for t in turned]}, want -2, 1, 1")
for t, k in zip(turned, took):
    if t['precise'] != '0' or k['precise'] != '0':
        sys.exit("a wheel's turn arrived as a trackpad's")
    if (float(t['delta_y']) > 0) != (int(t['lines']) > 0) or (float(k['dy']) > 0) != (int(t['lines']) > 0):
        sys.exit(f"the delta's sign is not the turn's: {t} {k}")
down, up, pane = took
f = lambda e, k: float(e[k])
if down['panel'] != 'settings' or up['panel'] != 'settings' or pane['panel'] != 'none':
    sys.exit(f"panels open at the three turns: {down['panel']} {up['panel']} {pane['panel']}")
cell = f(up, 'cell_h')
if not f(down, 'settings_y_after') > f(down, 'settings_y_before'):
    sys.exit("two lines down did not move the panel's content toward its bottom")
rows = f(up, 'rows')
if rows <= 0 or rows != f(pane, 'rows'):
    sys.exit(f"one line up is worth {rows} rows over the panel and {f(pane, 'rows')} over the pane")
start, end = f(up, 'settings_y_before'), f(up, 'settings_y_after')
if not (0 < end < start < f(up, 'settings_max') + 0.5):
    sys.exit(f"one line up took the panel from {start} to {end} px of {f(up, 'settings_max')}: want toward the top, short of it")
if abs((start - end) - rows * cell) > 0.5:
    sys.exit(f"the panel moved {(start - end) / cell} rows, the wheel is worth {rows}")
moved = int(pane['view_offset_after']) - int(pane['view_offset_before'])
if int(pane['scrollback']) == 0 or moved != int(rows):
    sys.exit(f"the pane moved {moved} rows into {pane['scrollback']} of history, the wheel is worth {rows}")
print(f"==> one line up: the panel's content {start:.0f} -> {end:.0f} px ({(start - end) / cell:g} rows toward its top),"
      f" the pane {pane['view_offset_before']} -> {pane['view_offset_after']} ({moved} rows into history)")
PY
grep -qi 'panicked' "$APPLOG" "$RUNLOG" && fail "something panicked in the wheel's run"
(( $(grep -c $'\tERROR\t' "$APPLOG") == 0 )) || fail "error line(s) in the log of the wheel's run"
