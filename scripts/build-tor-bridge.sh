#!/usr/bin/env bash
# Build the wallet's Tor library (native/tor-bridge: Arti behind a local
# SOCKS5 port and a JSON C ABI).
#
# Desktop: puts it where the bundle picks it up, beside the group-messaging
# library:  apps/wallet/src-tauri/frameworks/libtor_bridge.{dylib,so} or
# tor_bridge.dll
# Android (--target aarch64-linux-android): needs the NDK (ANDROID_NDK_HOME
# or NDK_HOME) and leaves the library in
#   target/tor-bridge/aarch64-linux-android/release/libtor_bridge.so
#
# Usage: scripts/build-tor-bridge.sh [--target <triple>]
set -euo pipefail

HERE="$(cd "$(dirname "$0")/.." && pwd)"
CRATE="$HERE/native/tor-bridge"
OUT="$HERE/apps/wallet/src-tauri/frameworks"
# (Expanded below in a way macOS's old bash accepts when it is empty.)
TARGET_ARGS=()
TRIPLE=""
if [[ "${1:-}" == "--target" ]]; then
  TRIPLE="$2"
  TARGET_ARGS=(--target "$TRIPLE")
  rustup target add "$TRIPLE" >/dev/null
fi

if [[ "$TRIPLE" == *-linux-android* ]]; then
  NDK="${ANDROID_NDK_HOME:-${NDK_HOME:-}}"
  [[ -d "$NDK" ]] || { echo "Set ANDROID_NDK_HOME (or NDK_HOME) to the Android NDK" >&2; exit 1; }
  HOST_TAG="$(ls "$NDK/toolchains/llvm/prebuilt" | head -1)"
  BIN="$NDK/toolchains/llvm/prebuilt/$HOST_TAG/bin"
  # The wallet's minSdk (tauri.conf.json).
  API=26
  CLANG="$BIN/${TRIPLE/armv7-linux-androideabi/armv7a-linux-androideabi}${API}-clang"
  ENVNAME="$(echo "$TRIPLE" | tr 'a-z-' 'A-Z_')"
  export "CARGO_TARGET_${ENVNAME}_LINKER=$CLANG"
  export "CC_${TRIPLE//-/_}=$CLANG"
  export "AR_${TRIPLE//-/_}=$BIN/llvm-ar"
fi

# Build the xz (lzma) code into the library. Left alone, its build script
# links whatever copy the build machine has: on the Mac build machine that is
# Homebrew's (/opt/homebrew/opt/xz/lib/liblzma.5.dylib), which a person's Mac
# doesn't have, so the library wouldn't load there and the wallet said "Tor
# isn't included in this build" (found on 0.1.115, 2026-12-29).
export LZMA_API_STATIC=1

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HERE/target/tor-bridge}"
( cd "$CRATE" && cargo build --release --locked --lib ${TARGET_ARGS[@]+"${TARGET_ARGS[@]}"} )

DIR="$CARGO_TARGET_DIR/${TRIPLE:+$TRIPLE/}release"
if [[ "$TRIPLE" == *-linux-android* ]]; then
  # Into the Android project, so the APK carries it beside the app's own library.
  case "$TRIPLE" in
    aarch64-*) ABI=arm64-v8a ;;
    armv7-*) ABI=armeabi-v7a ;;
    x86_64-*) ABI=x86_64 ;;
    *) ABI=x86 ;;
  esac
  JNI="$HERE/apps/wallet/src-tauri/gen/android/app/src/main/jniLibs/$ABI"
  mkdir -p "$JNI"
  cp "$DIR/libtor_bridge.so" "$JNI/"
  ls -la "$JNI/libtor_bridge.so"
  exit 0
fi
mkdir -p "$OUT"
case "$(uname -s)" in
  Darwin)
    cp "$DIR/libtor_bridge.dylib" "$OUT/"
    # Loaded by path from Contents/Frameworks.
    install_name_tool -id "@rpath/libtor_bridge.dylib" "$OUT/libtor_bridge.dylib"
    # It may only need what every Mac has. Anything from the build machine
    # (Homebrew, /usr/local) would make it fail to load on a person's Mac.
    otool -L "$OUT/libtor_bridge.dylib"
    if otool -L "$OUT/libtor_bridge.dylib" | tail -n +2 | awk '{print $1}' | grep -v -e '^@rpath/libtor_bridge.dylib$' -e '^/usr/lib/' -e '^/System/Library/'; then
      echo "libtor_bridge.dylib needs a library that isn't part of macOS (above). It would not load on a person's Mac." >&2
      exit 1
    fi
    ;;
  Linux) cp "$DIR/libtor_bridge.so" "$OUT/" ;;
  *) cp "$DIR/tor_bridge.dll" "$OUT/" ;;
esac
ls -la "$OUT"
