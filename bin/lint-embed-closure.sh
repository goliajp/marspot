#!/usr/bin/env bash
# bin/lint-embed-closure.sh — marspot-embed's link closure holds no
# third-party crate.
#
# marspot-embed is linked into other processes, some of which refuse
# third-party code, so everything it pulls in (normal and build edges,
# resolved for marspot-embed alone, which is what a host gets) must be
# a crate of this workspace.  A crate from a registry or git prints
# without a local path in `cargo tree`, and that is what this looks
# for.
#
# Two probes guard the measurement itself: the closure must contain
# marspot-sys (an empty or failed tree would otherwise pass), and the
# same filter run over marspot-sys with its dev edges must find libc
# (the layout tests' reference), or the filter cannot see a
# third-party crate at all.

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# one "name version (path)" or "name version" per package
packages() {
  cargo tree --locked --prefix none --format '{p}' "$@" | sed 's/ (\*)$//' | sort -u
}

# the packages without a path inside this workspace
foreign() {
  grep -v " (${ROOT}/" <<<"$1" | sed '/^$/d'
}

fail=0
closure="$(packages -p marspot-embed -e normal,build)" || { echo "    ✗ cargo tree failed for marspot-embed"; exit 1; }

if ! grep -q '^marspot-sys ' <<<"$closure"; then
  echo "    ✗ the probe did not see marspot-sys in marspot-embed's closure"
  fail=1
fi

probe="$(packages -p marspot-sys -e normal,build,dev)" || { echo "    ✗ cargo tree failed for marspot-sys"; exit 1; }
if ! foreign "$probe" | grep -q '^libc '; then
  echo "    ✗ the probe did not see libc among marspot-sys's dev dependencies"
  fail=1
fi

bad="$(foreign "$closure")"
n=$(grep -c . <<<"$closure")
if [[ -n "$bad" ]]; then
  echo "    ✗ marspot-embed's closure ($n crates) holds third-party crates:"
  sed 's/^/        /' <<<"$bad"
  fail=1
else
  echo "    ✓ marspot-embed closure: $n crates, all in-tree: $(cut -d' ' -f1 <<<"$closure" | tr '\n' ' ')"
fi

exit "$fail"
