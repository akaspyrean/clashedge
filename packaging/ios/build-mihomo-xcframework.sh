#!/usr/bin/env bash
# Build the shared Mihomo Go core as an iOS static library and package it as
# an XCFramework (device + arm64 simulator slices).
#
# Runs on macOS with Xcode. The Go lifecycle code is the same package Android
# uses (packaging/android/mihomo-wrapper); packaging/ios/mihomo-wrapper only
# adds the C ABI the PacketTunnel extension links against.
#
# Usage: packaging/ios/build-mihomo-xcframework.sh [output-dir]
#   MIHOMO_SOURCE     optional path to a mihomo checkout (CI sets it when the
#                     source is not a sibling of the repository)
#   IPHONEOS_DEPLOYMENT_TARGET  minimum iOS version (default 14.0)
set -euo pipefail

SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
WRAPPER_DIR="$SCRIPT_DIR/mihomo-wrapper"
OUT_DIR="${1:-$REPO_ROOT/apps/ios/Frameworks}"
MIN_IOS="${IPHONEOS_DEPLOYMENT_TARGET:-14.0}"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: the Mihomo iOS static library needs macOS + Xcode" >&2
  exit 1
fi

BUILD_DIR=$(mktemp -d)
# MIHOMO_SOURCE rewrites the replace for CI; restore the committed go.mod even
# if the build fails so a developer's checkout is never left dirty.
cp "$WRAPPER_DIR/go.mod" "$BUILD_DIR/go.mod.committed"
trap 'cp "$BUILD_DIR/go.mod.committed" "$WRAPPER_DIR/go.mod"; rm -rf "$BUILD_DIR"' EXIT

# The committed go.mod points at a sibling mihomo checkout (same convention as
# the Android wrapper). CI checks the source out elsewhere, so rewrite the
# replace locally for this build only (go.mod is ephemeral in a CI workspace).
if [[ -n "${MIHOMO_SOURCE:-}" ]]; then
  ( cd "$WRAPPER_DIR" && go mod edit -replace "github.com/metacubex/mihomo=$MIHOMO_SOURCE" )
fi

build_slice() {
  local sdk="$1" arch="$2" out="$3" min_flag="$4"
  local sdk_path cc
  sdk_path=$(xcrun --sdk "$sdk" --show-sdk-path)
  cc=$(xcrun --sdk "$sdk" --find clang)
  mkdir -p "$out"
  echo "==> Mihomo iOS slice: sdk=$sdk arch=$arch min=$MIN_IOS"
  (
    cd "$WRAPPER_DIR"
    CGO_ENABLED=1 GOOS=ios GOARCH="$arch" \
      CC="$cc" \
      CGO_CFLAGS="-isysroot $sdk_path -arch $arch $min_flag" \
      CGO_LDFLAGS="-isysroot $sdk_path -arch $arch $min_flag" \
      go build -trimpath -buildvcs=false -buildmode=c-archive -o "$out/libmihomo.a" .
  )
}

build_slice iphoneos arm64 "$BUILD_DIR/device" "-miphoneos-version-min=$MIN_IOS"
build_slice iphonesimulator arm64 "$BUILD_DIR/simulator" "-mios-simulator-version-min=$MIN_IOS"

for slice in device simulator; do
  test -f "$BUILD_DIR/$slice/libmihomo.a"
  test -f "$BUILD_DIR/$slice/libmihomo.h"
done

mkdir -p "$OUT_DIR"
rm -rf "$OUT_DIR/MihomoCore.xcframework"
xcodebuild -create-xcframework \
  -library "$BUILD_DIR/device/libmihomo.a" -headers "$BUILD_DIR/device" \
  -library "$BUILD_DIR/simulator/libmihomo.a" -headers "$BUILD_DIR/simulator" \
  -output "$OUT_DIR/MihomoCore.xcframework"

echo "MihomoCore.xcframework written to $OUT_DIR"
