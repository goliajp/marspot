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
#     bench-marspot) and its local lock, so the two never sync over each
#     other; a run that finds the other one going waits for it
#   - builds inside each suite's bench hold (E2E_LOCK=bench), never heavy
#   - launches copies of the binaries under run/<run-id>/ in that copy,
#     made inside the hold and deleted before it is let go
#     (bin/_build_then.sh, bench_run_begin in bin/_lib.sh)
# A run given HOST does none of this: everything goes to that host.

# measure_split: with no HOST given, takes the measuring suites out of
# SUITES into MEASURE_SUITES.  When only measuring suites were asked for,
# this run becomes the measuring run itself (measure_run=1) instead.
measure_split() {
  local s rest=()
  MEASURE_SUITES=()
  measure_run=0
  [[ -z ${HOST:-} ]] || return 0
  for s in "${SUITES[@]}"; do
    if is_measurement "$s"; then MEASURE_SUITES+=("$s"); else rest+=("$s"); fi
  done
  ((${#MEASURE_SUITES[@]})) || return 0
  if ((${#rest[@]})); then
    SUITES=("${rest[@]}")
    return 0
  fi
  measure_run=1
  MEASURE_SUITES=()
  REMOTE_NAME="${E2E_BENCH_COPY:-bench-marspot}"
  E2E_LOCK=bench
  # shellcheck source=bin/_lib.sh
  HOST="$(source "$ROOT/bin/_lib.sh" && marspot_host bench "$REMOTE_NAME")"
}

# measure_lock_wait LOCK_DIR: in the measuring run, waits up to MAX_WAIT
# while the bench copy's local lock is held by a live process
measure_lock_wait() {
  local waited=0 pid
  ((measure_run)) || return 0
  while [[ -d $1 ]]; do
    pid="$(cat "$1/pid" 2>/dev/null || true)"
    [[ -n $pid ]] && kill -0 "$pid" 2>/dev/null || return 0
    ((waited < MAX_WAIT)) || return 0
    ((waited % 300)) || echo "==> the bench copy $REMOTE_NAME is in use here (pid $pid); waiting" >&2
    sleep 30
    waited=$((waited + 30))
  done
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
  "$ROOT/bin/test-e2e-remote.sh" "${MEASURE_SUITES[@]}" || mrc=$?
  for c in "$rc" "$mrc"; do
    ((c == 0 || c == 3 || c == 76)) || { rc=$c; return 0; }
  done
  for c in 76 3; do
    ((rc == c || mrc == c)) && { rc=$c; return 0; }
  done
  rc=0
}
