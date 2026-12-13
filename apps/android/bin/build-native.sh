#!/usr/bin/env bash
set -euo pipefail

ndk=$1
api=$2
cargo_target=$3
libraries=$4
shift 4

case "$(uname -s)" in
    Darwin) host=darwin-x86_64 ;;
    Linux) host=linux-x86_64 ;;
    *) echo "Unsupported Android NDK host" >&2; exit 1 ;;
esac
tools=$ndk/toolchains/llvm/prebuilt/$host/bin

for abi in "$@"; do
    case "$abi" in
        arm64-v8a) target=aarch64-linux-android ;;
        x86_64) target=x86_64-linux-android ;;
        *) echo "Unsupported Android ABI: $abi" >&2; exit 1 ;;
    esac
    clang=$tools/$target$api-clang
    linker=CARGO_TARGET_$(tr '[:lower:]-' '[:upper:]_' <<< "$target")_LINKER
    cc=CC_$(tr '-' '_' <<< "$target")
    ar=AR_$(tr '-' '_' <<< "$target")
    env "$linker=$clang" "$cc=$clang" "$ar=$tools/llvm-ar" \
        cargo rustc --locked --release -p marspot-remote-client --lib --features native-ffi \
        --target-dir "$cargo_target" --target "$target" --crate-type cdylib

    destination=$libraries/$abi
    mkdir -p "$destination"
    cp "$cargo_target/$target/release/libmarspot_remote_client.so" "$destination/"
    "$clang" -std=c17 -Wall -Wextra -Werror -fPIC -shared -Wl,--no-undefined \
        -Wl,-soname,libmarspot_remote_jni.so -I crates/marspot-remote-client/include \
        apps/android/app/src/main/cpp/remote_jni.c -L "$destination" -lmarspot_remote_client \
        -o "$destination/libmarspot_remote_jni.so"
done
