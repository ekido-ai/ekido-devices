#!/usr/bin/env bash
# Builds the two native libraries the app needs, for 64-bit ARM phones, into app/src/main/jniLibs.
#   ANDROID_NDK_HOME=<ndk folder> bash android/build-native.sh [more CMake options]
# Needs cmake, ninja and the Rust target aarch64-linux-android. CMAKE names another cmake.
set -euo pipefail
cd "$(dirname "$0")"
CMAKE=${CMAKE:-cmake}
OUT=app/src/main/jniLibs/arm64-v8a
BUILD=${ENGINE_BUILD_DIR:-engine/build}
BIN=$(echo "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin)
mkdir -p "$OUT"

clang="$BIN/aarch64-linux-android28-clang"
if [ -f "$clang.cmd" ]; then clang="$clang.cmd"; fi
CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$clang" RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
  cargo build --locked --release --manifest-path native/Cargo.toml --target aarch64-linux-android
cp "${CARGO_TARGET_DIR:-native/target}/aarch64-linux-android/release/libekido.so" "$OUT/"

"$CMAKE" -S engine -B "$BUILD" -G Ninja -DCMAKE_TOOLCHAIN_FILE="$ANDROID_NDK_HOME/build/cmake/android.toolchain.cmake" \
  -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-28 -DANDROID_STL=c++_static -DCMAKE_BUILD_TYPE=Release "$@"
"$CMAKE" --build "$BUILD" --target ekidoengine
"$BIN/llvm-strip" -o "$OUT/libekidoengine.so" "$BUILD/libekidoengine.so"
ls -l "$OUT"
