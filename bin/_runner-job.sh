# shellcheck shell=bash
# bin/_runner-job.sh — one job on a runner that does not hang on this
# machine's ssh, for bin/test-fresh-install.sh and
# bin/test-release-update.sh.  Sourced after HOST is set.
#
# The job runs on the runner by bin/_runner-job-run.sh, in a process group
# of its own with its output in a file there, so neither a dropped
# connection nor this script going away leaves it writing into a closed
# pipe half way through its cleanup.  This side prints the output as it
# grows and returns the job's exit status.  Stopped (INT, TERM, HUP), it
# signals the job's whole group on the runner, prints what the job's own
# cleanup said, and exits 130.
#
#   rj_begin DIR [PATH...]   DIR on the runner holds the job's scripts
#                            (RJ_TOOLS, copied there by the caller); the
#                            PATHs are the job's to delete, and deleted
#                            here when it never starts
#   rj_wait_own SECS         until no other job of ours holds the lock
#   runner_job SECS CMD...   the job, followed for up to SECS
#   rj_drop                  DIR and the PATHs gone, when no job started

# shellcheck disable=SC2034 # copied by the scripts that source this
RJ_TOOLS=(_runner-job-run.sh _run-end.sh _stop-pids.sh _lsregister.sh _run-leftovers.sh _run-leftovers.py
  _ls-leftovers.sh _e2e_lsreg.py _e2e_tiles.py _e2e-own-jobs.py)
RJ_SSH=(-o ConnectTimeout=10 -o ServerAliveInterval=5 -o ServerAliveCountMax=3)
RJ_DIR=""
RJ_ALSO=()
RJ_STARTED=0
RJ_OFF=0
RJ_SLEEP=""
RJ_ENDED=0

# rj_ssh CMD: CMD on the runner, bounded; the runner's login shell is zsh
rj_ssh() { ssh -n "${RJ_SSH[@]}" "$HOST" "$1"; }

# a pause a signal cuts short
rj_sleep() {
  sleep "$1" &
  RJ_SLEEP=$!
  wait "$RJ_SLEEP"
  RJ_SLEEP=""
}

rj_begin() {
  RJ_DIR=$1
  shift
  RJ_ALSO=("$@")
  RJ_STARTED=0
  trap rj_stop INT TERM HUP
}

# rj_rm PATH: PATH on the runner removed
rj_rm() { rj_ssh "p=$1; rm -rf \"\${p:?}\"" || true; }

rj_drop() {
  local p
  for p in "$RJ_DIR" ${RJ_ALSO[@]+"${RJ_ALSO[@]}"}; do rj_rm "$p"; done
  RJ_DIR=""
  trap - INT TERM HUP
}

rj_wait_own() {
  local end=$((SECONDS + $1)) out said="" left
  while :; do
    out="$(rj_ssh "/usr/bin/python3 $RJ_DIR/_e2e-own-jobs.py" 2>&1)" && return 0
    if [[ $out != "$said" ]]; then
      echo "==> waiting (up to $1 s) for a job of ours on $HOST's lock:"
      printf '%s\n' "$out" | sed 's/^/    /'
      said=$out
    fi
    left=$((end - SECONDS))
    ((left > 0)) || return 1
    rj_sleep $((left < 30 ? left : 30))
  done
}

# rj_follow SECS: the job's output from where it was last read, every five
# seconds, until it ends (its status, RJ_ENDED=1) or SECS pass (124,
# RJ_ENDED=0)
rj_follow() {
  local end=$((SECONDS + $1)) out rc
  out="$(mktemp)"
  RJ_ENDED=0
  while :; do
    # the status first: when it is there, the log after it is whole
    if rj_ssh "printf '%s\n' \"\$(cat $RJ_DIR/job.rc 2>/dev/null)\"; tail -c +$((RJ_OFF + 1)) $RJ_DIR/job.log 2>/dev/null" \
      >"$out" 2>/dev/null; then
      rc="$(head -1 "$out")"
      tail -n +2 "$out" >"$out.log"
      cat "$out.log"
      RJ_OFF=$((RJ_OFF + $(wc -c <"$out.log")))
      if [[ $rc =~ ^[0-9]+$ ]]; then
        rm -f "${out:?}" "${out:?}.log"
        RJ_ENDED=1
        return "$rc"
      fi
    fi
    if ((SECONDS >= end)); then
      rm -f "${out:?}" "${out:?}.log"
      echo "==> the job on $HOST did not end within $1 s ($RJ_DIR/job.log there)"
      return 124
    fi
    rj_sleep 5
  done
}

# the job's group told to stop, while the job has not ended and its group
# still has its leader (a group gone may be another one's id by now);
# then its cleanup's output for up to 120 s.  DIR and the PATHs go once
# the job is seen to have ended: its cleanup runs the scripts in DIR, and
# the runner's side never started when the lock was not had in time.
# Otherwise both stay, said
rj_end_job() {
  rj_ssh "test ! -e $RJ_DIR/job.rc && pg=\$(cat $RJ_DIR/job.pgid 2>/dev/null) \
    && [ \"\$(ps -o pgid= -p \$pg | tr -d ' ')\" = \"\$pg\" ] && kill -TERM -- -\$pg" >/dev/null 2>&1 || true
  rj_follow 120 || true
  if ((RJ_ENDED)); then
    rj_drop
  else
    echo "==> the job on $HOST did not end within 120 s of being told to; $RJ_DIR left there"
    RJ_DIR=""
    trap - INT TERM HUP
  fi
}

rj_stop() {
  trap '' INT TERM HUP
  [[ -z $RJ_SLEEP ]] || kill "$RJ_SLEEP" 2>/dev/null
  if [[ -n $RJ_DIR ]] && ((RJ_STARTED)); then
    echo "==> stopped; ending the job's process group on $HOST"
    rj_end_job
  elif [[ -n $RJ_DIR ]]; then
    echo "==> stopped before the job started"
    rj_drop
  fi
  exit 130
}

# CMD: words for the runner's shell, quoted as they are to be read there.
# Its exit status, or 124 when it did not end in time (then stopped as a
# stop would, rj_end_job)
runner_job() {
  local secs=$1 rc=0
  shift
  RJ_OFF=0
  RJ_STARTED=1
  rj_ssh "/bin/bash $RJ_DIR/_runner-job-run.sh start $*" || {
    echo "==> could not start the job on $HOST" >&2
    RJ_STARTED=0
    rj_drop
    return 1
  }
  rj_follow "$secs" || rc=$?
  if ((RJ_ENDED)); then
    rj_drop
  else
    trap '' INT TERM HUP
    echo "==> ending the job's process group on $HOST"
    rj_end_job
  fi
  return "$rc"
}
