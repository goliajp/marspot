#!/usr/bin/env bash
# bin/_e2e-old-runs.sh DIR RUN_ID START — on the runner, at the end of a
# bin/test-e2e-remote.sh run: the paths an earlier window run left in DIR
# (state dirs, scratch, .before / .clean snapshots), one `left:` line each.
#
# A failed or unreadable suite keeps its state dir on purpose, and a run
# stopped from outside keeps what it had; nothing removes them later, so
# every run names them until someone does.  Only our prefix counts
# (msp-e2e-<digits>), never this run's (RUN_ID), and only paths last
# changed before START (epoch seconds), so a run of ours that started
# after this one is not blamed.  Exit 0: none; 1: some listed; 2: usage.
set -euo pipefail

[[ $# -eq 3 && -d $1 && $2 =~ ^[0-9]+$ && $3 =~ ^[0-9]+$ ]] \
  || { echo "usage: _e2e-old-runs.sh DIR RUN_ID START" >&2; exit 2; }
dir=${1%/} run=$2 start=$3

n=0
for p in "$dir"/msp-e2e-[0-9]*; do
  [[ -e $p || -L $p ]] || continue
  [[ ${p##*/} == "msp-e2e-$run-"* ]] && continue
  m=$(stat -f %m "$p")
  ((m < start)) || continue
  kind="file"
  [[ -d $p ]] && kind=dir
  echo "left: earlier e2e run's $kind: $p (modified $(date -r "$m" '+%Y-%m-%d %H:%M:%S'))"
  n=$((n + 1))
done
((n == 0))
