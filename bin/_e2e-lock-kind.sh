# shellcheck shell=bash
# shellcheck disable=SC2034 # lock and run are read by bin/test-e2e-remote.sh
# bin/_e2e-lock-kind.sh — which hold of the runner's bench lock a window
# suite of bin/test-e2e-remote.sh runs under, and what its --until says.
# Sourced after bin/_e2e-suites.sh and bin/_lock-mark.sh, with MAX_WAIT,
# BUILD_TIMEOUT and SUITE_TIMEOUT set.
#
#   gui   : every window suite, the ones named in E2E_EXCLUSIVE too, and
#           the solo rerun on the same host (rerun_lock).  One gui job per
#           host at a time, beside heavy jobs (builds, tests); a bench
#           waits for it as for a heavy one.  A suite named in
#           E2E_EXCLUSIVE still needs a Dock nobody else opens windows on:
#           when its in-hold check could not be read (clean=2) it is run
#           once more in a gui hold of its own
#   bench : a measuring suite, only in the bench host's measuring run,
#           which sets E2E_LOCK=bench and builds every suite inside that
#           hold; and the solo rerun of a suite whose check could not be
#           read because the host was too slow (rerun_class load), in a
#           measuring run of that one suite (E2E_RERUN_ON_BENCH,
#           rerun_bench_lock).  Refused anywhere else: the runners grant
#           bench only to the bench host (/usr/local/etc/bench-lock.roles;
#           the window hosts refuse it from 2026-12-17), and the window
#           hosts are never held whole, other projects' simulators run
#           there too
#   heavy : only the build, which test-e2e-remote.sh takes itself
#
# Every hold is taken by its own ssh login, never inside another: bench
# inside gui is refused by bench-lock (exit 2), and gui inside a heavy
# hold would take only the gui lock.

# expected_secs SUITE: how long the suite's hold lasted on mini2, the 90th
# percentile of the passing runs of 2026-11-27..30 (wait for the lock
# included); empty for a suite with no reading
expected_secs() {
  case $1 in
    test-shell-core.sh) echo 121 ;;
    test-update-flow.sh) echo 16 ;;
    test-rollback.sh) echo 19 ;;
    test-manual-rollback.sh) echo 14 ;;
    test-shell-rollback-loop.sh) echo 15 ;;
    test-l3-execv-probe.sh) echo 16 ;;
    test-crash-guard.sh) echo 25 ;;
    test-window-close-order.sh) echo 50 ;;
    test-close-last-pane.sh) echo 65 ;;
    test-all-shells-exit.sh) echo 48 ;;
    test-multi-window.sh) echo 117 ;;
    test-panel-behaviour.sh) echo 77 ;;
    test-sidebar-marks.sh) echo 37 ;;
    test-pane-new-window.sh) echo 16 ;;
    test-commands.sh) echo 81 ;;
    test-theme-switch.sh) echo 44 ;;
    test-font-switch.sh) echo 110 ;;
    test-language-switch.sh) echo 25 ;;
    test-single-instance.sh) echo 61 ;;
    test-two-sandboxes.sh) echo 45 ;;
    test-session-ownership.sh) echo 223 ;;
    test-one-app-record.sh) echo 127 ;;
    test-coalition-reclaim.sh) echo 110 ;;
    test-reseat-bound.sh) echo 100 ;;
    test-reopen-after-quit.sh) echo 762 ;;
    test-quit-after-update.sh) echo 267 ;;
    test-quit-right-after-update.sh) echo 368 ;;
    test-cc-profile-switch.sh) echo 50 ;;
    test-codex-profile-switch.sh) echo 59 ;;
    test-codex-refresh.sh) echo 121 ;;
    test-codex-refresh-real.sh) echo 125 ;;
    test-codex-follow.sh) echo 95 ;;
    test-codex-auto-switch.sh) echo 43 ;;
    test-agent-handoff.sh) echo 61 ;;
    test-peerbus.sh) echo 77 ;;
    test-kimi.sh) echo 704 ;;
    test-zombie-watch.sh) echo 98 ;;
    test-model-guard.sh) echo 47 ;;
    test-real-update.sh) echo 147 ;;
    test-negative-update.sh) echo 108 ;;
    test-adversarial-update.sh) echo 29 ;;
    test-state-map.sh) echo 133 ;;
    test-idle-wakeups.sh) echo 781 ;;
    test-idle-exit-codes.sh) echo 30 ;;
    test-awake-cost.sh) echo 2607 ;;
    # no percentile: one passing run each on 2026-11-30 (the suites' first in
    # the default set), the driver's PASS seconds, the in-lock check and the
    # wait for the lock included as above
    test-helper-strip.sh) echo 455 ;;
    test-pane-control.sh) echo 55 ;;
    # no reading yet: about as long as test-pane-control.sh
    test-pane-open-name.sh) echo 60 ;;
    # its gui hold in bench-lock's log, one passing run of 2026-11-30
    test-pane-peek.sh) echo 49 ;;
    test-agent-control.sh) echo 507 ;;
    test-codex-thread-locks.sh) echo 71 ;;
    # one passing run of 2026-12-02, the driver's seconds as above
    test-restart-stale-bundle.sh) echo 80 ;;
    # nearest-rank 90th percentile of the passing runs of 2026-12-01..05,
    # the driver's seconds as above (test-remote-idle.sh's include its wait
    # for the bench host's lock)
    test-kept-identity.sh) echo 137 ;;
    test-remote-convo.sh) echo 334 ;;
    test-pane-lock.sh) echo 315 ;;
    test-remote-idle.sh) echo 2317 ;;
  esac
}

# suite_until SUITE [EXTRA_SECS] [KIND]: the --until words of SUITE's hold,
# "+Nm marspot-job KIND SUITE" (KIND e2e by default), N its expected
# minutes (the suite's limit when it has no reading) plus EXTRA_SECS,
# rounded up; E2E_UNTIL, when set, is the WHEN instead
suite_until() {
  local secs
  secs="$(expected_secs "$1")"
  secs=$(( ${secs:-$SUITE_TIMEOUT} + ${2:-0} ))
  lock_until "${E2E_UNTIL:-+$(( (secs + 59) / 60 ))m}" "${3:-e2e}" "$1"
}

# suite_lock SUITE: sets lock (bench-lock's mode and options) and run
# (the command in the hold) for SUITE's first run.  The key is the
# suite's, marspot:e2e:SUITE, or marspot:e2e:bench-SUITE for a hold that
# builds before it runs the suite.  A measuring suite outside the bench
# host's measuring run (bin/_e2e-measure-host.sh) is refused, exit 2: it
# would hold bench on a window host for the length of its reading; so is
# E2E_LOCK=bench outside that run
suite_lock() {
  run="bin/_bounded.sh $SUITE_TIMEOUT bin/$1"
  if is_measurement "$1" && ((!${measure_run:-0})); then
    echo "refusing to run $1 outside the bench host's measuring run" >&2
    return 2
  fi
  if [[ ${E2E_LOCK:-} == bench || ${E2E_RERUN_ON_BENCH:-} == 1 ]] && ((!${measure_run:-0})); then
    echo "refusing E2E_LOCK=bench or E2E_RERUN_ON_BENCH outside the bench host's measuring run" >&2
    return 2
  fi
  if [[ ${E2E_RERUN_ON_BENCH:-} == 1 ]]; then
    rerun_bench_lock "$1"
  elif [[ ${E2E_LOCK:-} == bench ]]; then
    lock="bench --max-wait $MAX_WAIT $(suite_until "$1" "$BUILD_TIMEOUT") $(lock_key e2e "bench-${1%.sh}")"
    run="bin/_build_then.sh $BUILD_TIMEOUT $SUITE_TIMEOUT ${E2E_FEATURES:--} $1"
  else
    lock="gui --max-wait $MAX_WAIT $(suite_until "$1") $(lock_key e2e "${1%.sh}")"
  fi
}

# rerun_lock SUITE: sets lock and run for the one solo rerun on the same
# host of a suite whose check in its gui hold could not be read for
# another job's windows, apps or Dock tiles, or for a reason not known
# (rerun_class screen or unknown).  A gui hold is the one window job a
# host runs at a time; the host's load is written into the record of
# reruns (rerun_alone)
rerun_lock() {
  run="bin/_bounded.sh $SUITE_TIMEOUT bin/$1"
  lock="gui --max-wait 1800 $(suite_until "$1" 0 "isolated rerun") $(lock_key e2e "isolated-${1%.sh}")"
}

# rerun_bench_lock SUITE: sets lock and run for the solo rerun of a suite
# whose check could not be read because the host was too slow (rerun_class
# load), in the bench host's measuring run of that suite
# (E2E_RERUN_ON_BENCH): bench, so no other job runs beside it, built inside
# the hold and launched from the bench copy's run/<run-id>/, which goes
# before the hold is let go (bin/_build_then.sh, E2E_BENCH_RUN): the only
# programs that host lets open a window, and only while the hold lasts
rerun_bench_lock() {
  lock="bench --max-wait 1800 $(suite_until "$1" "$BUILD_TIMEOUT" "isolated rerun") $(lock_key e2e "isolated-bench-${1%.sh}")"
  run="bin/_build_then.sh $BUILD_TIMEOUT $SUITE_TIMEOUT ${E2E_FEATURES:--} $1"
}

# The reasons an in-hold check gives for not being read (its `unread:`
# lines, bin/_e2e-suite-clean.py) that say the host was too slow: a log
# query or the sandbox's stop that did not finish in its time, the Dock
# logging a line later than the probe waited for
RERUN_LOAD_RE="^(tcc capture: before the run: the log stream did not start within 10 s|dock log: log show gave no output|stop: the stop of the sandbox exited 124"
RERUN_LOAD_RE+="|dock: tiles at once: the suite's tile at .* came before the Dock logged the probe's tile gone"
RERUN_LOAD_RE+="|dock probe (before|after) the suite: the Dock logged no tile (removal|for the probe) within 15 s)"
# The reasons that name another job's window, app, Dock tile, Dock or lock
# take on the host: screen contention, which a gui hold is the lock for
RERUN_SCREEN_RE="another job|foreground (system )?app added|a Dock other than|index fell|the Dock restarted"
RERUN_SCREEN_RE+="|lock take in the start second|registration outside|more than one tile|not settled"

# rerun_class LEFT_LS: why the first run's check could not be read: screen
# (a reason names another job's window, app or Dock tile, or an exclusive
# suite saw a foreign app, whatever else was unread beside it), load
# (every reason is the host being slow, RERUN_LOAD_RE), or unknown
# (anything else, or no reason given)
rerun_class() {
  local why line load=0 other=0
  if [[ $1 =~ (^|$'\n')info:\ foreign\ app ]]; then
    echo screen
    return 0
  fi
  why="$(sed -n 's/^unread: //p' <<<"$1")"
  if [[ -z $why ]]; then
    echo unknown
    return 0
  fi
  while IFS= read -r line; do
    if [[ $line =~ $RERUN_SCREEN_RE ]]; then
      echo screen
      return 0
    fi
    if [[ $line =~ $RERUN_LOAD_RE ]]; then load=1; else other=1; fi
  done <<<"$why"
  if ((load && !other)); then echo load; else echo unknown; fi
}

# The window suites whose solo rerun may go to the bench host: each was
# read, with everything it sources and runs, and launches nothing but the
# copies a bench run puts in its run/<run-id>/ (DEV_TARGET, marspot_bin,
# MARSPOT_BENCH_BIN_DIR), the only programs that host lets open a window.
# A suite is added only after the same reading; matching its text for
# target paths cannot tell, a helper it sources may name them (the four
# Dock suites' bin/_ownership-lib.sh launches $ROOT/target/release and
# builds a bundle under /tmp).  Of the default window suites only
# test-idle-exit-codes.sh qualifies, as it launches no marspot binary at
# all; every other one sets its binaries to $ROOT/target/release
BENCH_RUNNABLE=(test-idle-exit-codes.sh)

# bench_runnable SUITE: SUITE is in BENCH_RUNNABLE
bench_runnable() {
  [[ " ${BENCH_RUNNABLE[*]} " == *" ${1:?suite} "* ]]
}

# wants_rerun SUITE LOCK SUITE_RC LEFT_RC LEFT_LS: the first run was
# under gui, the suite itself passed or could not make a state
# (may_be_unmade; a failed suite stays failed), and
# its check inside the hold ran but could not be read (clean=2; not a
# check that never ran), or SUITE is named in E2E_EXCLUSIVE and the check
# saw another job's app come up in its window, which a shared window
# reports only as info
wants_rerun() {
  [[ $2 == gui\ * ]] || return 1
  [[ $3 -eq 0 ]] || { [[ $3 -eq 3 ]] && may_be_unmade "$1"; } || return 1
  [[ $4 -eq 5 && $5 =~ (^|$'\n')clean=2($'\n'|$) ]] && return 0
  [[ " ${E2E_EXCLUSIVE:-} " == *" $1 "* && $4 -eq 0 && $5 =~ (^|$'\n')info:\ foreign\ app ]]
}

# never_held SUITE_RC LEFT_LS: bench-lock gave up (75) before running the
# command, so the hold wrote no result file: neither a clean= nor a
# suite_rc= line.  A suite that got the hold and exited 75 itself has both
never_held() {
  [[ $1 -eq 75 && ! $2 =~ (^|$'\n')(clean|suite_rc)= ]]
}

# at most this many solo reruns in one run; needing one more stops it
RERUN_CAP=3
