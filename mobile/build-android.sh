#!/usr/bin/env bash
set -euo pipefail

# Build a debug-signed ARM64 APK with optimized Rust 1.98 (aarch64-linux-android),
# an Android NDK (r28+), Android SDK 36, and Gradle 8.13+ on JDK 17+.
# Set ANDROID_NDK_HOME and, if Gradle is outside PATH, GRADLE.
mobile_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_dir=$(dirname -- "$mobile_dir")
cd "$repo_dir"

: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to the Android NDK directory}"
gradle=${GRADLE:-gradle}
command -v "$gradle" >/dev/null

case "$(uname -s)-$(uname -m)" in
    Darwin-*) ndk_host=darwin-x86_64 ;;
    Linux-x86_64) ndk_host=linux-x86_64 ;;
    *) echo 'The Android build script supports macOS and x86_64 Linux.' >&2; exit 1 ;;
esac

toolchain="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$ndk_host/bin"
compiler="$toolchain/aarch64-linux-android26-clang"
if [[ ! -x "$compiler" ]]; then
    echo "Android compiler missing at $compiler" >&2
    exit 1
fi

target_dir="${CARGO_TARGET_DIR:-$repo_dir/target}"
mkdir -p "$target_dir"
export CARGO_TARGET_DIR
CARGO_TARGET_DIR=$(cd "$target_dir" && pwd)
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$compiler"
export CC_aarch64_linux_android="$compiler"
export CXX_aarch64_linux_android="$toolchain/aarch64-linux-android26-clang++"
export AR_aarch64_linux_android="$toolchain/llvm-ar"

target=aarch64-linux-android
manifest="$mobile_dir/Cargo.toml"
gpui_java=$(cargo metadata --locked --format-version 1 --manifest-path "$manifest" --filter-platform "$target" | python3 -c '
import json, pathlib, sys
packages = json.load(sys.stdin)["packages"]
package = next(package for package in packages if package["name"] == "gpui-pre-mobile")
print(pathlib.Path(package["manifest_path"]).parent / "example/android/gradle/app/src/main/java")
')

cargo build --release --locked --manifest-path "$manifest" --target "$target"
native_libs="$CARGO_TARGET_DIR/farcaster-mobile/jniLibs"
mkdir -p "$native_libs/arm64-v8a"
"$toolchain/llvm-strip" --strip-unneeded \
    -o "$native_libs/arm64-v8a/libfarcaster_mobile.so" \
    "$CARGO_TARGET_DIR/$target/release/libfarcaster_mobile.so"

"$gradle" --project-dir "$mobile_dir/android" \
    "-PgpuiJava=$gpui_java" "-PnativeLibs=$native_libs" assembleDebug "$@"
