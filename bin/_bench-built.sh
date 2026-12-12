#!/usr/bin/env bash
# bin/_bench-built.sh <binary>... — exits 1, before anything is measured,
# when one of the binaries was built from another commit than the tree
# under test.
#
# Every marspot binary carries `MARSPOT_FP=<sha>|<ts>|END` (build.rs); one
# that links both the root crate and marspot-term carries two, and every
# marker must name the tree's commit.  The tree's commit is `git rev-parse
# HEAD`, or, in a runner's copy that is not a repository, MARSPOT_GIT_SHA
# as bin/bench-remote.sh passes it: the value build.rs embeds there.
#
# A dirty tree: only the commit is compared, not the `-dirty` mark.
# build.rs reruns when git's HEAD, refs or index or MARSPOT_GIT_SHA
# change, not on an unstaged edit, so the mark can lag the tree either
# way; the edits reach the binary through the cargo build before the
# measurement, and the run records itself as dirty (MARSPOT_BENCH_DIRTY).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

if head="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null)"; then
  from="git rev-parse HEAD"
elif [[ -n ${MARSPOT_GIT_SHA:-} ]]; then
  head=${MARSPOT_GIT_SHA%-dirty}
  from="MARSPOT_GIT_SHA"
else
  echo "bin/bench.sh: $ROOT is not a repository and MARSPOT_GIT_SHA is unset, so no commit to check the binaries against" >&2
  exit 1
fi
# The marker holds `rev-parse --short=8`, which is longer than 8 when 8
# characters are ambiguous: a marker names the tree's commit when it has
# at least 8 characters and the commit starts with it.
names_head() { (( ${#1} >= 8 )) && [[ $head == "$1"* ]]; }

bad=0
for bin in "$@"; do
  if [[ ! -f $bin ]]; then
    echo "bin/bench.sh: $bin is not built" >&2
    bad=1
    continue
  fi
  shas="$(LC_ALL=C grep -aoE 'MARSPOT_FP=[0-9a-z-]{1,48}\|[0-9A-Za-z:-]{1,40}\|END' "$bin" \
    | sed -E 's/^MARSPOT_FP=//;s/\|.*//;s/-dirty$//' | sort -u)" || shas=""
  if [[ -z $shas ]]; then
    echo "bin/bench.sh: $bin carries no MARSPOT_FP marker" >&2
    bad=1
  else
    for s in $shas; do
      if ! names_head "$s"; then
        echo "bin/bench.sh: $bin was built from $(echo "$shas" | paste -sd, -), the tree is at $head ($from); rebuild before measuring" >&2
        bad=1
        break
      fi
    done
  fi
done
(( ! bad )) || exit 1
echo "==> $# binaries built from $head"
