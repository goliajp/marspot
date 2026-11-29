#!/usr/bin/env bash
# bin/_e2e-old-runs.sh DIR RUN_ID AGE — on the runner, at the end of a
# bin/test-e2e-remote.sh run: the paths an earlier window run left in DIR
# (state dirs, scratch, .before / .clean snapshots), one `left:` line each.
#
# A failed or unreadable suite keeps its state dir on purpose, and a run
# stopped from outside keeps what it had; nothing removes them later, so
# every run names them until someone does.  Only our prefix counts
# (msp-e2e-<digits>), never this run's (RUN_ID).  Another run of ours
# may still be going: a directory's mtime moves only when entries come
# or go, so age alone cannot tell.  A run whose process group, written
# to DIR/marspot-e2e-<id>.pgid while it has a command on the runner,
# still exists is skipped; otherwise only paths last changed more than
# AGE seconds ago count.  AGE is a duration so the cutoff is taken on
# this machine's clock, the one the mtimes are on.  A path removed while
# this looks is passed over.  Exit 0: none; 1: some listed; 2: usage.
set -euo pipefail

[[ $# -eq 3 && -d $1 && $2 =~ ^[0-9]+$ && $3 =~ ^[0-9]+$ ]] \
  || { echo "usage: _e2e-old-runs.sh DIR RUN_ID AGE" >&2; exit 2; }
dir=${1%/} run=$2
cutoff=$(($(date +%s) - $3))

alive() {
  local pg
  pg=$(cat "$dir/marspot-e2e-$1.pgid" 2>/dev/null) || return 1
  [[ $pg =~ ^[0-9]+$ ]] && kill -0 -- "-$pg" 2>/dev/null
}

n=0
for p in "$dir"/msp-e2e-[0-9]*; do
  [[ -e $p || -L $p ]] || continue
  id=${p##*/msp-e2e-}
  id=${id%%[!0-9]*}
  [[ $id == "$run" ]] && continue
  alive "$id" && continue
  m=$(stat -f %m "$p" 2>/dev/null) || continue
  ((m < cutoff)) || continue
  kind="file"
  [[ -d $p ]] && kind=dir
  echo "left: earlier e2e run's $kind: $p (modified $(date -r "$m" '+%Y-%m-%d %H:%M:%S'))"
  n=$((n + 1))
done
((n == 0))
