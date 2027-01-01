#!/usr/bin/env bash
# Link deps/ios/smoke/native-smoke.c against the static iOS prefix and, for the
# simulator, run it inside a booted simulator.
#
#   deps/ios/smoke-native.sh iphonesimulator   # link, then run with simctl spawn
#   deps/ios/smoke-native.sh iphoneos          # link only: a device needs signing
#
# The libraries on the link line are exactly what
# `pkg-config --static --cflags --libs gdal geos` prints for the prefix, so a
# successful link also tests the .pc files' static closure. (The closure
# names -lc++, -lsqlite3 and -lz more than once; ld only warns about that.)
#
# Environment:
#   CARTO_IOS_SIMULATOR     UDID of the simulator to use. Default: the first
#                           booted one; when none is booted, "iPhone 17 Pro"
#                           is booted headless and left running.
#   IOS_DEPLOYMENT_TARGET   default 26.0 (must match the prefix)
#   CARTO_IOS_OUT           output root, default deps/ios/out
set -euo pipefail

SDK_NAME=${1:-}
IOS_MIN=${IOS_DEPLOYMENT_TARGET:-26.0}
case "$SDK_NAME" in
  iphonesimulator) TRIPLE="arm64-apple-ios$IOS_MIN-simulator" ;;
  iphoneos) TRIPLE="arm64-apple-ios$IOS_MIN" ;;
  *) sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2 ;;
esac

HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${CARTO_IOS_OUT:-$HERE/out}
PREFIX="$OUT/prefix/$SDK_NAME-arm64"
BINARY="$OUT/build/$SDK_NAME-arm64/smoke/native-smoke"
[ -f "$PREFIX/lib/libgdal.a" ] || { echo "error: no prefix at $PREFIX; run build-native.sh $SDK_NAME" >&2; exit 1; }

unset SDKROOT PKG_CONFIG_PATH CFLAGS LDFLAGS CPATH LIBRARY_PATH
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"
mkdir -p "$(dirname "$BINARY")"
# shellcheck disable=SC2046
xcrun --sdk "$SDK_NAME" clang -target "$TRIPLE" -std=c11 -Wall -Wextra -Werror -O1 \
  "$HERE/smoke/native-smoke.c" $(pkg-config --static --cflags --libs gdal geos) \
  -Wl,-no_warn_duplicate_libraries -o "$BINARY"

echo "linked: $BINARY ($(stat -f %z "$BINARY") bytes)"
xcrun vtool -show-build "$BINARY" | sed -n '2,$p'
echo "dynamic libraries:"
otool -L "$BINARY" | sed -n '2,$p'

if [ "$SDK_NAME" = iphoneos ]; then
  echo "device slice: linked only (no signing identity, nothing can run on a device)"
  exit 0
fi

booted_device() {
  xcrun simctl list devices booted -j | python3 -I -c '
import json, sys
for devices in json.load(sys.stdin)["devices"].values():
    for device in devices:
        if device["state"] == "Booted":
            print(device["udid"])
            sys.exit()'
}
named_device() {
  xcrun simctl list devices available -j | python3 -I -c '
import json, sys
for runtime, devices in sorted(json.load(sys.stdin)["devices"].items(), reverse=True):
    for device in devices:
        if device["name"] == sys.argv[1]:
            print(device["udid"])
            sys.exit()' "$1"
}

DEVICE=${CARTO_IOS_SIMULATOR:-$(booted_device)}
if [ -z "$DEVICE" ]; then
  DEVICE=$(named_device "iPhone 17 Pro")
  [ -n "$DEVICE" ] || { echo "error: no booted simulator and no iPhone 17 Pro to boot" >&2; exit 1; }
  echo "booting simulator $DEVICE headless (it is left running)"
  xcrun simctl boot "$DEVICE"
fi
xcrun simctl bootstatus "$DEVICE" >/dev/null
echo "simulator: $(xcrun simctl list devices | grep "$DEVICE" | sed 's/^ *//')"

# simctl passes SIMCTL_CHILD_<NAME> to the spawned process as <NAME>.
SIMCTL_CHILD_PROJ_DATA="$PREFIX/share/proj" \
  xcrun simctl spawn "$DEVICE" "$BINARY" "$PREFIX/share"
