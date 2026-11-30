#!/usr/bin/env bash
set -euo pipefail

# Build a debug-signed ARM64 APK with optimized Rust 1.98 (aarch64-linux-android),
# an Android NDK (r28+), Android SDK 36, and Gradle 8.13+ on JDK 17+.
# Set ANDROID_NDK_HOME and, if Gradle is outside PATH, GRADLE.
# Set APK_BUILD_TYPE=release to build the unsigned release APK.
mobile_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_dir=$(dirname -- "$mobile_dir")
cd "$repo_dir"

: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to the Android NDK directory}"
gradle=${GRADLE:-gradle}
command -v "$gradle" >/dev/null
case "${APK_BUILD_TYPE:-debug}" in
    debug) assemble=assembleDebug ;;
    release) assemble=assembleRelease ;;
    *) echo 'APK_BUILD_TYPE must be debug or release.' >&2; exit 1 ;;
esac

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
gpui_sources=$(cargo metadata --locked --format-version 1 --manifest-path "$manifest" --filter-platform "$target" | python3 -c '
import json, pathlib, sys
packages = {package["name"]: package for package in json.load(sys.stdin)["packages"]}
for name in ("gpui-pre-mobile", "gpui-base", "gpui-pre-wgpu"):
    print(pathlib.Path(packages[name]["manifest_path"]).parent)
')
{
    IFS= read -r gpui_source
    IFS= read -r base_source
    IFS= read -r wgpu_source
} <<< "$gpui_sources"

# Patch build-local copies of the pinned packages. Cargo keeps the locked graph.
patched_package() (
    source=$1
    overlay=$2
    shift 2
    out="$CARGO_TARGET_DIR/farcaster-mobile/$(basename "$source")-$(git hash-object "$overlay")"
    if [[ ! -d "$out" ]]; then
        mkdir -p "$(dirname "$out")"
        staging=$(mktemp -d "$out.XXXXXX")
        trap 'rm -rf -- "$staging"' EXIT
        for path in "$@"; do
            mkdir -p "$staging/$(dirname "$path")"
            cp -R "$source/$path" "$staging/$path"
        done
        patch --batch --forward -p1 -d "$staging" < "$overlay" >&2
        python3 - "$staging" "$out" <<'PYTHON'
import os, sys
try:
    os.rename(sys.argv[1], sys.argv[2])
except OSError:
    if not os.path.isdir(sys.argv[2]):
        raise
PYTHON
    fi
    printf '%s\n' "$out"
)

gpui_java_dir=example/android/gradle/app/src/main/java
patched_gpui=$(patched_package "$gpui_source" "$mobile_dir/gpui-mobile-android.patch" Cargo.toml src "$gpui_java_dir")
gpui_java="$patched_gpui/$gpui_java_dir"
patched_base=$(patched_package "$base_source" "$mobile_dir/gpui-base-android.patch" .)
patched_wgpu=$(patched_package "$wgpu_source" "$mobile_dir/gpui-wgpu-android.patch" .)
gpui_override=$(python3 -c 'import json, sys; print("paths=" + json.dumps(sys.argv[1:]))' "$patched_gpui" "$patched_base" "$patched_wgpu")
cargo --config "$gpui_override" build --release --locked --manifest-path "$manifest" --target "$target"
native_libs="$CARGO_TARGET_DIR/farcaster-mobile/jniLibs"
mkdir -p "$native_libs/arm64-v8a"
"$toolchain/llvm-strip" --strip-unneeded \
    -o "$native_libs/arm64-v8a/libfarcaster_mobile.so" \
    "$CARGO_TARGET_DIR/$target/release/libfarcaster_mobile.so"

"$gradle" --project-dir "$mobile_dir/android" \
    "-PgpuiJava=$gpui_java" "-PnativeLibs=$native_libs" "$assemble" "$@"
