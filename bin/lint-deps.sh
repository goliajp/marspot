#!/usr/bin/env bash
# bin/lint-deps.sh — dependency hygiene gate.
#
# Six independent checks, sequenced:
#   1. cargo audit       — RustSec advisories on Cargo.lock
#   2. cargo deny check  — licenses + bans + sources (advisories
#                          intentionally skipped, audit covers them)
#   3. cargo machete     — unused dependencies declared in Cargo.toml
#   4. app features      — no app binary's build turns on
#                          marspot-agent's `sim` (bin/lint-app-features.sh)
#   5. embed closure     — marspot-embed links no third-party crate
#                          (bin/lint-embed-closure.sh)
#   6. sys on aarch64    — marspot-sys's layout tests compile for
#                          aarch64 Linux (compile-only: every comparison
#                          is decided at compile time, and no other
#                          check builds that target)
#
# Each tool prints its own diagnostics. The gate fails if any of the
# six exits non-zero. Intended to run pre-push alongside bin/bench.sh.

set -uo pipefail   # not -e: we want to keep going past individual failures

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

fail=0
run() {
  local label=$1; shift
  echo "==> $label"
  if "$@"; then
    echo "    ✓ $label"
  else
    echo "    ✗ $label FAILED"
    fail=1
  fi
}

run "cargo audit"       cargo audit --quiet
run "cargo deny check"  cargo deny --log-level warn check licenses bans sources
run "cargo machete"     cargo machete
run "app features"      "$ROOT/bin/lint-app-features.sh"
run "embed closure"     "$ROOT/bin/lint-embed-closure.sh"
run "sys on aarch64"    cargo check --locked --quiet -p marspot-sys --tests --target aarch64-unknown-linux-gnu

echo
if (( fail )); then
  echo "GATE FAILED"
  exit 1
fi
echo "GATE PASSED"
