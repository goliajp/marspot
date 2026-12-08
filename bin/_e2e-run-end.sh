# shellcheck shell=bash
# shellcheck disable=SC2034,SC2154 # its globals are bin/test-e2e-remote.sh's
# bin/_e2e-run-end.sh — what bin/test-e2e-remote.sh says about the
# runner's /tmp once its last suite is done and drop_run_files ran.
# Sourced after bin/_e2e-remote-lib.sh.

# What this run still has on the runner beyond the state dirs it kept
# (bin/_e2e-run-left.sh), each a left: line.  A passing run leaves
# nothing, so any fails the run; so does a listing that cannot be read,
# as nothing then shows the removals happened.  A copy that is not there
# is such a listing, not a left path: exit 3, not 1.
note_own_left() {
  local out lrc=0
  out="$(ssh "${SSH_CLEANUP[@]}" "$HOST" \
    "cd ~/$REMOTE_DIR || exit 3; bin/_bounded.sh 20 bin/_e2e-run-left.sh /tmp/ $RUN_ID${kept_sds[*]:+ ${kept_sds[*]}}" </dev/null 2>&1)" || lrc=$?
  ((lrc != 0)) || return 0
  if ((lrc == 1)); then
    echo "FAIL: this run left paths of its own on $HOST beyond the state dirs it kept:" >&2
    results+=("LEFT  this run's own paths on $HOST, beyond the state dirs it kept")
  else
    echo "FAIL: what this run left on $HOST could not be listed (exit $lrc):" >&2
    results+=("UNREAD  whether this run left paths of its own on $HOST (exit $lrc)")
  fi
  printf '%s\n' "$out" | sed 's/^/    /' >&2
  rc=1
}

# What earlier runs of ours left in the runner's /tmp
# (bin/_e2e-old-runs.sh), said as left: lines.  A kept state dir is kept
# for someone to read, so it does not fail this run.  A path counts only
# if untouched since before this run started, less the longest a suite of
# a run beside it may wait and run; that is sent as an age, as the
# runner's clock need not agree with this one.
note_old_runs() {
  local out age=$(($(date +%s) - RUN_START + MAX_WAIT + SUITE_TIMEOUT))
  out="$(ssh "${SSH_CLEANUP[@]}" "$HOST" \
    "cd ~/$REMOTE_DIR && bin/_bounded.sh 20 bin/_e2e-old-runs.sh /tmp/ $RUN_ID $age" </dev/null 2>&1)" && return 0
  echo "==> $HOST still has what earlier window runs of ours left; delete it once read:"
  printf '%s\n' "$out" | sed 's/^/    /'
}
