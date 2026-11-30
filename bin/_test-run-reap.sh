# shellcheck shell=bash
# bin/_test-run-reap.sh — what a test run started and left running is
# ended when the run ends.  Sourced by bin/test.sh.
#
# A test that nextest kills on its timeout dies by a signal and runs no
# Drop, so nothing it started is stopped by the test itself.  nextest
# then ends the test's process group, which does not reach a session
# process (it calls setsid by design) nor a daemon that forks into a
# session of its own.  Each run therefore puts a value of its own in
# the environment, TEST_RUN_MARSPOT, which every process the tests start
# inherits (not a MARSPOT_ name: a session process strips those from
# its pane's shell, and the agents a test starts in a pane are what
# outlive it most); when the run ends, the processes whose environment holds
# exactly that entry, and the processes under them, are the run's, and
# only they are ended (bin/_test-run-pids.py).  Never a command-line
# pattern: a run beside this one, the user's app and every other process
# on the machine lack the entry.
#
#   test_run_mark  : export a new id and end the run's leftovers on exit
#   test_run_reap  : end the run's processes, a pass at a time, until a
#                    pass finds none (at most TEST_RUN_REAP_PASSES, 5)

TEST_RUN_PIDS_PY="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/_test-run-pids.py"

# the start time names a process: a pid reaped since may be another one
test_run_ident() { LC_ALL=C ps -o lstart= -p "$1" 2>/dev/null; }

# one pass: HUP what the run has running now, KILL what is still the
# same process after TEST_RUN_REAP_SECS (default 5).  Sets PASS_ENDED.
test_run_pass() {
  local entry="TEST_RUN_MARSPOT=$1" secs=${TEST_RUN_REAP_SECS:-5} pids=() ids=() p i left list
  # the listing's own processes carry the entry too; they have exited
  # once the substitution returns, so only live pids are kept
  local rc=0
  list="$(python3 -I "$TEST_RUN_PIDS_PY" "$entry")" || rc=$?
  # a listing that fails part way still names what it found; one that
  # names nothing and failed is said, so it is not read as a clean run
  if ((rc)) && [[ -z $list ]]; then
    echo "test.sh: run $1: could not list the run's processes (rc=$rc)" >&2
    PASS_FAILED=1
  fi
  for p in $list; do
    [[ $p != "$$" ]] || continue
    kill -0 "$p" 2>/dev/null || continue
    pids+=("$p")
    # a process gone between the check and ps leaves an empty identity, never killed
    ids+=("$(test_run_ident "$p" || true)")
  done
  PASS_ENDED=${#pids[@]}
  ((PASS_ENDED)) || return 0
  for p in "${pids[@]}"; do
    echo "test.sh: run $1: ending $p $(ps -o command= -p "$p" 2>/dev/null | cut -c1-160)" >&2
    kill -HUP "$p" 2>/dev/null || true
  done
  for ((i = 0; i < secs * 10; i++)); do
    left=0
    for p in "${pids[@]}"; do kill -0 "$p" 2>/dev/null && left=1; done
    ((left)) || break
    sleep 0.1
  done
  for i in "${!pids[@]}"; do
    p=${pids[i]}
    [[ -n ${ids[i]} && $(test_run_ident "$p") == "${ids[i]}" ]] || continue
    echo "test.sh: run $1: $p ignored HUP; sending KILL" >&2
    kill -KILL "$p" 2>/dev/null || true
  done
}

# a process of the run may start another while a pass ends it (a codex
# stand-in starting its daemon), so passes repeat until one finds none
test_run_reap() {
  local n total=0
  PASS_FAILED=0
  for ((n = 0; n < ${TEST_RUN_REAP_PASSES:-5}; n++)); do
    test_run_pass "$1"
    ((PASS_ENDED)) || break
    total=$((total + PASS_ENDED))
  done
  if ((PASS_FAILED)); then
    echo "test.sh: run $1: ended $total process(es) before the listing failed" >&2
  elif ((total == 0)); then
    echo "test.sh: run $1: no process left" >&2
  elif ((PASS_ENDED)); then
    echo "test.sh: run $1: ended $total leftover process(es); still finding more after $n passes" >&2
  else
    echo "test.sh: run $1: ended $total leftover process(es)" >&2
  fi
}

# $1 the state dir to remove afterwards, empty for none
test_run_mark() {
  TEST_RUN_MARSPOT="$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')"
  export TEST_RUN_MARSPOT
  TEST_RUN_STATE=$1
  trap 'test_run_reap "$TEST_RUN_MARSPOT"; [[ -z $TEST_RUN_STATE ]] || rm -rf "${TEST_RUN_STATE:?}"' EXIT
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM
}
