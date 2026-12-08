# shellcheck shell=bash
# bin/_e2e-run-group.sh — a run of bin/test-e2e-remote.sh is one process
# group of its own, which a stop ends whole.  Sourced first thing.
#
# Stopping only a driver's outer bash leaves what it started running: a
# suite on the runner, the ssh that follows it, the next suite after it.
# So the run leads a group, its id written into the run's local lock
# (pgid), and whoever stops the run ends that group; the run itself, when
# stopped, ends its whole group once its own cleanup is done
# (run_group_end).  Started inside another script's group, the script
# runs itself again as the leader of a new group (run_as_group) and stays
# as a thin parent that passes a stop on to that group and, should the
# script that started it go away without stopping it, stops the run too.

# run_as_group SCRIPT ARGS...: returns at once when this process leads
# its group; otherwise runs SCRIPT ARGS... as a new group's leader and
# exits with its status
run_as_group() {
  local child rc=0 stopping=0
  [[ $(ps -o pgid= -p $$ | tr -d ' ') == "$$" ]] && return 0
  /usr/bin/perl -e 'setpgrp(0, 0); exec @ARGV or die' "$@" </dev/null &
  child=$!
  # once: the run's own stop takes a while, and a second signal would
  # start it again half way
  run_group_pass() {
    ((stopping)) && return 0
    stopping=1
    kill -TERM -- "-$child" 2>/dev/null || true
  }
  trap run_group_pass INT TERM HUP
  while kill -0 "$child" 2>/dev/null; do
    sleep 2 &
    wait $! 2>/dev/null || true
    if [[ $(ps -o ppid= -p $$ | tr -d ' ') == 1 ]] && ((!stopping)); then
      echo "==> the script that started this run went away; stopping the run" >&2
      run_group_pass
    fi
  done
  # what of the group outlived its leader, as soon as the leader is
  # gone (a group's id is not handed out again while a member is left)
  kill -TERM -- "-$child" 2>/dev/null || true
  wait "$child" || rc=$?
  exit "$rc"
}

# run_group_note DIR: the group's id, for whoever stops the run
run_group_note() {
  ps -o pgid= -p $$ | tr -d ' ' >"$1/pgid"
}

# run_group_end: every other process of this run's group told to stop,
# this one not.  The run leads its group (run_as_group), so the group's id
# is $$, read with no command substitution: it runs in a stop whose
# writes may have failed (bin/test-e2e-remote.sh's interrupted)
run_group_end() {
  trap '' INT TERM HUP
  kill -TERM -- "-$$" 2>/dev/null || true
}
