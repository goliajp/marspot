# shellcheck shell=bash
# bin/_multi-window-restart.sh — three windows through a core that dies
# after their first frames and one that dies before them, across two
# shell self-updates, at 1x and at 2x.  Sourced by
# bin/test-multi-window.sh, with its fail, cleanup, RUNLOG, APPLOG,
# binaries and bin/_multi-window-lit.sh set.
#
# The black windows this pins: a shell self-update reopens windows 2
# and 3, each with only a waiting pair until the core first draws in
# it, and the core restores their panes behind placeholders.  A key
# into a placeholder panicked the core; its replacement was told of
# no window the old core had not drawn in, and both stayed black.
# `MARSPOT_DEV_KEY_INTO_PENDING` (a core built with `dev-seams`)
# delivers that key, and `MARSPOT_DEV_KILL_CORE_ON_OPEN` kills the core
# in the same gap without one.

restart_seed() {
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
}

# stage the shell for an update, arm `seam`, and wait for the seam to fire
self_update_with() { # scale, shell pid, seam file, seam tag, mark
  local scale="$1" shell_pid="$2" seam="$3" tag="$4" mark="$5"
  : > "$seam"
  install -m 755 "$SHELL_BIN" "$MARSPOT_STATE_DIR/binaries/pending/marspot-shell"
  kill -USR1 "$shell_pid" || fail "${scale}x: SIGUSR1 to the shell failed"
  for _ in $(seq 1 300); do
    seen_since "$mark" "$tag" && break
    sleep 0.1
  done
  seen_since "$mark" $'\tSHELL_SELF_UPDATE\t' || fail "${scale}x: the shell never updated itself"
  seen_since "$mark" "$tag" || fail "${scale}x: the seam ${tag//$'\t'/} never fired as a reopened window opened"
  [[ -e "$seam" ]] && fail "${scale}x: the seam ${tag//$'\t'/} was never consumed"
  kill -0 "$shell_pid" 2>/dev/null || fail "${scale}x: the shell is gone after its self-update"
}

restart_phases() { # scale
  local scale="$1" tree="$MARSPOT_STATE_DIR/binaries"
  local kill_arm="$MARSPOT_STATE_DIR/dev-kill-core-on-open" key_arm="$MARSPOT_STATE_DIR/dev-key-into-pending"
  local mark core shell_pid got
  echo
  echo "==> ${scale}x: three windows, a core killed after and before their first frames, a key into a starting slot"
  cleanup
  dev_wipe_state
  rm -rf "${MARSPOT_STATE_DIR:?}/sessions" "${MARSPOT_STATE_DIR:?}/retired" "${tree:?}"
  mkdir -p "$MARSPOT_STATE_DIR/logs" "$tree/current" "$tree/pending"
  rm -f "${APPLOG:?}" "${kill_arm:?}" "${key_arm:?}"
  : > "$RUNLOG"
  # the shell re-execs into current/, so it holds the real binaries
  install -m 755 "$SHELL_BIN" "$tree/current/marspot-shell"
  install -m 755 "$CORE_BIN" "$tree/current/marspot-core"
  restart_seed
  MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" MARSPOT_DEV_BACKING_SCALE="$scale" \
    MARSPOT_DEV_KILL_CORE_ON_OPEN="$kill_arm" MARSPOT_DEV_KEY_INTO_PENDING="$key_arm" \
    nohup "$SHELL_BIN" >"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
  disown
  lit_since 0 "${scale}x boot" 3
  shell_pid=$(cat "$MARSPOT_STATE_DIR/shell.pid" 2>/dev/null)
  _dev_is_ours "$shell_pid" || fail "${scale}x: shell.pid does not name this sandbox's shell ('$shell_pid')"

  # after the first frames: the replacement is told of windows 2 and 3
  sleep 2
  mark=$(wc -l < "$APPLOG")
  core=$(dev_core_pids | head -1)
  [[ -n "$core" ]] || fail "${scale}x: no core to kill"
  kill -9 "$core"
  lit_since "$mark" "${scale}x core killed after first frames" 3
  got=$(reannounced_since "$mark")
  [[ "$got" == "window_id=2 window_id=3 " ]] || fail "${scale}x: re-announced after the kill: '$got'"

  # a shell self-update reopens windows 2 and 3, and the core dies as
  # the first of them opens, before it draws in either
  sleep 3
  mark=$(wc -l < "$APPLOG")
  self_update_with "$scale" "$shell_pid" "$kill_arm" $'\tDEV_KILL_CORE_ON_OPEN\t' "$mark"
  lit_since "$mark" "${scale}x self-update, core killed before first frames" 3
  got=$(reannounced_since "$mark")
  [[ "$got" == "window_id=2 window_id=3 " ]] \
    || fail "${scale}x: windows never drawn in were not all re-announced: '$got'"
  seen_since "$mark" 'PANIC' && fail "${scale}x: a panic was logged"

  # the trigger itself: a key press and release into a window whose
  # slots are still placeholders, after a second self-update
  sleep 3
  mark=$(wc -l < "$APPLOG")
  self_update_with "$scale" "$shell_pid" "$key_arm" $'\tDEV_KEY_INTO_PENDING\t' "$mark"
  (( $(tail -n "+$((mark + 1))" "$APPLOG" | grep -a $'\tDEV_KEY_INTO_PENDING\t' | grep -c 'starting=1') > 0 )) \
    || fail "${scale}x: the key went into a window whose slot was no longer starting"
  lit_since "$mark" "${scale}x self-update, key into a starting slot" 3
  seen_since "$mark" 'PANIC' && fail "${scale}x: the key into a starting slot panicked the core"
  echo "  ok: ${scale}x"
  cleanup
  rm -rf "${tree:?}"
}

restart_phases 1
restart_phases 2
