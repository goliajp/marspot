#!/usr/bin/env bash
#
# Builds the web client into apps/web/dist: the page, its scripts, its
# stylesheet and the wasm core, then checks their sizes against the
# budget (gzip: scripts 100 KiB, wasm 150 KiB).
#
# Needs bun, cargo with the wasm32-unknown-unknown target, and a clang
# that can build for wasm32 (on macOS, Homebrew's llvm).
#
# The one dependency in package.json is TypeScript, as a devDependency:
# self-building is unreasonable because it is a whole type checker and
# compiler.  None of it reaches the page, which loads only tsc's output
# and the wasm core.
set -euo pipefail

WEB="$(cd "$(dirname "$0")/.." && pwd)"
ROOT="$(cd "$WEB/../.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
DIST="$WEB/dist"

# Apple's clang has no wasm32 backend; ring's C parts need one
if [[ -z "${CC_wasm32_unknown_unknown:-}" && -x /opt/homebrew/opt/llvm/bin/clang ]]; then
  export CC_wasm32_unknown_unknown=/opt/homebrew/opt/llvm/bin/clang
  export AR_wasm32_unknown_unknown=/opt/homebrew/opt/llvm/bin/llvm-ar
fi
if [[ -z "${AR_wasm32_unknown_unknown:-}" ]]; then
  for ar in llvm-ar llvm-ar-19 llvm-ar-18; do
    if command -v "$ar" >/dev/null; then export AR_wasm32_unknown_unknown="$ar"; break; fi
  done
fi

cd "$WEB"
[[ -d node_modules/typescript ]] || bun install --frozen-lockfile
rm -rf "$DIST"
bunx tsc -p tsconfig.json
cargo rustc --manifest-path "$ROOT/Cargo.toml" -p marspot-remote-client --lib --crate-type cdylib --profile wasm --target wasm32-unknown-unknown
cp "$TARGET/wasm32-unknown-unknown/wasm/marspot_remote_client.wasm" "$DIST/core.wasm"
cp index.html app.css "$DIST/"

gz() { gzip -9c "$@" | wc -c | tr -d ' '; }
js=$(cat "$DIST"/js/*.js | gz)
wasm=$(gz "$DIST/core.wasm")
echo "web: scripts $(cat "$DIST"/js/*.js | wc -c | tr -d ' ') bytes ($js gzip), wasm $(wc -c < "$DIST/core.wasm" | tr -d ' ') bytes ($wasm gzip)"
(( js <= 100 * 1024 )) || { echo "web: scripts over the 100 KiB gzip budget" >&2; exit 1; }
(( wasm <= 150 * 1024 )) || { echo "web: wasm over the 150 KiB gzip budget" >&2; exit 1; }
