# shellcheck shell=bash
# bin/_multi-window-restart.sh — three windows through a core that dies
# after their first frames and one that dies before them, and a shell
# self-update in between, at 1x and at 2x.  Sourced by
# bin/test-multi-window.sh, with its fail, cleanup, RUNLOG, APPLOG and
# binaries set.
#
# The black windows this pins: a shell self-update reopens windows 2
# and 3, each with only a waiting pair until the core first draws in
# it.  A core that died in that gap (a key into a slot still
# assembling panicked it) was replaced, but the replay into the new
# core read sizes from live pairs only, so it skipped both windows and
# they stayed black.  `MARSPOT_DEV_KILL_CORE_ON_OPEN` kills the core in
# exactly that gap.

RESTART_SUMMARY=()

# window id → surface of its first full frame since line `mark`
contents_since() {
  tail -n "+$(($1 + 1))" "$APPLOG" | grep -a $'\tWINDOW_FIRST_CONTENT\t' \
    | sed -n 's/.*window_id=\([0-9]*\).*surface_id=\([0-9]*\).*/\1 \2/p' | sort -u -k1,1n
}

# all three windows have shown full content since line `mark`, each
# in a surface of its own, and each surface is painted
all_content_since() { # mark, phase
  local mark="$1" phase="$2" rows n distinct ids lit
  for _ in $(seq 1 300); do
    rows=$(contents_since "$mark")
    n=$(printf '%s\n' "$rows" | grep -c '^[0-9]')
    (( n >= 3 )) && break
    sleep 0.1
  done
  (( n >= 3 )) || fail "$phase: only $n of 3 windows showed their panes' output: ${rows//$'\n'/, }"
  distinct=$(printf '%s\n' "$rows" | awk '{ print $2 }' | sort -u | grep -c .)
  (( distinct == 3 )) || fail "$phase: windows share a surface: ${rows//$'\n'/, }"
  ids=$(printf '%s\n' "$rows" | awk '{ print $2 }' | tr '\n' ' ')
  # shellcheck disable=SC2086
  lit=$(python3 "$ROOT/bin/_surface-lit.py" $ids) || fail "$phase: a window is black: ${lit//$'\n'/, }"
  echo "$lit" | sed 's/^/    /'
  RESTART_SUMMARY+=("$phase: $(printf '%s\n' "$rows" | awk '{ printf "w%s=s%s ", $1, $2 }')| $(echo "$lit" | sed 's/^surface //; s/ colours=[0-9]*//' | tr '\n' ' ')")
}

# whether line `tag` appears after line `mark`; counted rather than
# `grep -q`, which under pipefail fails the pipe it stops reading early
seen_since() { # mark, tag
  (( $(tail -n "+$(($1 + 1))" "$APPLOG" | grep -ac "$2") > 0 ))
}

reannounced_since() { # mark → sorted window ids
  tail -n "+$(($1 + 1))" "$APPLOG" | grep -a $'\tWINDOW_REANNOUNCED\t' \
    | grep -o 'window_id=[0-9]*' | sort -u | tr '\n' ' '
}

restart_phases() { # scale
  local scale="$1" tree="$MARSPOT_STATE_DIR/binaries" arm="$MARSPOT_STATE_DIR/dev-kill-core-on-open"
  local mark core shell_pid got
  echo
  echo "==> ${scale}x: three windows, a core killed after and before their first frames, a shell self-update"
  cleanup
  dev_wipe_state
  rm -rf "$MARSPOT_STATE_DIR/sessions" "$MARSPOT_STATE_DIR/retired" "$tree"
  mkdir -p "$MARSPOT_STATE_DIR/logs" "$tree/current" "$tree/pending"
  rm -f "$APPLOG" "$arm"
  : > "$RUNLOG"
  # the shell re-execs into current/, so it holds the real binaries
  install -m 755 "$SHELL_BIN" "$tree/current/marspot-shell"
  install -m 755 "$CORE_BIN" "$tree/current/marspot-core"
  python3 - "$MARSPOT_STATE_DIR" <<'PY' || fail "could not seed three windows"
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1])
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
def pane(title=''): return struct.pack('<Q', 0) + s(title) + s('')
body = struct.pack('<II', 0xA5505010, 2) + struct.pack('<HH', 0, 3)
body += struct.pack('<HHHH', 2, 1, 0, 2) + pane() + pane('second')
body += struct.pack('<HHHH', 1, 1, 0, 1) + pane('window two')
body += struct.pack('<HHHH', 1, 1, 0, 1) + pane('window three')
(d / 'shell-state.bin').write_bytes(body)
frames = struct.pack('<IIH', 0xA5505011, 2, 3)
frames += struct.pack('<Idddd', 0, 60.0, 500.0, 700.0, 450.0)
frames += struct.pack('<Idddd', 0, 780.0, 500.0, 520.0, 400.0)
frames += struct.pack('<Idddd', 0, 60.0, 60.0, 520.0, 380.0)
(d / 'window-state.bin').write_bytes(frames)
PY
  MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" MARSPOT_DEV_BACKING_SCALE="$scale" \
    MARSPOT_DEV_KILL_CORE_ON_OPEN="$arm" \
    nohup "$SHELL_BIN" >"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
  disown
  all_content_since 0 "${scale}x boot"
  shell_pid=$(cat "$MARSPOT_STATE_DIR/shell.pid" 2>/dev/null)
  _dev_is_ours "$shell_pid" || fail "${scale}x: shell.pid does not name this sandbox's shell ('$shell_pid')"

  # after the first frames: the replacement is told of windows 2 and 3
  sleep 2
  mark=$(wc -l < "$APPLOG")
  core=$(dev_core_pids | head -1)
  [[ -n "$core" ]] || fail "${scale}x: no core to kill"
  kill -9 "$core"
  all_content_since "$mark" "${scale}x core killed after first frames"
  got=$(reannounced_since "$mark")
  [[ "$got" == "window_id=2 window_id=3 " ]] || fail "${scale}x: re-announced after the kill: '$got'"

  # a shell self-update reopens windows 2 and 3, and the core dies as
  # the first of them opens, before it draws in either
  sleep 3
  mark=$(wc -l < "$APPLOG")
  : > "$arm"
  install -m 755 "$SHELL_BIN" "$tree/pending/marspot-shell"
  kill -USR1 "$shell_pid" || fail "${scale}x: SIGUSR1 to the shell failed"
  for _ in $(seq 1 300); do
    seen_since "$mark" $'\tDEV_KILL_CORE_ON_OPEN\t' && break
    sleep 0.1
  done
  seen_since "$mark" $'\tSHELL_SELF_UPDATE\t' || fail "${scale}x: the shell never updated itself"
  seen_since "$mark" $'\tDEV_KILL_CORE_ON_OPEN\t' || fail "${scale}x: the core was never killed as a reopened window opened"
  kill -0 "$shell_pid" 2>/dev/null || fail "${scale}x: the shell is gone after its self-update"
  all_content_since "$mark" "${scale}x self-update, core killed before first frames"
  got=$(reannounced_since "$mark")
  [[ "$got" == "window_id=2 window_id=3 " ]] \
    || fail "${scale}x: windows never drawn in were not all re-announced: '$got'"
  seen_since "$mark" 'PANIC' && fail "${scale}x: a panic was logged"
  [[ -e "$arm" ]] && fail "${scale}x: the kill seam was never consumed"
  echo "  ok: ${scale}x"
  cleanup
  rm -rf "$tree"
}

restart_phases 1
restart_phases 2
