#!/usr/bin/env bash
# No arguments: run on an isolated headless iOS 27 simulator.
# iphoneos: link the device slice only. No signing identity is required.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
sdk=${1:-iphonesimulator}
read -r floor gdal proj db size < <(python3 -I - "$here/manifest.json" <<'PY'
import json, sys
with open(sys.argv[1]) as stream:
    m = json.load(stream)
print(m["deployment_target"], m["components"]["gdal"]["version"],
      m["components"]["proj"]["version"], m["proj_db"]["sha256"], m["proj_db"]["size"])
PY
)
case "$sdk" in
    iphonesimulator) target="arm64-apple-ios$floor-simulator"; slice=ios-arm64-simulator ;;
    iphoneos) target="arm64-apple-ios$floor"; slice=ios-arm64 ;;
    *) echo "usage: $0 [iphonesimulator|iphoneos]" >&2; exit 2 ;;
esac
prefix="$here/out/$sdk/prefix"
probe="$here/out/$sdk/build/smoke"
mkdir -p "$probe/Frameworks"
# Link against the prefix; at runtime load only the packaged framework.
ditto "$here/out/GEOS.xcframework/$slice/GEOS.framework" "$probe/Frameworks/GEOS.framework"
unset SDKROOT PKG_CONFIG_PATH CFLAGS LDFLAGS CPATH LIBRARY_PATH
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
read -r -a libs < <(pkg-config --static --cflags --libs gdal geos)
xcrun --sdk "$sdk" clang -target "$target" -std=c11 -Wall -Wextra -Werror -O1 \
    "-DEXPECTED_GDAL=\"$gdal\"" "-DEXPECTED_PROJ=\"$proj\"" \
    "-DEXPECTED_SHA256=\"$db\"" "-DEXPECTED_SIZE=$size" \
    "$here/native-smoke.c" "${libs[@]}" -Wl,-no_warn_duplicate_libraries \
    -Wl,-rpath,@executable_path/Frameworks -o "$probe/native-smoke"

otool -L "$probe/native-smoke" | tee "$probe/links.txt"
grep -Fq '@rpath/GEOS.framework/GEOS ' "$probe/links.txt"
nm -gU "$probe/native-smoke" > "$probe/defined.txt"
if grep -E ' (_GEOS|__Z.*4geos)' "$probe/defined.txt"; then
    echo "error: probe defines GEOS symbols" >&2
    exit 1
fi
if [[ $sdk == iphoneos ]]; then
    echo "Device slice linked only. No device run."
    exit 0
fi

# Never boot, reuse or shut down a simulator owned by another job.
runtime=$(xcrun simctl list runtimes -j | python3 -I -c '
import json, sys
available = [r for r in json.load(sys.stdin)["runtimes"] if r["isAvailable"]
             and r["identifier"].startswith("com.apple.CoreSimulator.SimRuntime.iOS-" + sys.argv[1] + "-")]
if not available:
    sys.exit("Install iOS " + sys.argv[1] + " with xcodebuild -downloadPlatform iOS")
print(max(available, key=lambda r: tuple(map(int, r["version"].split("."))))["identifier"])
' "${floor%%.*}")
device=$(xcrun simctl create "Carto native smoke" com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro "$runtime")
cleanup() {
    xcrun simctl shutdown "$device" >/dev/null 2>&1 || true
    xcrun simctl delete "$device"
}
trap cleanup EXIT
echo "Using $runtime ($device)"
xcrun simctl boot "$device"
xcrun simctl bootstatus "$device" >/dev/null
codecs="$here/../../testdata/codecs"
SIMCTL_CHILD_PROJ_DATA="$prefix/share/proj" xcrun simctl spawn "$device" \
    "$probe/native-smoke" "$prefix/share" "$codecs"/*.tif "$codecs"/RGB.{webp,png,jpg}
