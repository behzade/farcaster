#!/usr/bin/env bash
set -euo pipefail

# Build the arm64 Farcaster APK with Rust 1.98, Android SDK 36, NDK r28+,
# and Gradle 8.13+ on JDK 17+. Release builds are unsigned.
repo_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_dir"

: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to the Android NDK directory}"
case "${APK_BUILD_TYPE:-debug}" in
    debug) assemble=assembleDebug ;;
    dev) assemble=assembleDev ;;
    release) assemble=assembleRelease ;;
    *) echo 'APK_BUILD_TYPE must be debug, dev or release.' >&2; exit 1 ;;
esac

case "$(uname -s)-$(uname -m)" in
    Darwin-*) ndk_host=darwin-x86_64 ;;
    Linux-x86_64) ndk_host=linux-x86_64 ;;
    *) echo 'The Android build script supports macOS and x86_64 Linux.' >&2; exit 1 ;;
esac
toolchain="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$ndk_host/bin"
compiler="$toolchain/aarch64-linux-android26-clang"
test -x "$compiler" || { echo "Android compiler missing at $compiler" >&2; exit 1; }

target_dir="${CARGO_TARGET_DIR:-$repo_dir/target}"
mkdir -p "$target_dir"
export CARGO_TARGET_DIR
CARGO_TARGET_DIR=$(cd "$target_dir" && pwd)
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$compiler"
export CC_aarch64_linux_android="$compiler"
export CXX_aarch64_linux_android="$toolchain/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="$toolchain/llvm-ar"

target=aarch64-linux-android
project="$repo_dir/mobile/compose-android"
output="$project/build/generated/farcaster"
library=libfarcaster_mobile_core.so
# Legacy Android links this crate as an rlib. Only this build emits the shared library.
cargo rustc --locked --release --target "$target" -p farcaster-mobile-core \
    --lib --crate-type cdylib --features bindings
mkdir -p "$output/jniLibs/arm64-v8a" "$output/kotlin"
bindings=$(mktemp -d "$output/.kotlin.XXXXXX")
trap 'rm -rf -- "$bindings"' EXIT
cargo run --locked -p farcaster-mobile-core --bin farcaster-mobile-bindgen --features bindgen -- \
    generate --crate farcaster_mobile_core --language kotlin --no-format --out-dir "$bindings" \
    "$CARGO_TARGET_DIR/$target/release/$library"
binding=io/github/behzade/farcaster/mobile/core/farcaster_mobile_core.kt
test -s "$bindings/$binding" || { echo "UniFFI did not generate $binding" >&2; exit 1; }
mkdir -p "$output/kotlin/$(dirname "$binding")"
cp "$bindings/$binding" "$output/kotlin/$binding"
"$toolchain/llvm-strip" --strip-unneeded -o "$output/jniLibs/arm64-v8a/$library" \
    "$CARGO_TARGET_DIR/$target/release/$library"

"${GRADLE:-gradle}" --project-dir "$project" "$assemble" "$@"
