#!/usr/bin/env bash
# bin/measure-idle-marspot.sh — what a sandbox marspot with N idle panes
# costs, start to finish: lay out a window of N panes, let it settle,
# hand it to bin/measure-idle.sh.
#
# Opens a real window, so it runs on the runner:
#   E2E_LOCK=bench bin/test-e2e-remote.sh measure-idle-marspot.sh
#
# The panes run IDLE_SHELL (default /bin/sh): a prompt that never redraws
# itself, so what is measured is the terminal and not somebody's zsh
# theme.  Sandbox only: MARSPOT_STATE_DIR is redirected and the installed
# app is never touched.
#
#   IDLE_COLS / IDLE_ROWS   layout, default 4 x 3 (12 panes)
#   IDLE_SETTLE             seconds to wait after the panes are up (30)
#   IDLE_WINDOW             measured window in seconds (60)
#   IDLE_PROFILE            after measuring, sample L1 and L2 for this
#                           many seconds and list their busiest frames
#   IDLE_READINGS           take this many windows with bin/_idle_wakeups.py
#                           (timer wake-ups, CPU in nanoseconds, per thread)
#                           instead of the one `ps` window
#   IDLE_WAKEUP_BUDGET      with IDLE_READINGS: fail when any window's
#                           wake-ups per second, summed, are over this
#   IDLE_JSON               with IDLE_READINGS: also write the readings,
#                           per process, to this file
#   IDLE_MEMORY            also print `footprint` of every process
#   IDLE_RESIDENT           also quit with the sessions kept and measure
#                           the shell that stays; IDLE_RESIDENT_BUDGET is
#                           its wake-ups per second, and
#                           IDLE_RESIDENT_FOOTPRINT_KIB its footprint
#   IDLE_WINDOW_STATE       hidden or minimised: put the window out of
#                           sight three seconds after its first frame
#                           (the shell's own seam; a script cannot)
#   IDLE_STACKS             sample L1, L2 and one L3 for this many seconds
#                           and print where each thread sits
#   IDLE_SHADOWS            also open this many shadow panes (sessions with
#                           no window) under the first pane, through the
#                           core's dev seam, and measure them with the rest

#   IDLE_UPDATED_FROM       start the shell as a self update hands over to
#                           it, the core before it having run this version
#                           line: the toolbar shows the update hint, which
#                           has to have come and gone before the settling
#                           ends, so what is measured is the idle after it
#   IDLE_REMOTE             switch remote access on (remote_enabled) with no
#                           device connected; with IDLE_READINGS the remote
#                           process is also measured alone, under
#                           IDLE_REMOTE_BUDGET wake-ups per second (0.1)
#   IDLE_REMOTE_RELAY       with IDLE_REMOTE, host:port of a relay the
#                           remote process stays registered with
#   IDLE_LAYOUTS            "1x1,2x2,4x3": measure each layout in turn, a
#                           fresh sandbox app for each
#   IDLE_BUSY_LOAD          load1 over which the host counts as busy (5.0)
#
# Exit codes, one meaning each, the same four as bin/measure-idle.sh
# and bin/_idle_wakeups.py:
#   0  every window was measured, and within its budget where it had one
#   1  a window measured on a quiet host was over its budget
#   2  the instrument failed: the sandbox app did not come up as asked,
#      or a measurement had no reading
#   3  not measured: the host was busy.  Neither a pass nor a regression
# Of several windows the one that says most decides: 1, then 2, then 3.

set -uo pipefail

# The code of two measurements taken together.
both() {
  local c
  for c in 1 2 3; do
    if [[ $1 == "$c" || $2 == "$c" ]]; then echo "$c"; return; fi
  done
  # 0, or a code no measurement gives: the instrument's
  if [[ $1 == 0 && $2 == 0 ]]; then echo 0; else echo 2; fi
}

if [[ -n ${IDLE_LAYOUTS:-} ]]; then
  rc=0
  for layout in ${IDLE_LAYOUTS//,/ }; do
    echo "════ layout $layout ════"
    IDLE_LAYOUTS='' IDLE_COLS="${layout%x*}" IDLE_ROWS="${layout#*x}" "$0"
    rc=$(both "$rc" $?)
  done
  exit "$rc"
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"

COLS="${IDLE_COLS:-4}"
ROWS="${IDLE_ROWS:-3}"
N=$((COLS * ROWS))
SHADOWS="${IDLE_SHADOWS:-0}"
SETTLE="${IDLE_SETTLE:-30}"
WINDOW="${IDLE_WINDOW:-60}"
IDLE_SHELL="${IDLE_SHELL:-/bin/sh}"

RUNLOG="$(dev_run_log measure-idle)"
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
SHELL_BIN="$DEV_TARGET/marspot-shell"
CORE_BIN="$DEV_TARGET/marspot-core"
SESSION_BIN="$DEV_TARGET/marspot-session"
# what the app's processes are run as, for the counters
BIN_RE="$ROOT/target/(debug|release)"
[[ -z ${MARSPOT_BENCH_BIN_DIR:-} ]] || BIN_RE="$MARSPOT_BENCH_BIN_DIR"

fail() {
  echo "FAIL: $*"
  echo "  --- last 30 lines of $APPLOG:"
  tail -30 "$APPLOG" 2>/dev/null | sed 's/^/    /'
  exit 2
}

cleanup() { dev_kill_shell_core; }
trap cleanup EXIT

for b in "$SHELL_BIN" "$CORE_BIN" "$SESSION_BIN"; do
  [[ -x $b ]] || fail "$b is not built (bin/test-e2e-remote.sh builds release first)"
done

cleanup
dev_wipe_state
rm -rf "$MARSPOT_STATE_DIR/sessions" "$MARSPOT_STATE_DIR/retired"
mkdir -p "$MARSPOT_STATE_DIR/logs"
[[ -z ${IDLE_REMOTE:-} ]] || printf 'remote_enabled = true\n' >> "$MARSPOT_STATE_DIR/settings.toml"
[[ -z ${IDLE_REMOTE:-} || -z ${IDLE_REMOTE_RELAY:-} ]] || printf 'remote_relay = "%s"\n' "$IDLE_REMOTE_RELAY" >> "$MARSPOT_STATE_DIR/settings.toml"

# One window of COLS x ROWS fresh panes -- the restore format the shell
# reads at start (see bin/test-close-last-pane.sh for the same seed).
python3 - "$MARSPOT_STATE_DIR" "$COLS" "$ROWS" <<'PY' || fail "could not write the layout"
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1]); cols, rows = int(sys.argv[2]), int(sys.argv[3])
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
def pane(): return struct.pack('<Q', 0) + s('') + s('')
n = cols * rows
body  = struct.pack('<II', 0xA5505010, 2)
body += struct.pack('<HH', 0, 1)
body += struct.pack('<HHHH', cols, rows, 0, n) + b''.join(pane() for _ in range(n))
(d / 'shell-state.bin').write_bytes(body)
frames  = struct.pack('<IIH', 0xA5505011, 2, 1)
frames += struct.pack('<Idddd', 0, 80.0, 80.0, 1600.0, 1000.0)
(d / 'window-state.bin').write_bytes(frames)
PY

: > "$RUNLOG"
env SHELL="$IDLE_SHELL" MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" \
  ${IDLE_WINDOW_STATE:+MARSPOT_DEV_WINDOW_STATE="$IDLE_WINDOW_STATE"} \
  ${IDLE_SHADOWS:+MARSPOT_DEV_SHADOWS="$IDLE_SHADOWS"} \
  ${IDLE_UPDATED_FROM:+MARSPOT_UPDATED_FROM="$IDLE_UPDATED_FROM"} \
  nohup "$SHELL_BIN" >"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
disown

# Every pane has its shell: the live shells the registry names.  Not
# the sessions' children: a shell launchd started is nobody's child.
shells() { dev_pane_shell_pids | grep -c .; }
for (( i = 0; i < 600; i++ )); do
  (( $(shells) >= N + SHADOWS )) && break
  sleep 0.1
done
(( $(shells) >= N + SHADOWS )) || fail "only $(shells) of $((N + SHADOWS)) panes have a shell after 60 s"
if (( SHADOWS > 0 )); then
  marked=$(cat "$MARSPOT_STATE_DIR"/sessions/*/entry.toml 2>/dev/null | grep -c '^shadow_of = [1-9]')
  (( marked == SHADOWS )) || fail "$marked of the sessions are shadow panes, $SHADOWS asked for"
fi
if [[ -n ${IDLE_WINDOW_STATE:-} ]]; then
  for (( i = 0; i < 200; i++ )); do grep -q $'\tDEV_WINDOW_STATE\t' "$APPLOG" && break; sleep 0.1; done
  grep -q $'\tDEV_WINDOW_STATE\t' "$APPLOG" || fail "the window was not put out of sight ($IDLE_WINDOW_STATE)"
fi
if [[ -n ${IDLE_UPDATED_FROM:-} ]]; then
  for (( i = 0; i < 100; i++ )); do grep -q $'\tVERSION_HINT\t' "$APPLOG" && break; sleep 0.1; done
  grep -q $'\tVERSION_HINT\t' "$APPLOG" || fail "the core was not told the version it took over from"
  echo "==> the core's hint line: $(grep -a $'\tVERSION_HINT\t' "$APPLOG" | tail -1)"
  (( SETTLE > 3 )) || fail "IDLE_SETTLE must outlast the three seconds of the update hint"
fi
echo "==> $N panes and $SHADOWS shadow panes up ($(dev_session_pids | wc -l | tr -d ' ') L3), settling ${SETTLE}s"
sleep "$SETTLE"

if [[ -n ${IDLE_READINGS:-} ]]; then
  "$ROOT/bin/_idle_wakeups.py" --label "marspot-dev $N panes${IDLE_SHADOWS:+ + $IDLE_SHADOWS shadow panes}${IDLE_WINDOW_STATE:+, window $IDLE_WINDOW_STATE}" --window "$WINDOW" \
    --readings "$IDLE_READINGS" ${IDLE_WAKEUP_BUDGET:+--budget "$IDLE_WAKEUP_BUDGET"} ${IDLE_JSON:+--json "$IDLE_JSON"} \
    --pattern "$BIN_RE/marspot(-shell|-core|-session)?( |\$)"
  rc=$?
  echo "    lock: $(/usr/local/bin/bench-lock status 2>/dev/null | grep -c waiting) waiting"
  if [[ -n ${IDLE_REMOTE:-} ]]; then
    # its pid from the shell's own record of it; no device ever connects
    rpid="$(cut -d' ' -f1 "$MARSPOT_STATE_DIR/remote/remote.pid" 2>/dev/null)"
    [[ -n $rpid ]] && kill -0 "$rpid" 2>/dev/null || fail "remote access is on but no remote process runs"
    [[ -z ${IDLE_REMOTE_RELAY:-} ]] || grep -q '^registered ' "$MARSPOT_STATE_DIR/remote/relay.state" 2>/dev/null \
      || fail "the remote process is not registered with the relay at $IDLE_REMOTE_RELAY"
    "$ROOT/bin/_idle_wakeups.py" --label "marspot-dev remote process, no device" --window "$WINDOW" \
      --readings "$IDLE_READINGS" --budget "${IDLE_REMOTE_BUDGET:-0.1}" \
      --pattern "$BIN_RE/marspot-remote( |\$)"
    rc=$(both "$rc" $?)
  fi
  if [[ -n ${IDLE_RESIDENT:-} ]]; then
    # the app quit with its sessions kept: the shell stays with no window
    l1="$(dev_shell_pid)"
    osascript -l JavaScript -e "ObjC.import('AppKit');
      \$.NSRunningApplication.runningApplicationWithProcessIdentifier($l1).terminate" >/dev/null
    for (( i = 0; i < 100; i++ )); do grep -q $'\tSHELL_RESIDENT\t' "$APPLOG" && break; sleep 0.1; done
    grep -q $'\tSHELL_RESIDENT\t' "$APPLOG" && [[ "$(dev_shell_pid)" == "$l1" ]] || fail "the shell did not stay as a resident after the quit"
    echo "==> quit: shell $l1 resident, $(dev_session_pids | wc -l | tr -d ' ') sessions kept, settling ${IDLE_RESIDENT_SETTLE:-20}s"
    sleep "${IDLE_RESIDENT_SETTLE:-20}"
    "$ROOT/bin/_idle_wakeups.py" --label "marspot-dev quit, $N sessions kept, the shell alone" --window "$WINDOW" \
      --readings "$IDLE_READINGS" --budget "${IDLE_RESIDENT_BUDGET:-0.4}" \
      --pattern "$BIN_RE/marspot-shell( |\$)"
    rc=$(both "$rc" $?)
    "$ROOT/bin/_idle_wakeups.py" --label "marspot-dev quit, $N sessions kept, shell and sessions" --window "$WINDOW" \
      --readings "$IDLE_READINGS" ${IDLE_WAKEUP_BUDGET:+--budget "$IDLE_WAKEUP_BUDGET"} \
      --pattern "$BIN_RE/marspot(-shell|-core|-session)?( |\$)"
    rc=$(both "$rc" $?)
    # the kernel's own figure, the one Activity Monitor shows
    kib="$(python3 -c 'import ctypes, sys
buf = (ctypes.c_uint64 * 64)()
ctypes.CDLL("/usr/lib/libSystem.B.dylib").proc_pid_rusage(int(sys.argv[1]), 4, ctypes.byref(buf)) == 0 or sys.exit(1)
print(buf[9] // 1024)' "$l1")" || fail "cannot read the resident shell's footprint"
    echo "==> resident shell footprint: $kib KiB"
    if [[ -n ${IDLE_RESIDENT_FOOTPRINT_KIB:-} ]]; then
      if (( kib > IDLE_RESIDENT_FOOTPRINT_KIB )); then
        echo "FAIL: the resident shell's footprint is $kib KiB, budget $IDLE_RESIDENT_FOOTPRINT_KIB"
        rc=$(both "$rc" 1)
      else
        echo "PASS: the resident shell's footprint is $kib KiB, budget $IDLE_RESIDENT_FOOTPRINT_KIB"
      fi
    fi
  fi
else
  "$ROOT/bin/measure-idle.sh" --app marspot-dev --sessions "$N" --window "$WINDOW"
  rc=$?
fi
if [[ -n ${IDLE_MEMORY:-} ]]; then
  for pid in $(dev_shell_pid) $(dev_core_pids) $(dev_session_pids); do
    echo "==> footprint of pid $pid ($(ps -o comm= -p "$pid" | sed 's|.*/||'))"
    footprint "$pid" 2>/dev/null | sed -n '/Dirty/,/TOTAL/p' | awk '$1 != "0" || /TOTAL/' | head -40
  done
fi
if [[ -n ${IDLE_STACKS:-} ]]; then
  for pid in $(dev_shell_pid) $(dev_core_pids | head -1) $(dev_session_pids | head -1); do
    out=/tmp/marspot-idle-stacks-$pid.sample
    sample "$pid" "$IDLE_STACKS" -file "$out" >/dev/null 2>&1
    echo "==> stacks of pid $pid ($(ps -o comm= -p "$pid" | sed 's|.*/||')), ${IDLE_STACKS}s"
    awk '/^Call graph:/{f=1;next} /^Total number in stack/{f=0} f' "$out" | cut -c1-170 | head -400
    rm -f "$out"
  done
fi

# Which layer it is: the result lists processes, this names them.
OUT="$ROOT/bench/results/idle-marspot-dev-$N-unknown.json"
if [[ -f $OUT ]]; then
  python3 - "$OUT" <<'PY'
import json, subprocess, sys
doc = json.load(open(sys.argv[1]))
layers = {}
for p in doc["per_process"]:
    cmd = subprocess.run(["ps", "-o", "command=", "-p", str(p["pid"])],
                         capture_output=True, text=True).stdout.strip().split(" ")[0]
    name = cmd.rsplit("/", 1)[-1] or "?"
    l = layers.setdefault(name, [0, 0.0, 0])
    l[0] += 1; l[1] += p["cpu_secs"]; l[2] += p["rss_kib"]
w = doc["window_secs"]
for name, (n, cpu, rss) in sorted(layers.items()):
    print(f"    {name:<16} x{n:<3} CPU {100 * cpu / w:6.3f}% of one core   RSS {rss // 1024} MiB")
PY
fi
if [[ -n ${IDLE_PROFILE:-} ]]; then
  for bin in "$SHELL_BIN" "$CORE_BIN"; do
    if [[ $bin == "$SHELL_BIN" ]]; then pid=$(dev_shell_pid); else pid=$(dev_core_pids | head -1); fi
    [[ -n $pid ]] || continue
    out=/tmp/marspot-idle-$(basename "$bin").sample
    sample "$pid" "$IDLE_PROFILE" -file "$out" >/dev/null 2>&1
    echo "==> $(basename "$bin") (pid $pid), ${IDLE_PROFILE}s: busiest frames of its own code"
    # self samples of our functions and of the syscalls they sit in
    awk '/Sort by top of stack/{f=1;next} /Binary Images/{f=0} f&&NF' "$out" \
      | grep -v -E 'semaphore_wait_trap|__workq_kernreturn|mach_msg2_trap|__semwait_signal|__psynch_cvwait|kevent|__select|__accept|__recvfrom|__read_nocancel|^ *read ' \
      | head -15 | cut -c1-150
  done
fi
exit "$rc"
