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
  # nothing a suite opened may outlive it: the check made inside the hold
  left_ls="$(read_clean "$current_sd")" || left_rc=$?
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
# more under bench, with nothing beside it.  Prints the line that goes in
# the record of isolated reruns: when, which suite, why, who else held
# the lock in the first run's window.  The rerun's own verdict is the
# suite's; one that got no bench hold in time is undecided (suite_rc 75)
rerun_alone() {
  local why window
  why="$(grep -E '^unread: ' <<<"$left_ls" | sed 's/^unread: //' | paste -sd ';' -)"
  [[ -n $why ]] || why="$(grep -E '^info: foreign app' <<<"$left_ls" | sed 's/^info: //' | paste -sd ';' -)"
  window="$(grep -E '^window: ' <<<"$left_ls" | sed 's/^window: //' | head -1)"
  echo "==> isolated rerun: $(date '+%Y-%m-%d %H:%M') $1 on $HOST: first run unreadable (${why:-no reason given});" \
    "window: ${window:-not said}; running it again alone under bench"
  drop_sandbox "$current_sd"
  rerun_lock "$1"
  run_suite "$1" "$2" "$3"
  rerun=1
}
