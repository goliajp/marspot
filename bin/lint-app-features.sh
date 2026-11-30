#!/usr/bin/env bash
# bin/lint-app-features.sh — no app binary is built with marspot-agent's
# `sim` feature (the scheduler simulation, a development tool's code).
#
# Cargo unifies a crate's features over every package one build selects,
# so the check reads the feature graph for each selection the app's
# release builds use: the default members (a bare `cargo build --release
# --bins` or `--bin …`, as bin/install-local.sh and CI do) and
# bin/build-dmg.sh's `--workspace --exclude marspot-sched-sim`.  The
# simulator's own selection must show the feature, or the probe itself
# is broken.

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# the marspot-agent features one selection turns on, one per line
features() {
  cargo tree --locked -e features,normal,build -i marspot-agent --prefix none "$@" \
    | sed -n 's/^marspot-agent feature "\([^"]*\)".*/\1/p' | sort -u
}

fail=0
for sel in "" "--workspace --exclude marspot-sched-sim" "-p marspot -p marspot-session -p marspot-peer"; do
  # shellcheck disable=SC2086
  got="$(features $sel)" || { echo "    ✗ cargo tree failed for [${sel:-default members}]"; fail=1; continue; }
  if grep -qx sim <<<"$got"; then
    echo "    ✗ [${sel:-default members}] builds marspot-agent with feature sim"
    fail=1
  else
    echo "    ✓ [${sel:-default members}] marspot-agent features: $(tr '\n' ' ' <<<"$got")"
  fi
done

if ! features -p marspot-sched-sim | grep -qx sim; then
  echo "    ✗ the probe did not see sim in marspot-sched-sim's own build"
  fail=1
fi

exit "$fail"
