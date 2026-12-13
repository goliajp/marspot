# shellcheck shell=bash
# bin/_e2e-suites.sh — what bin/test-e2e-remote.sh knows about each suite:
# whether a default run takes it, whether it is a measurement, whether
# its app keeps a Dock tile, and how many tiles of it the Dock may hold
# at once.  Sourced; defines three lists and functions only.

# Every window suite is in one of the two lists below: what a run with
# no suites named runs, or left out of it for the reason given.
# bin/test-e2e-suite-lists.sh fails on a window suite in neither.
# shellcheck disable=SC2034 # read by the scripts that source this
DEFAULT_SUITES=(
  test-shell-core.sh
  test-update-flow.sh
  test-rollback.sh
  test-manual-rollback.sh
  test-shell-rollback-loop.sh
  test-l3-execv-probe.sh
  test-crash-guard.sh
  test-window-close-order.sh
  test-close-last-pane.sh
  test-all-shells-exit.sh
  test-multi-window.sh
  test-panel-behaviour.sh
  test-sidebar-marks.sh
  test-pane-new-window.sh
  test-commands.sh
  test-theme-switch.sh
  test-font-switch.sh
  test-language-switch.sh
  test-single-instance.sh
  test-two-sandboxes.sh
  test-session-ownership.sh
  test-one-app-record.sh
  test-coalition-reclaim.sh
  test-reseat-bound.sh
  test-reopen-after-quit.sh
  test-quit-after-update.sh
  test-quit-right-after-update.sh
  test-cc-profile-switch.sh
  test-kept-identity.sh
  test-codex-profile-switch.sh
  test-codex-refresh.sh
  test-codex-refresh-real.sh
  test-codex-follow.sh
  test-codex-auto-switch.sh
  test-agent-handoff.sh
  test-peerbus.sh
  test-codex-pane-identity.sh
  test-remote-convo.sh
  test-kimi.sh
  test-zombie-watch.sh
  test-model-guard.sh
  test-real-update.sh
  test-restart-stale-bundle.sh
  test-negative-update.sh
  test-adversarial-update.sh
  test-state-map.sh
  test-helper-strip.sh
  test-pane-control.sh
  test-pane-open-name.sh
  test-pane-peek.sh
  test-agent-control.sh
  test-pane-lock.sh
  test-codex-thread-locks.sh
  test-idle-wakeups.sh
  test-remote-idle.sh
  test-idle-exit-codes.sh
  test-awake-cost.sh
)

# The window suites a default run leaves out, each `name: reason`.  Run
# them by naming them.
E2E_EXCLUDED=(
  "test-frame-pairings.sh: needs a second, older build (PAIR_OLD) and the latency-trace feature"
  "test-frame-out-of-sight.sh: a measurement of frames drawn, needs the latency-trace feature"
  "test-presenting-footprint.sh: a measurement of footprint, read under the bench lock with the host quiet"
  "test-webpane.sh: builds madcawl's host from the pinned commit, which no other suite needs"
  "test-mixed-versions.sh: needs a second, older build of the app"
  "test-release-update.sh: takes a notarised disk image and a rehearsed release; part of the release checks"
  "test-fresh-install.sh: takes a notarised disk image and an empty HOME; part of the release checks"
  "test-helper-container.sh: needs docker, which the runner has not; opens no window"
  "test-helpers-real.sh: real agents and real accounts, which never run on a runner"
  "test-embed-launchd.sh: the only way embed acceptance 4 runs; loads a launchd job into the runner's GUI domain and opens no window; syncs and takes the lock itself, so run it directly, not through bin/test-e2e-remote.sh; part of the release checks"
)

# The suites left out of a default run that must pass before a release:
# every exclusion whose reason says "part of the release checks" is in
# this list, and bin/test-e2e-suite-lists.sh fails otherwise, so none of
# them can drop out of the release checks unnoticed.
RELEASE_SUITES=(
  test-release-update.sh
  test-fresh-install.sh
  test-embed-launchd.sh
)

# excluded_reason NAME: the reason NAME is left out, or nothing
excluded_reason() {
  local e
  for e in "${E2E_EXCLUDED[@]}"; do
    [[ ${e%%: *} == "$1" ]] && { echo "${e#*: }"; return 0; }
  done
  return 1
}

# The suites that are measurements, run on the bench host under bench:
# the budgeted ones (has_budget) and the measure-*.sh tools, which only
# report a reading and exit 1 on any failure of their own.
is_measurement() {
  has_budget "$1" && return 0
  [[ $1 == measure-app-footprint.sh || $1 == measure-latency.sh || $1 == measure-pane-control.sh \
    || $1 == measure-shader-warm.sh || $1 == measure-startup.sh ]]
}

# The measurements with a budget.  Their exit codes are the four of
# bin/measure-idle-marspot.sh: 1 is over budget, 2 the instrument
# failing, 3 a host too busy to read.
has_budget() {
  [[ $1 == test-idle-wakeups.sh || $1 == test-remote-idle.sh || $1 == measure-idle-marspot.sh || $1 == test-awake-cost.sh \
    || $1 == measure-active.sh || $1 == test-presenting-footprint.sh ]]
}

# Exit 3 from these means a measurement in them was read on a busy host
# and everything else passed.
may_be_unmeasured() {
  is_measurement "$1" || [[ $1 == soak-l3.sh ]]
}

# Exit 3 from these means a state the suite sets out to make was one the
# system would not let it make, the system's own record naming why, and
# no check failed.
may_be_unmade() {
  [[ $1 == test-one-app-record.sh ]]
}

# rc3_says SUITE: the verdict and reason of exit 3 from SUITE, neither a
# pass nor a regression ("BUSY|why" or "UNMADE|why"); nothing when exit 3
# is a failure of SUITE
rc3_says() {
  if may_be_unmeasured "$1"; then echo "BUSY|not measured: ${HOST:-the host} was busy"
  elif may_be_unmade "$1"; then echo "UNMADE|a state could not be made: the system gave its coalition to another program, named in the suite's summary"
  fi
}

# The suites whose app keeps its Dock tile.  Every other suite runs the
# app with MARSPOT_TEST_NO_DOCK, as an accessory app: no tile, nothing
# for the runner's Dock to keep.  These keep it because what they test
# is the app as a regular one:
#   - its LaunchServices record and the sessions' coalition (lsappinfo
#     treats a program with no Dock tile differently: see
#     test-reseat-bound.sh), and the record going from accessory back to
#     regular when the resident is opened again;
#   - activating it and making a window key before a close
#     (test-multi-window.sh).
# Their tiles are counted by the check in the hold (_e2e-suite-clean.sh)
# against the maximum each declares (dock_tiles_max), and the walks
# among them quit only once the Dock dropped the app's tile
# (_ownership-quit.sh).  test-reopen-after-quit.sh switches the resident
# from accessory back to regular, which is what a user's open after a
# quit does; it quits only once the window is up and answered, after the
# Dock dropped the last tile (on mini2 its inserts stayed at the same
# index, two at most at once), and the probe after it says whether one
# was left.  test-quit-after-update.sh compares the shell's coalition as
# lsappinfo lists it, which it lists for an accessory app as for a
# regular one.
keeps_dock_tile() {
  case $1 in
    test-session-ownership.sh | test-one-app-record.sh | test-coalition-reclaim.sh | test-reseat-bound.sh \
      | test-reopen-after-quit.sh | test-multi-window.sh) return 0 ;;
    *) return 1 ;;
  esac
}

# runs_alone FILE: the suite in FILE carries the line
#   # e2e-alone: why
# and runs only with the host to itself (E2E_EXCLUSIVE), never in the
# default run beside other jobs.
runs_alone() {
  grep -qE '^# e2e-alone: [^[:space:]]' "${1:?suite file}"
}

# dock_tiles_max FILE: the most tiles of its own the Dock may hold at once
# while the suite in FILE runs, from its one line
#   # e2e-dock-tiles-max: N  why N
# and 2 when it has none: the app's tile, and its next image's while the
# Dock still holds the last one.  N is the most tiles of the suite's
# regular apps present at one moment by design, a gone program's tile
# counted until the Dock drops it; the reason names that moment and each
# program in it.  The number is reviewed with the suite;
# nothing at run time raises it.  A line that names the key but is not of
# that form, or a second one, is refused rather than read as the default
DOCK_TILES_KEY="e2e-dock-tiles-max"
dock_tiles_max() {
  local lines n
  lines="$(grep -E "^#[[:space:]]*$DOCK_TILES_KEY" "${1:?suite file}")" || {
    [[ -r $1 ]] || { echo "${1##*/}: cannot be read" >&2; return 2; }
    echo 2
    return 0
  }
  n="$(grep -c . <<<"$lines")"
  if (( n != 1 )); then
    echo "${1##*/}: $n lines name $DOCK_TILES_KEY, one at most" >&2
    return 2
  fi
  if [[ ! $lines =~ ^#\ $DOCK_TILES_KEY:\ ([1-9][0-9]?)[[:space:]]+[^[:space:]] ]]; then
    echo "${1##*/}: malformed: '$lines' (wanted '# $DOCK_TILES_KEY: N  reason', N from 1 to 99)" >&2
    return 2
  fi
  echo "${BASH_REMATCH[1]}"
}

# suite_features FILE: the cargo features the suite in FILE needs built
# in, from its line
#   # e2e-features: a,b
# or nothing.  The run builds once, with every suite's features.
suite_features() {
  sed -n 's/^# e2e-features: \([a-z0-9,-]*\)$/\1/p' "${1:?suite file}" | head -1
}
