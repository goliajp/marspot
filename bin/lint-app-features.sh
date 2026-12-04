#!/usr/bin/env bash
# bin/lint-app-features.sh — no app binary is built with marspot-agent's
# `sim` feature (the scheduler simulation, a development tool's code), nor
# with marspot-usage-claude's `seams` feature (stand-ins for curl and the
# keychain that tests arm), nor links grpcx-quic (the relay's WebTransport
# and QUIC, which grpcx compiles in when any package of the build asks
# for them).
#
# Cargo unifies a crate's features over every package one build selects,
# so the check reads the feature graph for each selection the app's
# release builds use: the default members (a bare `cargo build --release
# --bins` or `--bin …`, as bin/install-local.sh and CI do) and
# bin/build-dmg.sh's `--workspace` without the simulator and the relay.
# The simulator's own selection must show `sim`, a selection with dev
# edges must show `seams`, and the relay's must link grpcx-quic, or the
# probe itself is broken.

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# the features of crate $1 that one selection ($2…) turns on, one per line
features() {
  local crate="$1"; shift
  cargo tree --locked -e features,normal,build -i "$crate" --prefix none "$@" \
    | sed -n "s/^$crate feature \"\([^\"]*\)\".*/\1/p" | sort -u
}

APP_SELECTIONS=("" "--workspace --exclude marspot-sched-sim --exclude marspot-relay --exclude marspot-relay-tools" "-p marspot -p marspot-shell -p marspot-session -p marspot-peer -p marspot-remote")

fail=0
for check in "marspot-agent sim" "marspot-usage-claude seams"; do
  read -r crate feat <<<"$check"
  for sel in "${APP_SELECTIONS[@]}"; do
    # shellcheck disable=SC2086
    got="$(features "$crate" $sel)" || { echo "    ✗ cargo tree failed for $crate [${sel:-default members}]"; fail=1; continue; }
    if grep -qx "$feat" <<<"$got"; then
      echo "    ✗ [${sel:-default members}] builds $crate with feature $feat"
      fail=1
    else
      echo "    ✓ [${sel:-default members}] $crate features: $(tr '\n' ' ' <<<"$got")"
    fi
  done
done

if ! features marspot-agent -p marspot-sched-sim | grep -qx sim; then
  echo "    ✗ the probe did not see sim in marspot-sched-sim's own build"
  fail=1
fi
if ! cargo tree --locked -e features,normal,build,dev -i marspot-usage-claude --prefix none -p marspot-embed \
  | grep -q '^marspot-usage-claude feature "seams"'; then
  echo "    ✗ the probe did not see seams in marspot-embed's build with its dev edges"
  fail=1
fi

# the crates one selection ($@) links, one `name version` per line
linked() {
  cargo tree --locked -e normal,build --prefix none "$@" | sed -n 's/^\([a-z0-9_-]*\) v.*/\1/p' | sort -u
}

for sel in "${APP_SELECTIONS[@]}"; do
  # shellcheck disable=SC2086
  got="$(linked $sel)" || { echo "    ✗ cargo tree failed [${sel:-default members}]"; fail=1; continue; }
  if grep -qx grpcx-quic <<<"$got"; then
    echo "    ✗ [${sel:-default members}] links grpcx-quic"
    fail=1
  else
    echo "    ✓ [${sel:-default members}] links no grpcx-quic ($(wc -l <<<"$got" | tr -d ' ') crates)"
  fi
done
if ! linked -p marspot-relay | grep -qx grpcx-quic; then
  echo "    ✗ the probe did not see grpcx-quic in marspot-relay's build"
  fail=1
fi

exit "$fail"
