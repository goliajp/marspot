#!/usr/bin/env bash
#
# The four floating panels (settings, layout, process monitor, agent
# accounts) follow one set of rules for opening, closing, owning input
# and being dragged.  The rules have unit tests; this checks that real
# presses and keys, routed the way a window's are, reach them.
#
# A script cannot press a toolbar button in the sandbox app, so the
# core plays the input itself (`MARSPOT_DEV_PANELS`, sandbox only):
# each step is queued as the events the window would have sent, at
# points read off the live layout, and handled like any others.
#
# What this asserts, from the structured log and from what the panes'
# programs were sent:
#   1. Each panel opens by its toolbar button.
#   2. A panel closes by its close button, Esc, a press outside it,
#      Cmd-W and its own button, and the log names which.
#   3. Opening a second panel closes the first; never two at once.
#      A panel shut by its close button keeps nothing lit: a leave of
#      the window right after finds nothing to clear, and reopened it
#      shows no button lit.
#   4. A header drag moves the panel by what was asked and leaves it
#      open; reopened, it is back where it started.
#   5. While a panel is open nothing reaches the panes: not a press
#      inside its frame, not the wheel, not a key, not the press that
#      dismisses it.  Each pane runs a recorder that writes down every
#      byte it is sent and asks for mouse reports; after the run it
#      holds exactly the click, wheel and key sent once the last panel
#      had closed -- which also shows the recorder records.
#   6. The settings panel is worked with the keyboard alone: Tab to
#      its close button and Enter closes it; Tab to its first switch
#      and Enter turns it off and on again; Tab to the control under
#      it and the arrows choose the next value and the one before.
#      The shortcuts panel, opened by its chord, closes the same way,
#      and so do the layout, accounts and process panels.
#      Each is a write of the settings file, logged with its row.
#   7. The app is still up, with no panic and no error logged.
#   8. In a second run, with three shadow panes under the first pane:
#      the `+N` after its title opens the helper panel, and the panel's
#      buttons deny the directory, move one pane to the window, close
#      one, and close the rest.
#
# Sandbox-only: MARSPOT_STATE_DIR is redirected and the installed app
# is never touched.  Exits 0 on pass, non-zero on the first failure.

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"

RUNLOG="$(dev_run_log test-panel-behaviour)"
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
REC_DIR="$MARSPOT_STATE_DIR/recorded"
SHELL_BIN="$ROOT/target/release/marspot-shell"
CORE_BIN="$ROOT/target/release/marspot-core"
SESSION_BIN="$ROOT/target/release/marspot-session"

fail() {
  echo "FAIL: $*"
  echo "  --- panel and script events in $APPLOG:"
  grep -E $'\t(PANEL_|DEV_PANELS_)' "$APPLOG" 2>/dev/null | cut -f7- | sed 's/^/    /'
  echo "  --- last 20 lines of $APPLOG:"
  tail -20 "$APPLOG" 2>/dev/null | sed 's/^/    /'
  echo "  --- last 20 lines of $RUNLOG:"
  tail -20 "$RUNLOG" 2>/dev/null | sed 's/^/    /'
  exit 1
}

cleanup() { dev_kill_shell_core; }
trap cleanup EXIT

if [[ ! -x "$SHELL_BIN" || ! -x "$CORE_BIN" || ! -x "$SESSION_BIN" ]]; then
  echo "==> building release binaries"
  ( cd "$ROOT" && cargo build --release \
      --bin marspot-shell --bin marspot-core --bin marspot-session 2>&1 | tail -3 )
fi

cleanup
dev_wipe_state
rm -rf "$MARSPOT_STATE_DIR/sessions" "$MARSPOT_STATE_DIR/retired" "$REC_DIR"
mkdir -p "$MARSPOT_STATE_DIR/logs" "$REC_DIR"
rm -f "$APPLOG"
> "$RUNLOG"

# One window, two panes side by side.  sid 0 = every pane spawns fresh.
python3 - "$MARSPOT_STATE_DIR" <<'PY' || exit 1
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1]); d.mkdir(parents=True, exist_ok=True)
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
def pane(sid=0): return struct.pack('<Q', sid) + s('') + s('')
body  = struct.pack('<II', 0xA5505010, 2)
body += struct.pack('<HH', 0, 1)
body += struct.pack('<HHHH', 2, 1, 0, 2) + pane() + pane()
(d / 'shell-state.bin').write_bytes(body)
frames  = struct.pack('<IIH', 0xA5505011, 2, 1)
frames += struct.pack('<Idddd', 0, 100.0, 200.0, 1400.0, 800.0)
(d / 'window-state.bin').write_bytes(frames)
PY

# What each pane runs instead of a shell: it asks for mouse reports
# and writes down every byte it is sent, unbuffered and unechoed.
RECORDER="$MARSPOT_STATE_DIR/recorder.sh"
cat > "$RECORDER" <<EOF
#!/bin/sh
out="$REC_DIR/pane.\$\$.bytes"
: > "\$out"
stty raw -echo
printf '\\033[?1000h\\033[?1006h'
exec cat >> "\$out"
EOF
chmod +x "$RECORDER"

# The input.  Every panel-closing rule once, a replace, a drag, then
# the three things that must not get past an open panel, then the same
# three with nothing open.  The presses that could reach a program are
# made with shift held: a plain press on a pane selects text and is
# never the program's, so it could not show a leak.
STEPS=(
  wait:3000
  button:settings pointer-exit move:close pointer-exit pointer-exit move:outside pointer-exit click:close
  pointer-exit button:settings pointer-exit click:close
  button:layout esc
  button:process shift-click:outside
  button:accounts key:cmd-w
  button:settings button:settings
  right-click:pane move:menu-row pointer-exit
  button:settings button:layout
  drag:header:120,40
  esc button:layout
  button:process
  scroll:3 shift-click:pane-under type:L click:header
  esc
  button:settings key:tab key:enter
  button:settings key:tab key:tab key:enter key:enter key:tab key:right key:left
  esc
  key:cmd-/ key:tab key:enter
  button:layout key:tab key:enter
  button:accounts key:tab key:enter
  button:process key:tab key:enter
  shift-click:pane scroll:3 type:x
)
SCRIPT="$(IFS=';'; echo "${STEPS[*]}")"

EXPECTED="OPEN settings offset=0,0
CLOSE settings by=close_button
OPEN settings offset=0,0
CLOSE settings by=close_button
OPEN layout offset=0,0
CLOSE layout by=escape
OPEN process offset=0,0
CLOSE process by=outside
OPEN accounts offset=0,0
CLOSE accounts by=cmd_w
OPEN settings offset=0,0
CLOSE settings by=toggle
OPEN settings offset=0,0
CLOSE settings by=replaced
OPEN layout offset=0,0
MOVE layout dx=120 dy=40
CLOSE layout by=escape
OPEN layout offset=0,0
CLOSE layout by=replaced
OPEN process offset=0,0
CLOSE process by=escape
OPEN settings offset=0,0
CLOSE settings by=close_button
OPEN settings offset=0,0
CLOSE settings by=escape
OPEN shortcuts offset=0,0
CLOSE shortcuts by=close_button
OPEN layout offset=0,0
CLOSE layout by=close_button
OPEN accounts offset=0,0
CLOSE accounts by=close_button
OPEN process offset=0,0
CLOSE process by=close_button"

echo "==> launching with the script: $SCRIPT"
SHELL="$RECORDER" MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" \
  MARSPOT_DEV_PANELS="$SCRIPT" \
  nohup "$SHELL_BIN" >"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
disown

wait_for() { # tag, seconds
  local tag="$1" secs="$2" i
  for (( i = 0; i < secs * 10; i++ )); do
    grep -q "$tag" "$APPLOG" 2>/dev/null && return 0
    sleep 0.1
  done
  return 1
}

wait_for CORE_BOOT 60 || fail "the core never booted"
# Before the script has opened anything: what a first launch puts on
# screen is the main window and nothing beside it.
for (( i = 0; i < 50; i++ )); do dev_one_main_window && break; sleep 0.2; done
dev_one_main_window || fail "on screen at launch, as '<layer> <size>' (want one line, layer 0): $(dev_windows_of "$(dev_shell_pid)" | tr '\n' ';')"
echo "    one window on screen, the main one: $(dev_windows_of "$(dev_shell_pid)")"

wait_for DEV_PANELS_DONE 90 || fail "the script never finished"
# The last key has been queued, not yet delivered through the PTY.
sleep 2

# --- the script itself ran, whole ------------------------------------
grep -q $'\tDEV_PANELS_REJECTED\t' "$APPLOG" && fail "the script did not parse"
grep -q $'\tDEV_PANELS_STEP_FAILED\t' "$APPLOG" && fail "a step had nowhere to go"
played=$(grep -c $'\tDEV_PANELS_STEP\t' "$APPLOG")
(( played == ${#STEPS[@]} )) || fail "played $played of ${#STEPS[@]} steps"

# --- 1-4. what opened, what closed it, what moved ---------------------
events="$(python3 - "$APPLOG" <<'PY'
import sys
for line in open(sys.argv[1], errors='replace'):
    cols = line.rstrip('\n').split('\t')
    if len(cols) < 8 or not cols[6].startswith('PANEL_'):
        continue
    f = dict(c.split('=', 1) for c in cols[8:] if '=' in c)
    what = cols[6][len('PANEL_'):]
    tail = {'OPEN': f"offset={f.get('offset')}",
            'CLOSE': f"by={f.get('by')}",
            'MOVE': f"dx={f.get('dx')} dy={f.get('dy')}"}[what]
    print(what, f.get('kind'), tail)
PY
)"
echo "==> panel events, in order:"
printf '%s\n' "$events" | sed 's/^/    /'

for kind in settings layout process accounts; do
  printf '%s\n' "$events" | grep -q "^OPEN $kind " \
    || fail "the $kind panel never opened by its toolbar button"
done
for by in close_button escape outside cmd_w toggle replaced; do
  printf '%s\n' "$events" | grep -q "^CLOSE .* by=$by\$" \
    || fail "no panel was closed by=$by"
done

# Never two at once, and nothing closes that is not the one open.
printf '%s\n' "$events" | awk '
  $1 == "OPEN"  { if (open != "") { print "opened " $2 " over " open; exit 1 } open = $2 }
  $1 == "CLOSE" { if (open != $2) { print "closed " $2 " while [" open "] was open"; exit 1 } open = "" }
  $1 == "MOVE"  { if (open != $2) { print "moved " $2 " while [" open "] was open"; exit 1 } }
  END { if (open != "") { print open " is still open"; exit 1 } }
' || fail "the panels were not one at a time"

printf '%s\n' "$events" | grep -q '^MOVE layout dx=120 dy=40$' \
  || fail "the header drag did not move the layout panel by 120,40"
(( $(printf '%s\n' "$events" | grep -c '^MOVE ') == 1 )) \
  || fail "a press on the header that went nowhere was logged as a move"
printf '%s\n' "$events" | grep -A2 '^MOVE layout' | tail -1 | grep -q '^OPEN layout offset=0,0$' \
  || fail "the layout panel did not reopen where it started"

[[ "$events" == "$EXPECTED" ]] || {
  echo "  --- expected:"
  printf '%s\n' "$EXPECTED" | sed 's/^/    /'
  fail "the panel events are not the ones the script should produce"
}

# --- what the pointer lit goes dark when it leaves the window ----------
# Left from the toolbar button it had pressed, then from the panel's
# close button, then from a pane where nothing is lit: chrome, panel,
# nothing.  The second of two exits in a row is a move that stays
# outside and logs nothing.  Then the panel is shut by its close button
# with the pointer on it: the leave that follows finds nothing lit, the
# closed panel included, and the panel reopened by its toolbar button
# has no button lit either, so that leave clears the toolbar alone.
# Last, a leave from a row of the context menu a right-click opened.
# The press on the settings button that follows closes the menu as
# well as opening the panel.
left="$(grep $'\tPOINTER_LEFT\t' "$APPLOG" | sed -E 's/.*chrome=([01]).*panel=([01]).*menu=([01]).*/\1 \2 \3/')"
[[ "$left" == $'1 0 0\n0 1 0\n0 0 0\n0 0 0\n1 0 0\n0 0 1' ]] \
  || fail "leaving the window cleared (chrome panel menu): $(printf '%s' "$left" | tr '\n' ';') -- want 1 0 0;0 1 0;0 0 0;0 0 0;1 0 0;0 0 1"

# --- 5. nothing got past an open panel --------------------------------
python3 - "$REC_DIR" <<'PY' || fail "input reached a pane it should not have, or the recorder missed what it should have"
import pathlib, re, sys
files = sorted(pathlib.Path(sys.argv[1]).glob('pane.*.bytes'))
got = [f.read_bytes() for f in files]
print(f"==> recorded by the panes: {got}")
if len(got) != 2:
    sys.exit(f"expected 2 recorders, found {len(got)}")
heard = [g for g in got if g]
if len(heard) != 1:
    sys.exit("exactly one pane should have been sent anything")
# With nothing open: a press and its release on one cell, the wheel,
# then the key.  Anything before it came through a panel.
want = re.compile(rb'\x1b\[<0;(\d+);(\d+)M\x1b\[<0;\1;\2m(\x1b\[<6[45];\d+;\d+M)+x')
if not want.fullmatch(heard[0]):
    sys.exit("not exactly: press, release, wheel reports, `x`")
PY

# --- 6. the settings panel by keyboard alone --------------------------
rows="$(grep $'\tSETTINGS_CHANGED\t' "$APPLOG" | sed -E 's/.*row="?([A-Za-z]+).*/\1/' | tr '\n' ' ')"
[[ "$rows" == "ReclaimEnabled ReclaimEnabled ReclaimIdleMinutes ReclaimIdleMinutes " ]] \
  || fail "the keys changed [$rows] -- want the first switch twice, then the control under it twice"
echo "==> settings changed by keys alone: $rows"

# --- 7. still up, and quiet --------------------------------------------
[[ -n "$(dev_shell_pid)" ]] || fail "the shell is gone"
[[ -n "$(dev_core_pids)" ]] || fail "the core is gone"
grep -qi 'panicked' "$APPLOG" "$RUNLOG" && fail "something panicked"
errors="$(grep -c $'\tERROR\t' "$APPLOG")"
(( errors == 0 )) || {
  grep $'\tERROR\t' "$APPLOG" | cut -f7- | sed 's/^/    /'
  fail "$errors error line(s) in the log"
}

# --- 8. the helper panel ------------------------------------------------
cleanup
dev_wipe_state
rm -rf "$MARSPOT_STATE_DIR/sessions" "$MARSPOT_STATE_DIR/retired"
mkdir -p "$MARSPOT_STATE_DIR/logs"
rm -f "$APPLOG" "$MARSPOT_STATE_DIR"/control-deny.tsv
# the +N after a title is drawn only while no strip of helpers is: the
# shadow panes get rows in the strip, so the strip is turned off here
printf 'appearance.helper_strip = false\n' > "$MARSPOT_STATE_DIR/settings.toml"
# three shadow panes of one pane, listed by id: the first row's pane is
# moved to the window and keeps its row, so the first Close is on it and
# closes it there; close-all then closes the two still hidden and would
# leave a child shown in a window alone
HELPER_STEPS=(
  wait:9000
  click:helpers-mark wait:1000
  click:helpers-control wait:2000
  click:helpers-move wait:3000
  click:helpers-close wait:4000
  click:helpers-close-all wait:4000
  esc
)
HELPER_SCRIPT="$(IFS=';'; echo "${HELPER_STEPS[*]}")"
python3 - "$MARSPOT_STATE_DIR" <<'PY' || exit 1
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1])
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
def pane(sid=0): return struct.pack('<Q', sid) + s('') + s('')
body = struct.pack('<II', 0xA5505010, 2) + struct.pack('<HH', 0, 1)
body += struct.pack('<HHHH', 2, 1, 0, 2) + pane() + pane()
(d / 'shell-state.bin').write_bytes(body)
PY
echo "==> launching with the script: $HELPER_SCRIPT"
SHELL=/bin/sh MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" \
  MARSPOT_DEV_PANELS="$HELPER_SCRIPT" MARSPOT_DEV_SHADOWS=3 \
  nohup "$SHELL_BIN" >"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
disown
wait_for DEV_PANELS_DONE 120 || fail "the helper panel's script never finished"
grep -q $'\tDEV_PANELS_REJECTED\t' "$APPLOG" && fail "the helper panel's script did not parse"
grep -q $'\tDEV_PANELS_STEP_FAILED\t' "$APPLOG" && fail "a step of the helper panel's script had nowhere to go"

acted="$(grep -a $'\tHELPER_PANEL_ACT\t' "$APPLOG" | grep -oE $'\t(act|done|failed)=[^\t]*' | tr -d '\t' | paste -sd' ' -)"
[[ "$acted" == "act=ToggleCwdControl done=1 failed=0 act=CloseHelper done=1 failed=0 act=CloseAllOfParent done=2 failed=0" ]] \
  || fail "the shell did for the panel's buttons: [$acted]"
(( $(grep -ac $'\tPANE_PLACED\t' "$APPLOG") == 1 )) || fail "one shadow pane should have moved to the window"
moved="$(grep -a $'\tPANE_PLACED\t' "$APPLOG" | grep -oE $'\tsession=[0-9]+' | cut -d= -f2)"
closed_one="$(grep -a $'\tHELPER_PANEL_ASKED\t' "$APPLOG" | grep -a $'\tact=CloseHelper' | grep -oE $'\tsession=[0-9]+' | cut -d= -f2)"
[[ -n "$moved" && "$closed_one" == "$moved" ]] || fail "the first Close should be on the moved pane's row [$moved] -- it was on [$closed_one]"
grep -a $'\tPANE_RECYCLED\t' "$APPLOG" | grep -qE $'\tsession='"$moved"$'(\t|$)' || fail "the pane moved to the window should have been closed there"
(( $(grep -ac $'\tSHADOW_RETIRED\t' "$APPLOG") == 2 )) || fail "the two hidden shadow panes should have been closed"
(( $(grep -c . "$MARSPOT_STATE_DIR/control-deny.tsv") == 1 )) || fail "the deny list should hold one directory"
grep -q '"op":"control.deny"' "$MARSPOT_STATE_DIR/control-audit.log" || fail "the deny is not in the audit log"
grep -q '"caller":"user".*"op":"pane.close"' "$MARSPOT_STATE_DIR/control-audit.log" || fail "the closes are not in the audit log"
[[ -n "$(dev_shell_pid)" && -n "$(dev_core_pids)" ]] || fail "the app is gone"
grep -qi 'panicked' "$APPLOG" "$RUNLOG" && fail "something panicked"
errors="$(grep -c $'\tERROR\t' "$APPLOG")"
(( errors == 0 )) || fail "$errors error line(s) in the log of the helper panel's run"
echo "==> the helper panel: $acted"

echo
echo "PASS — every panel opens by its button and closes by each of its"
echo "       rules, one at a time; a drag moves it and a reopen forgets"
echo "       the move; nothing reaches the panes while one is open; the"
echo "       settings panel closes and changes its values by keys alone; the"
echo "       helper panel opens by the +N and does what its buttons say."
