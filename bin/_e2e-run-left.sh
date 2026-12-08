#!/usr/bin/env bash
# bin/_e2e-run-left.sh DIR RUN_ID [KEPT...] — on the runner, at the end of
# a bin/test-e2e-remote.sh run: what this run itself still has in DIR,
# one `left:` line each.
#
# A suite that passed, or was not measured, has its state dir, its
# scratch and its .before / .clean / .alive files removed after its hold,
# and the run's own files go at its end; only a suite that failed keeps
# its state dir, on purpose.  Each KEPT is such a state dir: it, its
# scratch (KEPT-*) and its dot files are passed over.  Everything else
# under msp-e2e-RUN_ID- is a removal that did not happen, which
# bin/_e2e-old-runs.sh, skipping this run and anything recent, would not
# name.  Exit 0: none; 1: some listed; 2: usage.
set -euo pipefail

[[ $# -ge 2 && -d $1 && $2 =~ ^[0-9]+$ ]] || { echo "usage: _e2e-run-left.sh DIR RUN_ID [KEPT...]" >&2; exit 2; }
dir=${1%/} run=$2
shift 2

kept() {
  local k
  for k in "$@"; do
    k=${k##*/}
    case ${p##*/} in
      "$k" | "$k".before | "$k".clean | "$k".alive | "$k"-*) return 0 ;;
    esac
  done
  return 1
}

n=0
for p in "$dir"/msp-e2e-"$run"-*; do
  [[ -e $p || -L $p ]] || continue
  kept "$@" && continue
  kind="file"
  [[ -d $p ]] && kind=dir
  echo "left: this run's $kind: $p"
  n=$((n + 1))
done
((n == 0))
