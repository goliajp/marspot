# shellcheck shell=bash
# shellcheck disable=SC2034,SC2154 # its globals are bin/test-e2e-remote.sh's
# bin/_e2e-attempt.sh — one run of one window suite for
# bin/test-e2e-remote.sh, under the hold that lock and run name
# (bin/_e2e-lock-kind.sh).  Sourced after bin/_e2e-remote-lib.sh and
# bin/_e2e-host-share.sh, with fwd set.

# run_suite SUITE STATE_DIR DOCK_MAX: the suite, its cleanup and the
# leftover check in one hold, taken only while no other job of ours holds
# the lock.  Sets current_sd, suite_rc (OWN_JOB_RC when it never started,
# and then nothing else), left_rc, left_ls and left_why
run_suite() {
  local suite=$1 suite_env pre_clean
  # Short: the session sockets live under it and sun_path is 104 bytes.
  current_sd=$2
  # the suite's scratch goes under the same prefix (dev_tmp), which is
  # all check_leftovers looks at besides the remote tree
  suite_env=" E2E_TMP=$current_sd-"
  # A window suite serves the recorded toolbar icons instead of starting
  # a drawer (one app registration less per launch); a measurement reads
  # the app as it ships.
  if [[ $suite == test-* ]] && ! is_measurement "$suite"; then
    suite_env+=" MARSPOT_TEST_ICON_MASKS=\$PWD/tests/fixtures/appkit/icon-masks.bin"
  fi
  keeps_dock_tile "$suite" || suite_env+=" MARSPOT_TEST_NO_DOCK=1"
  # a measure-active run that timed out can leave iTerm2 up: quit it and
  # SIGTERM the pids the run wrote down (a no-op when it cleaned up)
  pre_clean=""
  [[ $suite == measure-active.sh ]] && pre_clean="bin/_active_iterm.sh close $current_sd/iterm.pids; "
  left_rc=0 left_ls="" left_why=""
  run_held "$(locked_cmd "$current_sd" "$lock" "$run" "$pre_clean" "$suite_env$fwd" "$3")"
  (( suite_rc != OWN_JOB_RC )) || return 0
  # for a stopped run, which skipped both inside the hold
  if [[ $suite == measure-active.sh ]]; then
    remote_gui "cd ~/$REMOTE_DIR && bin/_active_iterm.sh close $current_sd/iterm.pids" || true
  fi
  reap_sandbox "$current_sd"
  # nothing a suite opened may outlive it: the check made and printed
  # inside the hold
  left_ls="$(held_clean "$HELD_OUT")" || left_rc=$?
  # the suite's own status, where the hold's command gave the check's
  if [[ $left_ls =~ (^|$'\n')suite_rc=([0-9]+) ]]; then
    suite_rc=${BASH_REMATCH[2]}
  fi
  # the Dock's lines are shown on a pass too: what a suite did to it is read here and nowhere else
  (( left_rc != 0 )) || grep -E '^dock' <<<"$left_ls" | sed 's/^/    /' || true
  (( left_rc != 0 )) || return 0
  echo "  runner after $suite:"
  printf '%s\n' "$left_ls" | sed 's/^/    /'
  case $left_rc in
    4) left_why="left something on $HOST (Dock tile, app record or TCC request)" ;;
    *) left_why="what $HOST has left could not be read" ;;
  esac
  # never restarted from here: the runner's console is devops's to restore
  [[ $left_ls != *$'\n'restore:* ]] \
    || echo "==> the Dock on $HOST keeps a tile $suite left; ask devops to run: devops console restore $HOST" >&2
}

# rerun_alone SUITE STATE_DIR DOCK_MAX: the first run's check could not
# be read (wants_rerun); that run's sandbox goes and the suite is run once
# more in a gui hold of its own (rerun_lock).  Prints the line that goes
# in the record of isolated reruns: when, which suite, why, who else held
# the lock in the first run's window, the host's load1 as the rerun
# starts.  The rerun's own verdict is the suite's; one that got no gui
# hold in time is undecided (never_held).  Sets rerun_when, rerun_why,
# rerun_window and rerun_load for note_rerun
rerun_alone() {
  rerun_why="$(grep -E '^unread: ' <<<"$left_ls" | sed 's/^unread: //' | paste -sd ';' -)"
  [[ -n $rerun_why ]] || rerun_why="$(grep -E '^info: foreign app' <<<"$left_ls" | sed 's/^info: //' | paste -sd ';' -)"
  rerun_why=${rerun_why:-no reason given}
  rerun_window="$(grep -E '^window: ' <<<"$left_ls" | sed 's/^window: //' | head -1)"
  rerun_window=${rerun_window:-not said}
  rerun_when="$(TZ=Asia/Tokyo date '+%Y-%m-%d %H:%M JST')"
  rerun_load="$(ssh "${SSH_CLEANUP[@]}" "$HOST" 'sysctl -n vm.loadavg' </dev/null | awk '{print $2}')"
  rerun_load=${rerun_load:-not read}
  echo "==> isolated rerun: $rerun_when $1 on $HOST: first run unreadable ($rerun_why);" \
    "window: $rerun_window; load1 $rerun_load; running it again in a gui hold of its own"
  drop_sandbox "$current_sd"
  rerun_lock "$1"
  run_suite "$1" "$2" "$3"
  rerun=1
}

# The record of isolated reruns: a local file of the main checkout, kept
# out of git, that the runners' owner reads
rerun_record() {
  local common
  common="$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)"
  printf '%s\n' "$(dirname "$common")/.dev/research/e2e-isolated-reruns.md"
}

# note_rerun SUITE RESULT: the solo rerun's result, said and appended as a
# row (date, suite, why unreadable, who held the lock beside it, result)
note_rerun() {
  local f cell row="" v
  echo "==> isolated rerun of $1 on $HOST: $2"
  f="$(rerun_record)"
  mkdir -p "$(dirname "$f")"
  [[ -s $f ]] || printf '%s\n\n%s\n%s\n' '# e2e isolated reruns' \
    '| 日期 | suite | 读不出的原因 | 同期持锁者 | 单跑结果 |' '|---|---|---|---|---|' >"$f"
  for v in "$rerun_when" "$1 on $HOST" "$rerun_why" "$rerun_window${rerun_load:+; load1 at rerun $rerun_load}" "$2"; do
    cell=${v//|/\\|}
    row+="| ${cell//$'\n'/ } "
  done
  printf '%s|\n' "$row" >>"$f"
}

# rerun_if_wanted SUITE STATE_DIR DOCK_MAX: after the first run, the solo
# rerun when wants_rerun says so (start reset for it).  Fails, with the
# suite failed and rc set, when this run has had RERUN_CAP of them
# already: that many unreadable checks say the host is not quiet enough
rerun_if_wanted() {
  wants_rerun "$1" "$lock" "$suite_rc" "$left_rc" "$left_ls" || return 0
  if (( reruns >= RERUN_CAP )); then
    echo "==> too many isolated reruns: $1 would be number $((reruns + 1)) in this run" \
      "(state dir kept: $HOST:$current_sd); starting no other suite" >&2
    kept_sds+=("$current_sd")
    results+=("FAIL  $1  (too many isolated reruns: it would need solo rerun $((reruns + 1)) of this run)")
    rc=1
    return 1
  fi
  reruns=$((reruns + 1))
  start=$(date +%s)
  rerun_alone "$@"
}

# undecided SUITE: its solo rerun got no gui hold: neither clean nor
# left, taken again in the next round
undecided() {
  echo "==> UNDECIDED  $1: its solo rerun got no gui hold of $HOST within 1800s"
  results+=("UNDECIDED  $1  (first run unreadable; the solo rerun got no gui hold)")
  note_rerun "$1" "UNDECIDED: no gui hold within 1800s"
  drop_sandbox "$current_sd"
  current_sd=""
  unmeasured=1
}

# rerun_verdict SUITE: after record_result, the solo rerun's verdict noted
# and the suite's summary line marked as a rerun's
rerun_verdict() {
  note_rerun "$1" "${results[${#results[@]} - 1]}"
  results[${#results[@]} - 1]+="  (solo rerun under gui: the first run was unreadable)"
}

# not_started SUITE: it never ran, a job of ours holding the lock for
# MAX_WAIT; not the suite's failure, and no later suite runs either
not_started() {
  echo "NOT STARTED: $1: a job of ours held $HOST's lock for ${MAX_WAIT}s; starting no other suite" >&2
  results+=("NOT STARTED  $1  (a job of ours held $HOST's lock for ${MAX_WAIT}s)")
  drop_sandbox "$current_sd"
  not_started=1
}

# fetch_readings SUITE: a suite that records readings leaves them in the
# remote tree, which nothing else copies back
fetch_readings() {
  local f
  case $1 in
    test-awake-cost.sh) f=awake-cost ;;
    measure-active.sh) f=active ;;
    *) return 0 ;;
  esac
  mkdir -p "$ROOT/bench/results"
  scp -q "${SSH_CLEANUP[@]}" "${HOST}:${REMOTE_DIR}/bench/results/$f-*.json" "$ROOT/bench/results/" </dev/null || true
}
