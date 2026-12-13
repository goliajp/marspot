#!/usr/bin/env bash
set -euo pipefail

ios_root="$(cd "$(dirname "$0")/.." && pwd)"
repo_root="$(cd "$ios_root/../.." && pwd)"
artifacts="$ios_root/Artifacts"
mkdir -p "$artifacts"
stage="$(mktemp -d "$artifacts/build.XXXXXX")"
trap 'rm -rf "${stage:?}"' EXIT

headers="$stage/include"
mkdir "$headers"
cp "$repo_root/crates/marspot-remote-client/include/marspot_remote_client.h" "$headers/"
cat > "$headers/module.modulemap" <<'MODULE'
module MarspotRemoteCore {
    header "marspot_remote_client.h"
    export *
}
MODULE

cd "$repo_root"
target_dir="$artifacts/rust"
# keep the C and assembly dependencies compatible with the Swift package
export IPHONEOS_DEPLOYMENT_TARGET=17.0
cargo rustc --locked --target-dir "$target_dir" --release -p marspot-remote-client \
    --lib --features native-ffi --target aarch64-apple-ios --crate-type staticlib
cargo rustc --locked --target-dir "$target_dir" --release -p marspot-remote-client \
    --lib --features native-ffi --target aarch64-apple-ios-sim --crate-type staticlib

name=MarspotRemoteCore.xcframework
xcodebuild -create-xcframework \
    -library "$target_dir/aarch64-apple-ios/release/libmarspot_remote_client.a" -headers "$headers" \
    -library "$target_dir/aarch64-apple-ios-sim/release/libmarspot_remote_client.a" -headers "$headers" \
    -output "$stage/$name"
rm -rf "${artifacts:?}/${name:?}"
mv "$stage/$name" "$artifacts/"
