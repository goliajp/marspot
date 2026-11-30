# shellcheck shell=bash
# bin/_run-end.sh — the start and the end of a run on the runner that
# launches a Marspot.app of its own inside its hold of the gui lock
# (bin/_fresh-install-runner.sh, bin/_release-update-runner.sh).  Sourced
# with TOOLS set (where these scripts were copied) and ours defined
# (`pid command` of each process the run started, by its environment or
# path).

# run_alone PATH...: another job of ours holding the lock beside this one
# (bin/_e2e-own-jobs.py, this hold's bench-lock being the parent) stops
# the run before anything starts, exit 76, the PATHs removed.  Otherwise
# what the end check compares with is read first, in $TOOLS/before: the
# registrations (lsreg.txt) and the lock's holders (status.txt)
run_alone() {
  local out p
  RUN_T0=$(date +%s)
  if out="$(/usr/bin/python3 "$TOOLS/_e2e-own-jobs.py" --self "$PPID" 2>&1)"; then
    mkdir -p "$TOOLS/before"
    # shellcheck source=bin/_lsregister.sh
    (source "$TOOLS/_lsregister.sh" && ls_dump >"$TOOLS/before/lsreg.txt") || rm -f "${TOOLS:?}/before/lsreg.txt"
    /usr/local/bin/bench-lock status >"$TOOLS/before/status.txt" 2>/dev/null || rm -f "${TOOLS:?}/before/status.txt"
    return 0
  fi
  echo "NOT STARTED: another job of ours holds this runner's lock beside this one:"
  printf '%s\n' "$out" | sed 's/^/  /'
  for p; do rm -rf "${p:?}"; done
  exit 76
}

# identity of a process: a pid reaped since names another one by now
run_ident() { LC_ALL=C ps -o lstart=,comm= -p "$1" 2>/dev/null; }

# run_note PID NAME: PID recorded for the stop once the file name of what
# it runs is NAME (the `&` returns before the exec); one that never does
# is not recorded
run_note() {
  local i id
  for ((i = 0; i < 25; i++)); do
    id=$(run_ident "$1") || return 0
    if [[ ${id##*/} == "$2" ]]; then
      printf '%s\t%s\n' "$1" "$id" >>"$TOOLS/noted"
      return 0
    fi
    sleep 0.2
  done
}

# run_kill PID: TERM to PID while it is the process run_note recorded
run_kill() {
  local id
  id=$(run_ident "$1") || return 0
  grep -qxF "$1"$'\t'"$id" "$TOOLS/noted" 2>/dev/null && kill "$1" 2>/dev/null
  return 0
}

# run_shells PID...: the pane shells the registry names, recorded when
# each is a zsh started since the run began (an entry may outlive its
# shell, and its pid be another process's by now)
run_shells() {
  local p id t
  for p; do
    id=$(run_ident "$p") || continue
    [[ $id == *zsh ]] || continue
    t=$(LC_ALL=C date -j -f '%a %b %d %T %Y' "${id:0:24}" +%s 2>/dev/null) || continue
    ((t >= RUN_T0)) && printf '%s\t%s\n' "$p" "$id" >>"$TOOLS/noted"
  done
  return 0
}

# run_stop PANE_SHELL...: every process the run recorded (run_note, the
# pane shells, and what ours lists now) stopped, waited for, bounded;
# what still runs after that, and what carries the run's marks by then,
# in $TOOLS/alive
run_stop() {
  local p c rec=""
  run_shells "$@"
  for p in $(ours | awk '{print $1}'); do rec+=" $p"; done
  # shellcheck disable=SC2086 # pids
  { "$TOOLS/_stop-pids.sh" 20 --noted "$TOOLS/noted" $rec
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
  "$TOOLS/_run-leftovers.sh" --alive "$TOOLS/alive" --before "$TOOLS/before" --lock-pid "$PPID" "$@" >"$TOOLS/left" || lc=$?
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
