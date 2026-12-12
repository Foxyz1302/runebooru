#!/usr/bin/env bash
# Build (and optionally install) a debug/release APK for the Rune shell.
# Adapted from Rune's scripts/android-run.sh: that script assumes the app lives in Rune's own
# workspace, this app has its own workspace under rune/. Kotlin host sources come from the pinned
# Rune checkout (RUNE_SRC); the app's Gradle-free packaging is the same aapt2 + d8 + apksigner path
# Rune's examples use.
#
# Usage: bash rune/android/build.sh [--build-only] [--release] [--abi arm64-v8a|x86_64]
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"            # rune/
REPO="$(cd "$ROOT/.." && pwd)"            # repository root
# dev e2efa0e at #6378, incl. 6b769d486 (#6407 backdrop_blur transparent-
# swapchain fix + RUNE_GPU_LOG degradation logging), on top of 6c7ae55 (#6394),
# on top of 2d495d64d (#6145), on top of fdfcc0b21 (#5594 isolated-layer reuse
# across presence scale/pipelined submits/per-page uploads), on top of
# 53432e17f (#5300 direct-sampled Android AHB import + allocation cache), on
# top of 1ecebea (#5022 AHB import and #5006 layer reuse) and the 2b3fcfdaa set
# (#4995 pinned shaders/damage, #4997 live image_fast, #4991 idle font
# eviction, #4993 outline-free Vulkan glyphs, #4986/#4979/#4971).
# Fallback 6c7ae557d; 2d495d64d older; c12eb7d0e is merged #4879 (re-add
# ImageFilter::Nearest if reverting that far).
# `RUNE_SRC` must be a checkout at this rev, not the old ~/sources/rune default.
PIN="7349c613d0d91a24bb3de219e24a9b0b8734fb36"
RUNE_SRC="${RUNE_SRC:-$HOME/sources/rune}"
MANIFEST="$HERE/AndroidManifest.xml"

BUILD_ONLY=0
PROFILE="debug"
CARGO_PROFILE_ARGS=()
ABI="arm64-v8a"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --build-only) BUILD_ONLY=1 ;;
    --release) PROFILE="release"; CARGO_PROFILE_ARGS=(--release) ;;
    --abi) shift; ABI="$1" ;;
    --help|-h) sed -n '2,9p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

case "$ABI" in
  arm64-v8a) TARGET="aarch64-linux-android" ;;
  x86_64) TARGET="x86_64-linux-android" ;;
  *) echo "unsupported ABI: $ABI" >&2; exit 2 ;;
esac

if [ ! -d "$RUNE_SRC/crates/rune/android/src/main/java/dev/rune" ]; then
  echo "Rune checkout not found at $RUNE_SRC (set RUNE_SRC)" >&2
  exit 1
fi
ACTUAL_REV="$(git -C "$RUNE_SRC" rev-parse HEAD 2>/dev/null || true)"
if [ "$ACTUAL_REV" != "$PIN" ]; then
  echo "error: RUNE_SRC is at '${ACTUAL_REV:-unknown}', not the pin $PIN" >&2
  echo "Set RUNE_SRC to a checkout at $PIN (rune/README.md has the fetch/worktree commands)." >&2
  exit 1
fi

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/opt/android-sdk}}"
NDK="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-}}"
if [ -z "$NDK" ] && [ -d "$SDK/ndk" ]; then
  NDK="$(ls -1d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -n 1)"
fi
[ -d "$NDK" ] || { echo "Android NDK not found (set ANDROID_NDK_HOME)" >&2; exit 1; }

PLATFORM_DIR="$(ls -1d "$SDK"/platforms/android-* 2>/dev/null | sort -V | tail -n 1)"
BUILD_TOOLS="$(ls -1d "$SDK"/build-tools/* 2>/dev/null | sort -V | tail -n 1)"
ANDROID_JAR="$PLATFORM_DIR/android.jar"
for tool in aapt2 d8 zipalign apksigner; do
  [ -x "$BUILD_TOOLS/$tool" ] || { echo "missing $BUILD_TOOLS/$tool" >&2; exit 1; }
done

HOST_OS="$(uname -s)"
case "$HOST_OS" in
  Linux) PREBUILT="linux-x86_64" ;;
  Darwin) PREBUILT="darwin-x86_64" ;;
  *) echo "unsupported host OS: $HOST_OS" >&2; exit 1 ;;
esac
NDK_BIN="$NDK/toolchains/llvm/prebuilt/$PREBUILT/bin"
CC_PATH="$(ls -1 "$NDK_BIN/$TARGET"*-clang 2>/dev/null | sort -V | tail -n 1)"
AR_PATH="$NDK_BIN/llvm-ar"
[ -x "$CC_PATH" ] || { echo "NDK clang not found for $TARGET" >&2; exit 1; }

TARGET_ENV="${TARGET//-/_}"
TARGET_UPPER="$(printf '%s' "$TARGET_ENV" | tr '[:lower:]' '[:upper:]')"
export "CC_${TARGET_ENV}=$CC_PATH"
export "AR_${TARGET_ENV}=$AR_PATH"
export "CARGO_TARGET_${TARGET_UPPER}_LINKER=$CC_PATH"

# --- libmpv (Android video) --------------------------------------------------
# The app links libmpv.so from the APK (rune/app/src/detail/video). Prebuilt
# arm64 libmpv lives outside the repo; MPV_LIBRARY_DIR overrides it for any ABI.
# Only the Android cargo build gets MPV_LIBRARY_DIR; host builds never do.
if [ -n "${MPV_LIBRARY_DIR:-}" ]; then
  MPV_LIB="$MPV_LIBRARY_DIR/libmpv.so"
  [ -f "$MPV_LIB" ] || { echo "error: MPV_LIBRARY_DIR has no libmpv.so: $MPV_LIBRARY_DIR" >&2; exit 1; }
else
  case "$ABI" in
    arm64-v8a)
      MPV_DEFAULT_DIR="$HOME/tools/mpv-android/arm64-v8a"
      # Verified media_kit v1.1.7 LGPL arm64 libmpv (16 KB LOAD alignment).
      MPV_JOB_DIR="/home/foxyz/.claude/jobs/f0465b75/tmp/mpv-android/lib/arm64-v8a"
      if [ -f "$MPV_DEFAULT_DIR/libmpv.so" ]; then
        MPV_LIBRARY_DIR="$MPV_DEFAULT_DIR"
      elif [ -f "$MPV_JOB_DIR/libmpv.so" ]; then
        echo "warning: using the verified libmpv at $MPV_JOB_DIR; copy it to $MPV_DEFAULT_DIR for a stable default" >&2
        MPV_LIBRARY_DIR="$MPV_JOB_DIR"
      else
        echo "error: no arm64 libmpv.so found (looked in $MPV_DEFAULT_DIR and $MPV_JOB_DIR); set MPV_LIBRARY_DIR" >&2
        exit 1
      fi
      ;;
    x86_64)
      echo "error: no x86_64 Android libmpv prebuilt; set MPV_LIBRARY_DIR to a directory with an x86_64-linux-android libmpv.so" >&2
      exit 1
      ;;
  esac
  MPV_LIB="$MPV_LIBRARY_DIR/libmpv.so"
fi

MPV_MACHINE="$("$NDK_BIN/llvm-readelf" -h "$MPV_LIB" | awk -F: '/Machine:/{gsub(/^ +| +$/, "", $2); print $2}')"
case "$ABI" in
  arm64-v8a) MPV_EXPECT="AArch64" ;;
  x86_64) MPV_EXPECT="Advanced Micro Devices X86-64" ;;
esac
[ "$MPV_MACHINE" = "$MPV_EXPECT" ] || {
  echo "error: $MPV_LIB is '$MPV_MACHINE', expected '$MPV_EXPECT' for $ABI" >&2
  exit 1
}
MPV_LOAD_ALIGN="$("$NDK_BIN/llvm-readelf" -l "$MPV_LIB" | awk '/LOAD/ && !found {print $NF; found=1}')"
echo "libmpv: $MPV_LIB (LOAD align $MPV_LOAD_ALIGN)"
[ "$MPV_LOAD_ALIGN" = "0x4000" ] || echo "warning: libmpv LOAD alignment is $MPV_LOAD_ALIGN, not 0x4000 (16 KB)" >&2

KOTLINC="${KOTLINC:-$HOME/tools/kotlin/kotlinc/bin/kotlinc}"
command -v "$KOTLINC" >/dev/null 2>&1 || KOTLINC="$(command -v kotlinc || true)"
[ -n "$KOTLINC" ] && [ -x "$KOTLINC" ] || { echo "kotlinc not found (set KOTLINC)" >&2; exit 1; }
export JAVA_HOME="${JAVA_HOME:-/usr/lib/jvm/java-21-openjdk}"

export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/home/foxyz/opencode-probe-target/rune}"

echo "Building rune-leafbooru ($TARGET, $PROFILE)..."
MPV_LIBRARY_DIR="$MPV_LIBRARY_DIR" \
  cargo build --manifest-path "$ROOT/Cargo.toml" --target "$TARGET" -p rune-leafbooru "${CARGO_PROFILE_ARGS[@]}" -j 3

SO_PATH="$CARGO_TARGET_DIR/$TARGET/$PROFILE/librune_leafbooru.so"
[ -f "$SO_PATH" ] || { echo "expected library not found: $SO_PATH" >&2; exit 1; }

OUT="$HERE/build/$ABI"
rm -rf "$OUT"
mkdir -p "$OUT/classes" "$OUT/dex" "$OUT/apk/lib/$ABI"

# check_android_so.py resolves DT_NEEDED basenames in the NDK sysroot. libmpv.so
# ships in the APK beside our library, so answer that one lookup with its path;
# libmpv's own NEEDED set and all strong undefined symbols are still checked.
CHECK_CLANG="$OUT/check-clang-with-mpv"
{
  echo '#!/bin/sh'
  echo 'for arg in "$@"; do'
  echo '  if [ "$arg" = "-print-file-name=libmpv.so" ]; then'
  echo "    echo '$MPV_LIB'"
  echo '    exit 0'
  echo '  fi'
  echo 'done'
  echo "exec '$CC_PATH' \"\$@\""
} > "$CHECK_CLANG"
chmod +x "$CHECK_CLANG"

python3 "$RUNE_SRC/scripts/check_android_so.py" \
  --so "$SO_PATH" \
  --clang "$CHECK_CLANG" \
  --nm "$NDK_BIN/llvm-nm" \
  --readelf "$NDK_BIN/llvm-readelf" \
  --require-symbol JNI_OnLoad

echo "Compiling Kotlin host (dev.rune, dev.foxyz.leafbooru.rune)..."
"$KOTLINC" -cp "$ANDROID_JAR" -jvm-target 11 -d "$OUT/classes.jar" \
  "$RUNE_SRC"/crates/rune/android/src/main/java/dev/rune/*.kt \
  "$HERE"/src/dev/foxyz/leafbooru/rune/*.kt

KOTLIN_STDLIB=""
KOTLINC_HOME="$(cd "$(dirname "$KOTLINC")/.." && pwd)"
if [ -f "$KOTLINC_HOME/lib/kotlin-stdlib.jar" ]; then
  KOTLIN_STDLIB="$KOTLINC_HOME/lib/kotlin-stdlib.jar"
elif [ -f "$KOTLINC_HOME/libexec/lib/kotlin-stdlib.jar" ]; then
  KOTLIN_STDLIB="$KOTLINC_HOME/libexec/lib/kotlin-stdlib.jar"
fi

D8_INPUTS=("$OUT/classes.jar")
[ -n "$KOTLIN_STDLIB" ] && D8_INPUTS+=("$KOTLIN_STDLIB")

"$BUILD_TOOLS/d8" --lib "$ANDROID_JAR" --min-api 26 --output "$OUT/dex" "${D8_INPUTS[@]}"

echo "Packaging APK..."
"$BUILD_TOOLS/aapt2" link -I "$ANDROID_JAR" --manifest "$MANIFEST" -A "$HERE/assets" -o "$OUT/unaligned.apk"

cp "$OUT/dex/classes.dex" "$OUT/apk/classes.dex"
cp "$SO_PATH" "$OUT/apk/lib/$ABI/librune_leafbooru.so"
cp "$MPV_LIB" "$OUT/apk/lib/$ABI/libmpv.so"
(cd "$OUT/apk" && zip -q -r "$OUT/unaligned.apk" classes.dex "lib/$ABI/librune_leafbooru.so" "lib/$ABI/libmpv.so")

"$BUILD_TOOLS/zipalign" -f -p 4 "$OUT/unaligned.apk" "$OUT/aligned.apk"

KEYSTORE="$HERE/build/debug.keystore"
if [ ! -f "$KEYSTORE" ]; then
  keytool -genkeypair -noprompt \
    -keystore "$KEYSTORE" -storepass android -keypass android \
    -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=leafbooru Rune Debug,O=leafbooru,C=US" >/dev/null 2>&1
fi

APK="$OUT/rune-leafbooru-$ABI.apk"
"$BUILD_TOOLS/apksigner" sign \
  --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
  --out "$APK" "$OUT/aligned.apk"

echo "Built APK: $APK"
if [ "$BUILD_ONLY" -eq 1 ]; then
  exit 0
fi

APP_ID="$(awk -F'"' '/package=/{print $2; exit}' "$MANIFEST")"
adb install -r "$APK"
adb shell am start -n "$APP_ID/dev.foxyz.leafbooru.rune.LeafbooruActivity"
