#!/usr/bin/env bash
# bin/test-e2e-remote.sh — run the window-opening E2E suites on the
# remote Mac instead of the machine someone is working on.
#
# Why: these scripts launch a real sandbox marspot, with real windows.
# On the interactive machine they land on top of whatever the user is
# doing, and a crash in the sandbox pops the system's crash reporter at
# them (both happened, 2026-09-28).  They also take tens of minutes
# when that machine is busy.  The runner has a console login, so it can
# put the windows somewhere nobody is looking.
#
# Usage:
#   bin/test-e2e-remote.sh                       # every suite in DEFAULT_SUITES (bin/_e2e-suites.sh)
#   bin/test-e2e-remote.sh test-window-close-order.sh test-multi-window.sh
#   E2E_SUITE_TIMEOUT=1800 bin/test-e2e-remote.sh test-multi-window.sh
#   HOST=<host> bin/test-e2e-remote.sh
#   E2E_ENV=NAME=value bin/test-e2e-remote.sh      # one more variable for every suite
#   E2E_UNTIL=+40m bin/test-e2e-remote.sh          # how long each hold of the host's lock
#                                                  # is expected to last, for whoever queues
#                                                  # behind it (`bench-lock status`)
#   E2E_FEATURES=latency-trace bin/test-e2e-remote.sh measure-latency.sh
#   REMOTE_NAME=my-tree bin/test-e2e-remote.sh     # a remote tree of its own
#   E2E_EXCLUSIVE="test-session-ownership.sh" bin/test-e2e-remote.sh test-session-ownership.sh
#                                                  # one of the suites that must have the
#                                                  # Dock to themselves: run under gui, and
#                                                  # again in a gui hold of its own when
#                                                  # another job's window showed up in it
#
# The update suites sign their feed with a key generated for the run;
# the build they test accepts it only with the `test-update-key` feature
# on and a state dir set.
#
# Contract:
#   - shares the host     : the build holds the host's bench lock shared
#                           (`heavy`); each window suite takes `gui`, one
#                           at a time per host beside heavy jobs, which a
#                           measurement waits for; a measuring suite takes
#                           `bench` on the bench host only, whatever HOST
#                           says, where `E2E_LOCK=bench` takes it for
#                           every suite and builds inside that hold (the
#                           window hosts grant no bench).  A passing
#                           suite whose check in its gui hold could not
#                           be read runs once more alone, under gui on the
#                           same host or, for a slow host, bench on the
#                           bench host (rerun_alone), its result added to
#                           the local record of isolated reruns; one that
#                           gets no such hold in time is UNDECIDED, and needing a fourth in
#                           one run fails it (bin/_e2e-lock-kind.sh)
#   - not beside our own  : a suite starts only while no other job of
#                           ours holds the host's lock (run_held), waited
#                           for up to E2E_MAX_WAIT; the Dock may hold as
#                           many of its tiles at once as its file says
#                           (dock_tiles_max)
#   - bounded             : each suite is stopped after E2E_SUITE_TIMEOUT
#                           seconds (default 900); the build after
#                           E2E_BUILD_TIMEOUT (default 1800)
#   - GUI                 : runs in the ssh login of the console user,
#                           which reaches the console session; checked
#                           before the copy (check_console), or windows
#                           cannot be created at all
#   - its own sandbox     : each suite gets a state dir of its own, and
#                           the cleanup stops the processes recorded
#                           there and nothing else on the host
#   - one process group   : which a stop ends whole (bin/_e2e-run-group.sh)
#   - honest              : exits 1 when any suite failed, or when the
#                           run's own paths are still on the host or
#                           cannot be listed (bin/_e2e-run-end.sh); 76 when none
#                           failed but a suite never started, a job of ours
#                           holding the lock for E2E_MAX_WAIT (no later
#                           suite runs); 3 when none
#                           failed but a measuring suite was read next
#                           to other work or never got the exclusive
#                           lock, or a solo rerun is UNDECIDED, which is
#                           neither a pass nor a regression: take it again
#                           on a quiet host
set -euo pipefail
# shellcheck source=bin/_e2e-run-group.sh
source "$(dirname "$0")/_e2e-run-group.sh"
run_as_group "$0" "$@"


ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# a window suite in neither list stops the run before anything remote
BIN="$ROOT/bin" "$ROOT/bin/test-e2e-suite-lists.sh" >&2 \
  || { echo "bin/test-e2e-suite-lists.sh failed; nothing was started" >&2; exit 2; }
# shellcheck source=bin/_e2e-suites.sh
source "$ROOT/bin/_e2e-suites.sh"
SUITES=("$@")
DEFAULT_RUN=0
(( ${#SUITES[@]} )) || { SUITES=("${DEFAULT_SUITES[@]}"); DEFAULT_RUN=1; }
# The suites that must have the host to themselves are left out of the
# default run unless E2E_EXCLUSIVE names them: run beside another job
# their reading of the Dock cannot be judged.
if (( DEFAULT_RUN )); then
  KEPT=()
  for suite in "${SUITES[@]}"; do
    if runs_alone "$ROOT/bin/$suite" && [[ " ${E2E_EXCLUSIVE:-} " != *" $suite "* ]]; then
      echo "==> $suite runs alone (E2E_EXCLUSIVE=\"$suite\" bin/test-e2e-remote.sh $suite); left out of the default run" >&2
    else
      KEPT+=("$suite")
    fi
  done
  SUITES=("${KEPT[@]}")
fi
REMOTE_NAME="${REMOTE_NAME:-e2e-marspot}"
# the measuring suites go to the bench host (bin/_e2e-measure-host.sh)
# shellcheck source=bin/_e2e-measure-host.sh
source "$ROOT/bin/_e2e-measure-host.sh"
measure_split
# picked before any of the limits below starts; they count only what runs
# on the runner (bin/_host.sh)
HOST="${HOST:-$(source "$ROOT/bin/_lib.sh" && marspot_host gui "$REMOTE_NAME")}"
# shellcheck source=bin/_e2e-hosts.sh
source "$ROOT/bin/_e2e-hosts.sh"
if ((measure_run)); then
  e2e_host_check bench "$HOST" "the measuring window suites"
else
  e2e_host_check gui "$HOST" "the window suites"
fi
# remote-sync always lands in ~/work/<name>, so that is where the
# run has to look.
REMOTE_DIR="work/$REMOTE_NAME"
SUITE_TIMEOUT="${E2E_SUITE_TIMEOUT:-900}"
BUILD_TIMEOUT="${E2E_BUILD_TIMEOUT:-1800}"
MAX_WAIT="${E2E_MAX_WAIT:-3600}"
RUN_ID="$(date +%H%M%S)$$"
RUN_START="$(date +%s)"
# Names the remote process group of whatever is running right now, so
# an interrupted run can stop exactly that and nothing else.
REMOTE_PIDF="/tmp/marspot-e2e-$RUN_ID.pgid"
# one run per remote copy: two runs would sync over each other's tree
LOCK_LOCAL="/tmp/marspot-e2e-remote.$REMOTE_NAME.lock.d"

# shellcheck source=bin/_lock-mark.sh
source "$ROOT/bin/_lock-mark.sh"
# the build's note in `bench-lock status`: ours, lasting E2E_UNTIL or its
# limit (a suite's is suite_until's)
until_for() { lock_until "${E2E_UNTIL:-$1}" e2e "$REMOTE_NAME"; }
MOST=() # each suite's Dock tile maximum, read only here, before the copy
for suite in "${SUITES[@]}"; do
  [[ -f "$ROOT/bin/$suite" ]] || { echo "no such suite: bin/$suite" >&2; exit 2; }
  most="$(dock_tiles_max "$ROOT/bin/$suite")" || { echo "refusing to run bin/$suite" >&2; exit 2; }
  MOST+=("$most")
  more="$(suite_features "$ROOT/bin/$suite")"
  [[ -z $more ]] || E2E_FEATURES="${E2E_FEATURES:+$E2E_FEATURES,}$more"
done

# the bench copy is shared with every other job in it, and so is its
# local lock, which a measuring run waits for (bin/_copy-lock.sh)
# shellcheck source=bin/_copy-lock.sh
source "$ROOT/bin/_copy-lock.sh"
lock_wait=0
# the receiving rsync waits for a measurement on the host; on the bench
# host that is as long as the measuring run waits for anything else
sync_wait=()
if ((measure_run)); then
  LOCK_LOCAL="$(bench_copy_lock "$REMOTE_NAME")"
  lock_wait=$MAX_WAIT
  sync_wait=(--max-wait "$MAX_WAIT")
fi
# the bench host's run of a solo rerun that gets the copy's lock or its
# sync in no time has got no bench hold in time: no verdict (3), which
# the run that started it records as undecided.  bench-lock giving up
# behind a measurement reaches the local rsync as the receiver dropping
# (12); remote-sync's own failures exit 2 and stay failures
no_hold_rc=1
[[ ${E2E_RERUN_ON_BENCH:-} != 1 ]] || no_hold_rc=3
copy_lock_take "$LOCK_LOCAL" test-e2e-remote "$lock_wait" || exit "$no_hold_rc"
run_group_note "$LOCK_LOCAL"
# each suite's hold's output, its in-hold check's result among it
HELD_OUT="$LOCK_LOCAL/held.out"

# shellcheck source=bin/_e2e-remote-lib.sh
source "$ROOT/bin/_e2e-remote-lib.sh"
# shellcheck source=bin/_e2e-run-end.sh
source "$ROOT/bin/_e2e-run-end.sh"
# shellcheck source=bin/_e2e-host-share.sh
source "$ROOT/bin/_e2e-host-share.sh"
# shellcheck source=bin/_e2e-lock-kind.sh
source "$ROOT/bin/_e2e-lock-kind.sh"
# shellcheck source=bin/_e2e-attempt.sh
source "$ROOT/bin/_e2e-attempt.sh"

# Told to stop (Ctrl-C, a TERM, the terminal or ssh going away): stop
# the suite running now, clean its sandbox, and start no other.
#
# The trap runs inside whatever command it interrupted, with that
# command's redirections: waiting in a hold, stdout is the filter of the
# hold's output (remote_held), which the same stop ends.  So the stop
# writes to the run's own output, saved here (7, 8).  That one may be
# gone too (a `| tee` ended by the same Ctrl-C): a write with no reader
# must not end the shell half way through the stop, by SIGPIPE or by
# errexit on the failed write, so PIPE is ignored and errexit is off.
# bash 3.2 keeps a failed write's text in its stdout buffer and the next
# command substitution's child flushes it into its own output, so nothing
# the stop and the EXIT trap decide on is read through one (run_group_end,
# copy_lock_held).
exec 7>&1 8>&2
current_sd=""
interrupted() {
  # a second signal does not start this again half way
  trap : INT TERM HUP
  trap '' PIPE
  set +e
  echo "==> interrupted; stopping the run on $HOST"
  stop_remote
  [[ -n $current_sd ]] && reap_sandbox "$current_sd"
  drop_run_files
  run_group_end
  exit 130
} >&7 2>&8
trap interrupted INT TERM HUP
trap 'copy_lock_drop "$LOCK_LOCAL"' EXIT

# the remote copy has no .git; the binaries built there and a suite that
# records readings name the commit by this, read before and after the sync
commit="$("$ROOT/bin/_git-sha.sh")"
check_console || exit 1
sync_rc=0
remote_sync "$HOST" --name "$REMOTE_NAME" ${sync_wait[@]+"${sync_wait[@]}"} || sync_rc=$?
((sync_rc == 0)) || exit "$((no_hold_rc == 3 && sync_rc == 12 ? 3 : sync_rc))"
commit="$("$ROOT/bin/_git-sha.sh" "$commit")"
copy_lock_held "$LOCK_LOCAL" || {
  echo "FAIL: $LOCK_LOCAL is no longer this run's ($(cat "$LOCK_LOCAL/who" 2>/dev/null || echo gone)); the copy may have been synced over" >&2
  exit 1
}

# With E2E_LOCK=bench every suite builds inside its own exclusive hold
# (bin/_build_then.sh): built under a shared hold first, it would wait
# behind every queued measurement and then queue again itself.  By
# default the build is one shared hold here, and a measuring suite then
# queues once for the exclusive hold it is read under.
if [[ ${E2E_LOCK:-heavy} != bench ]]; then
  echo "==> building release on $HOST"
  # the relay and its tools in a cargo run of their own, as in bin/_build_then.sh
  remote_tracked "source ~/.cargo/env && cd ~/$REMOTE_DIR && export MARSPOT_GIT_SHA=$commit && \
    /usr/local/bin/bench-lock heavy --max-wait $MAX_WAIT $(until_for "$BUILD_TIMEOUT") $(lock_key e2e build) bin/_bounded.sh $BUILD_TIMEOUT \
    sh -c 'cargo build --release ${E2E_FEATURES:+--features $E2E_FEATURES} --bin marspot-shell --bin marspot-core --bin marspot-session \
      && cargo build --release -p marspot-peer -p marspot-remote && cargo build --release -p marspot-relay -p marspot-relay-tools'" \
    >"$LOCK_LOCAL/build.log" 2>&1 || { tail -5 "$LOCK_LOCAL/build.log"; echo "FAIL: release build on $HOST" >&2; exit 1; }
  tail -2 "$LOCK_LOCAL/build.log"
  # macOS assesses a freshly built executable on its first exec, for an
  # unbounded time on a busy host; pay that here, outside every suite's
  # stopwatch.  Bounded, and waited for so a signal is not held up by it.
  ssh "${SSH_CLEANUP[@]}" "$HOST" "cd ~/$REMOTE_DIR && bin/_bounded.sh 120 sh -c \
    'for b in marspot-shell marspot-core marspot-session; do \
    MARSPOT_NO_REDIRECT=1 target/release/\$b --version >/dev/null 2>&1; done'" </dev/null &
  SSH_PID=$!
  wait "$SSH_PID" || true
  SSH_PID=""
fi

note_known_leftovers

# A measuring suite's knobs (`IDLE_*`) are set here and read there, and
# so is anything listed in E2E_ENV ("K=V K=V", e.g. a soak's duration).
fwd=""
while IFS= read -r kv; do fwd+=" $(printf '%q' "$kv")"; done < <(env | grep -E '^IDLE_[A-Z_]+=' || true)
for kv in ${E2E_ENV:-}; do fwd+=" $(printf '%q' "$kv")"; done
fwd+=" E2E_COMMIT=$commit MARSPOT_GIT_SHA=$commit"
# a measuring run launches copies under the bench copy's run/<run-id>/,
# made inside the exclusive hold (bin/_build_then.sh)
((measure_run)) && fwd+=" E2E_BENCH_RUN=1 MARSPOT_BENCH_LOCKED=1"

rc=0
unmeasured=0
not_started=0
reruns=0
results=()
i=0
for suite in "${SUITES[@]}"; do
  i=$((i + 1))
  # whoever took the copy's lock from us may be running beside us now
  if ! copy_lock_held "$LOCK_LOCAL"; then
    echo "FAIL: $LOCK_LOCAL is no longer this run's ($(cat "$LOCK_LOCAL/who" 2>/dev/null || echo gone)); starting no other suite" >&2
    rc=1
    break
  fi
  echo
  echo "════ $suite on $HOST ════"
  # gui, or bench for a measurement (bin/_e2e-lock-kind.sh)
  suite_lock "$suite"
  rerun=0
  start=$(date +%s)
  run_suite "$suite" "/tmp/msp-e2e-$RUN_ID-$i" "${MOST[i - 1]}"
  rerun_if_wanted "$suite" "/tmp/msp-e2e-$RUN_ID-${i}r" "${MOST[i - 1]}" || break
  (( suite_rc != OWN_JOB_RC )) || { not_started "$suite"; break; }
  secs=$(( $(date +%s) - start ))
  if (( rerun == 2 )) || rerun_unheld; then
    rerun_settle "$suite" || break
    continue
  fi
  fetch_readings "$suite"
  record_result
  (( ! rerun )) || rerun_verdict "$suite"
  current_sd=""
  if (( left_rc != 0 )) && ! stopped_from_outside "$suite_rc"; then
    echo "==> $suite $left_why; starting no other suite" >&2
    break
  fi
  if stopped_from_outside "$suite_rc"; then
    echo "==> $suite was stopped from outside (exit $suite_rc); starting no other suite" >&2
    stop_remote
    break
  fi
done
drop_run_files
note_own_left
note_old_runs

echo
echo "════ summary ($HOST) ════"
printf '  %s\n' "${results[@]}"
(( rc == 0 && not_started )) && rc=$OWN_JOB_RC
(( rc == 0 && unmeasured )) && rc=3
measure_part
exit $rc
