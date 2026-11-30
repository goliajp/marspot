#!/bin/bash
# bin/_runner-job-run.sh — the runner's side of bin/_runner-job.sh, copied
# into the job's directory there.
#
#   _runner-job-run.sh start CMD...   returns at once; CMD runs on,
#                                     detached from the ssh that started
#                                     it, in a process group of its own
#
# The job's files, next to this script: job.pgid (the group, written
# first), job.log (everything CMD prints) and job.rc (its exit status,
# written last).  A local stop signals the group; CMD's own traps clean up.
set -uo pipefail
dir="$(cd "$(dirname "$0")" && pwd)"
# only a run's own directory is ever removed, whatever the marker says
ours() {
  case $1 in */..*) ;; /tmp/marspot-?* | /private/tmp/marspot-?*) return 0 ;; esac
  echo "warn: not removing $1: outside /tmp/marspot-" >&2
  return 1
}
case ${1:-} in
  start)
    shift
    # not nohup: the app and its sessions would inherit an ignored SIGHUP,
    # which closes a session; with no terminal none is sent.  bash's &
    # does not lower the job's priority, the runner's login zsh's would
    /usr/bin/perl -e 'setpgrp(0, 0); exec @ARGV or die' /bin/bash "$dir/${0##*/}" run "$@" \
      </dev/null >"$dir/job.log" 2>&1 &
    exit 0 ;;
  run)
    shift
    echo $$ >"$dir/job.pgid"
    # a stop signals the whole group: this one lives on to write CMD's
    # status (a trap, not an ignore, which CMD would inherit)
    trap ':' TERM INT HUP
    "$@"
    echo $? >"$dir/job.rc.tmp" && mv "$dir/job.rc.tmp" "$dir/job.rc"
    # left by the side that started it, which gave up waiting: nobody
    # else removes what it lists (this directory first among them)
    if [[ -f $dir/abandoned ]]; then
      while IFS= read -r p; do ours "$p" && rm -rf "${p:?}"; done <"$dir/abandoned"
      ours "$dir" && rm -rf "${dir:?}"
    fi ;;
  *) echo "usage: $0 start CMD..." >&2; exit 2 ;;
esac
