# shellcheck shell=bash
# bin/_run-end.sh — the start and the end of a run on the runner that
# launches a Marspot.app of its own inside its hold of the gui lock
# (bin/_fresh-install-runner.sh, bin/_release-update-runner.sh).  Sourced
# with TOOLS set (where these scripts were copied) and ours defined
# (`pid command` of each process the run started, by its environment or
# path).

# run_alone PATH...: another job of ours holding the lock beside this one
# (bin/_e2e-own-jobs.py, this hold's bench-lock being the parent) stops
# the run before anything starts, exit 76, the PATHs removed
run_alone() {
  local out p
  out="$(/usr/bin/python3 "$TOOLS/_e2e-own-jobs.py" --self "$PPID" 2>&1)" && return 0
  echo "NOT STARTED: another job of ours holds this runner's lock beside this one:"
  printf '%s\n' "$out" | sed 's/^/  /'
  for p; do rm -rf "${p:?}"; done
  exit 76
}

# run_stop PID...: every process the run recorded (the PIDs, and what ours
# lists now) stopped, waited for, bounded; what still runs after that, and
# what carries the run's marks by then, in $TOOLS/alive
run_stop() {
  local p c rec="$*"
  for p in $(ours | awk '{print $1}'); do rec+=" $p"; done
  # shellcheck disable=SC2086 # pids
  { "$TOOLS/_stop-pids.sh" 20 $rec
    for p in $(ours | awk '{print $1}'); do
      # gone since it was listed: nothing to say
      c=$(ps -o comm= -p "$p") && echo "$p $c"
    done; } | sort -u >"$TOOLS/alive"
}

# run_verdict RC PREFIX...: after the run's directories were unregistered
# and deleted, what of it stays (bin/_run-leftovers.sh), said; exits with
# RC, or 1 for something left, 3 for a passing run whose leftovers could
# not be read
run_verdict() {
  local rc=$1 lc=0
  shift
  echo "==> what the run left on the runner"
  "$TOOLS/_run-leftovers.sh" --alive "$TOOLS/alive" "$@" >"$TOOLS/left" || lc=$?
  sed 's/^/  /' "$TOOLS/left"
  if ((lc == 1)); then
    echo "  FAIL  nothing of the run stays on the runner"
    ((rc == 0 || rc == 3)) && rc=1
  elif ((lc != 0)); then
    echo "  NOT MEASURED  nothing of the run stays on the runner (a source could not be read)"
    ((rc == 0)) && rc=3
  else
    echo "  ok    nothing of the run stays on the runner"
  fi
  exit "$rc"
}
