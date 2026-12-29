#!/usr/bin/env bash
# Build the Rust engine as a static library, generate the Swift bindings with
# UniFFI, and package both as app/Packages/CartoEngine/CartoEngineFFI.xcframework.
#
#   scripts/build-engine.sh            # debug
#   scripts/build-engine.sh release
#   scripts/build-engine.sh smoke     # isolated Mac smoke host only
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
PROFILE=${1:-debug}
ENGINE="$ROOT/engine"
PKG="$ROOT/app/Packages/CartoEngine"

cd "$ENGINE"
case "$PROFILE" in
  smoke)
    # Synthetic HydroSHEDS replay is available only in this test bundle.
    cargo build --release -p carto-ffi -p uniffi-bindgen --features carto-ffi/mac-smoke
    TARGET="$ENGINE/target/release" ;;
  release)
    cargo build --release -p carto-ffi -p uniffi-bindgen
    TARGET="$ENGINE/target/release" ;;
  *)
    cargo build -p carto-ffi -p uniffi-bindgen
    TARGET="$ENGINE/target/debug" ;;
esac

# The engine embeds the compiled terrain kernels. Refuse a package in which
# either app's static archive or UniFFI's dynamic library lost that payload.
python3 "$ROOT/scripts/check-terrain-kernel.py" "$TARGET"

GEN="$PKG/Generated"
rm -rf "$GEN"
mkdir -p "$GEN/include" "$PKG/Sources/CartoEngine"
"$TARGET/uniffi-bindgen" generate \
  --library "$TARGET/libcarto_ffi.dylib" \
  --language swift \
  --out-dir "$GEN"
mv "$GEN"/*.h "$GEN/include/"
mv "$GEN"/*.modulemap "$GEN/include/module.modulemap"
rm -f "$PKG/Sources/CartoEngine"/*.swift
mv "$GEN"/*.swift "$PKG/Sources/CartoEngine/"

rm -rf "$PKG/CartoEngineFFI.xcframework"
xcodebuild -create-xcframework \
  -library "$TARGET/libcarto_ffi.a" \
  -headers "$GEN/include" \
  -output "$PKG/CartoEngineFFI.xcframework" > /dev/null
echo "engine ($PROFILE) → $PKG/CartoEngineFFI.xcframework"
