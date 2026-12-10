# shellcheck shell=bash
# shellcheck disable=SC2034 # the variables set here are read by bin/test-e2e-remote.sh
# bin/_e2e-measure-host.sh — the measuring window suites (is_measurement)
# go to the bench host, not the window host.  Sourced by
# bin/test-e2e-remote.sh after SUITES is known and before HOST is chosen.
#
# A measurement holds the host's bench lock exclusively for as long as it
# reads (test-idle-wakeups.sh about 13 minutes, test-awake-cost.sh 45),
# and the window host is shared by every project's tests; the bench host
# is there for exactly that.  The bench host opens no window of a job
# unless the program lives under ~/work/bench-marspot/ and the bench lock
# is held from there, and runs no heavy job.  So a measuring run there:
#   - uses the copy bin/bench-remote.sh keeps (E2E_BENCH_COPY, by default
#     bench-marspot) and that copy's local lock (bin/_copy-lock.sh), so
#     no two jobs sync over each other; a run that finds another one
#     going waits for it
#   - builds inside each suite's bench hold (E2E_LOCK=bench), never heavy
#   - launches copies of the binaries under run/<run-id>/ in that copy,
#     made inside the hold and deleted before it is let go
#     (bin/_build_then.sh, bench_run_begin in bin/_lib.sh)
# HOST names the window suites' host only: a measurement goes to the
# bench host whatever HOST says, and a bench host that is the window host
# is refused rather than held for the length of a reading.

# measure_split: takes the measuring suites out of SUITES into
# MEASURE_SUITES.  When only measuring suites were asked for, this run
# becomes the measuring run itself (measure_run=1) instead, on the bench
# host; it exits 2 when that host is the window host.  E2E_RERUN_ON_BENCH=1
# (set only by the solo rerun of bin/_e2e-attempt.sh) makes the run of its
# one window suite a measuring run too
measure_split() {
  local s rest=() window
  MEASURE_SUITES=()
  measure_run=0
  if [[ ${E2E_RERUN_ON_BENCH:-} == 1 ]]; then
    if ((${#SUITES[@]} != 1)) || is_measurement "${SUITES[0]}"; then
      echo "refusing E2E_RERUN_ON_BENCH for '${SUITES[*]}': it reruns one window suite" >&2
      exit 2
    fi
  else
    for s in "${SUITES[@]}"; do
      if is_measurement "$s"; then MEASURE_SUITES+=("$s"); else rest+=("$s"); fi
    done
    ((${#MEASURE_SUITES[@]})) || return 0
    if ((${#rest[@]})); then
      SUITES=("${rest[@]}")
      [[ -z ${HOST:-} ]] || echo "==> HOST=$HOST is for the window suites; ${MEASURE_SUITES[*]} go to the bench host" >&2
      return 0
    fi
  fi
  measure_run=1
  MEASURE_SUITES=()
  REMOTE_NAME="${E2E_BENCH_COPY:-bench-marspot}"
  E2E_LOCK=bench
  [[ -z ${HOST:-} ]] || echo "==> HOST=$HOST is for the window suites; the measuring suites go to the bench host" >&2
  # shellcheck source=bin/_lib.sh
  HOST="$(source "$ROOT/bin/_lib.sh" && marspot_host bench "$REMOTE_NAME")"
  # shellcheck source=bin/_lib.sh
  window="$(source "$ROOT/bin/_lib.sh" && marspot_host_named gui)"
  if [[ $HOST == "$window" ]]; then
    echo "refusing: the bench host $HOST is the window host; a measurement holds bench for its whole reading" >&2
    exit 2
  fi
}

# measure_part: runs MEASURE_SUITES as a measuring run of their own, a
# process of this run's group, and sets rc to the worse of the two runs'
# codes: a failure, then a suite that never started (76), then no
# verdict (3)
measure_part() {
  local mrc=0 c
  ((${#MEASURE_SUITES[@]})) || return 0
  echo
  echo "==> the measuring suites (${MEASURE_SUITES[*]}) go to the bench host"
  env -u HOST "$ROOT/bin/test-e2e-remote.sh" "${MEASURE_SUITES[@]}" || mrc=$?
  for c in "$rc" "$mrc"; do
    ((c == 0 || c == 3 || c == 76)) || { rc=$c; return 0; }
  done
  for c in 76 3; do
    ((rc == c || mrc == c)) && { rc=$c; return 0; }
  done
  rc=0
}
