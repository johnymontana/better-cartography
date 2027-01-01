#!/usr/bin/env bash
# Build the Rust engine as a static library for iOS, generate the Swift
# bindings from it, and package it with the macOS slice as
# app/Packages/CartoEngine/CartoEngineFFI.xcframework.
#
#   scripts/build-engine-ios.sh                # simulator (Apple silicon), release
#   scripts/build-engine-ios.sh --device       # simulator and device
#   scripts/build-engine-ios.sh --device-only  # device only (build and link; no signing here)
#   scripts/build-engine-ios.sh --debug        # the dev profile instead of release
#   scripts/build-engine-ios.sh --no-package   # stop after libcarto_ffi.a
#   scripts/build-engine-ios.sh --no-macos     # an XCFramework without the macOS slice
#   scripts/build-engine-ios.sh --check        # type-check the workspace for the targets, link nothing
#   scripts/build-engine-ios.sh --print-env    # print the cargo environment per target and exit
#
# scripts/build-engine.sh stays the Mac build and is not changed by this
# script. Run it first: its macOS library becomes the XCFramework's macOS
# slice. Running it again afterwards rewrites the XCFramework with the macOS
# slice only; run this script once more to put the iOS slices back.
#
# Needs, per target, the static native prefix that deps/ios/build-native.sh
# builds (GDAL, PROJ, GEOS, libtiff):
#
#   aarch64-apple-ios-sim  deps/ios/out/prefix/iphonesimulator-arm64
#   aarch64-apple-ios      deps/ios/out/prefix/iphoneos-arm64
#
# and the static DuckDB with its spatial extension linked in that
# deps/ios/build-duckdb.sh builds against that prefix (<id> is the content of
# that directory's BUILD-ID file, and changes with the library):
#
#   aarch64-apple-ios-sim  deps/ios/out/duckdb/iphonesimulator-arm64/<id>
#   aarch64-apple-ios      deps/ios/out/duckdb/iphoneos-arm64/<id>
#
# The environment each cargo call gets (`--print-env` prints it). Everything
# is scoped to the iOS target, so build scripts compiled for this Mac in the
# same cargo call are unaffected:
#
#   PKG_CONFIG_ALLOW_CROSS_<target>=1        pkg-config-rs refuses a cross build without it
#   PKG_CONFIG_LIBDIR_<target>=<prefix>/lib/pkgconfig
#                                            the only place .pc files are read from: replaces
#                                            pkg-config's default directories, so a Homebrew
#                                            gdal.pc for macOS can never be picked up
#   PKG_CONFIG_PATH_<target>=                empty: hides any PKG_CONFIG_PATH of the shell
#   PKG_CONFIG_SYSROOT_DIR_<target>=         empty: the prefix's .pc files hold absolute
#                                            paths (${pcfiledir}), a sysroot would be
#                                            prepended to them and break them
#   GDAL_STATIC=1                            gdal-sys: link GDAL and its whole pkg-config
#                                            closure statically (carto-data/build.rs does the
#                                            same for PROJ and libtiff on iOS by itself)
#   GDAL_HOME, GDAL_LIB_DIR, GDAL_INCLUDE_DIR, GDAL_VERSION, GDAL_DYNAMIC: unset. With
#                                            GDAL_VERSION set, gdal-sys carries on without
#                                            any link directive when pkg-config fails;
#                                            unset, a missing gdal.pc is a build error.
#   DUCKDB_LIB_DIR=<duckdb>/lib, DUCKDB_INCLUDE_DIR=<duckdb>/include, DUCKDB_STATIC=1
#                                            libduckdb-sys: link <duckdb>/lib/libduckdb_static.a
#                                            instead of a dynamic libduckdb. On iOS the duckdb
#                                            crate has no `bundled` feature (carto-data's
#                                            Cargo.toml), so nothing is compiled; the Mac build
#                                            keeps `bundled` and ignores these three. rustc
#                                            copies the library into libduckdb-sys's rlib and
#                                            cargo does not watch the file, so a rebuilt DuckDB
#                                            is picked up because its directory name changed.
#   IPHONEOS_DEPLOYMENT_TARGET               from engine/.cargo/config.toml unless already set
#   CARGO_PROFILE_RELEASE_LTO=off, CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
#                                            release only: the workspace profile's thin LTO
#                                            with one codegen unit takes far longer; CI's App
#                                            job makes the same trade. Set either variable
#                                            to override.
#
# <target> is the Rust target with dashes as underscores, for example
# PKG_CONFIG_LIBDIR_aarch64_apple_ios_sim.
#
# Other environment:
#   CARTO_IOS_OUT        output root of the native build, default deps/ios/out
#   CARTO_CARGO_JOBS     cargo -j; default is cargo's own (a seeded worktree caps it at 6)
#   CARTO_MACOS_LIB      a macOS libcarto_ffi.a for the macOS slice. Default: the macOS slice
#                        of the XCFramework already in the package, else
#                        engine/target/{release,debug}/libcarto_ffi.a
#   CARTO_IOS_XCFRAMEWORK_OUT  where to write the XCFramework instead of the package
#
# Output:
#   engine/target/<target>/<profile>/libcarto_ffi.a
#   engine/target/<target>/<profile>/libcarto_ffi.native-static-libs.txt
#       the SDK libraries and frameworks the final link of an app needs (rustc's
#       `--print native-static-libs`); the third-party static libraries are inside the archive
#   app/Packages/CartoEngine/{Sources/CartoEngine/*.swift,Generated/include}   the bindings
#   app/Packages/CartoEngine/CartoEngineFFI.xcframework
#
# The iOS archive merges what rustc links statically: DuckDB (with spatial),
# GDAL, PROJ, GEOS, libtiff and Skia are members of libcarto_ffi.a. PROJ and libtiff are in it twice (once
# through carto-data, once through gdal-sys's closure); a linker takes the first
# copy of each member, so do not link this archive with -all_load or -force_load.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
ENGINE="$ROOT/engine"
PKG="$ROOT/app/Packages/CartoEngine"
IOS_OUT=${CARTO_IOS_OUT:-$ROOT/deps/ios/out}
XCFRAMEWORK=${CARTO_IOS_XCFRAMEWORK_OUT:-$PKG/CartoEngineFFI.xcframework}

SIMULATOR=aarch64-apple-ios-sim
DEVICE=aarch64-apple-ios

usage() {
  sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 2
}
fail() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}
note() {
  printf '%s\n' "$*" >&2
}

TARGETS=("$SIMULATOR")
PROFILE=release
MODE=build
PACKAGE=1
MACOS=1
for argument in "$@"; do
  case "$argument" in
    --device) TARGETS=("$SIMULATOR" "$DEVICE") ;;
    --device-only) TARGETS=("$DEVICE") ;;
    --debug) PROFILE=debug ;;
    --release) PROFILE=release ;;
    --check) MODE=check ;;
    --print-env) MODE=print-env ;;
    --no-package) PACKAGE=0 ;;
    --no-macos) MACOS=0 ;;
    *) usage ;;
  esac
done

# Rust target → the native prefix's slice name, and the platform number its
# Mach-O objects carry in LC_BUILD_VERSION (2 is iOS, 7 the iOS simulator).
slice_of() {
  case "$1" in
    "$SIMULATOR") echo iphonesimulator-arm64 ;;
    "$DEVICE") echo iphoneos-arm64 ;;
  esac
}
platform_of() {
  case "$1" in
    "$SIMULATOR") echo 7 ;;
    "$DEVICE") echo 2 ;;
  esac
}
prefix_of() {
  echo "$IOS_OUT/prefix/$(slice_of "$1")"
}
# The current DuckDB build of a target: deps/ios/build-duckdb.sh names its
# directory after the library's content and records the name in BUILD-ID.
duckdb_of() {
  local root id
  root="$IOS_OUT/duckdb/$(slice_of "$1")"
  id=$(cat "$root/BUILD-ID" 2> /dev/null) || id=missing
  echo "$root/$id"
}

DEPLOYMENT_TARGET=${IPHONEOS_DEPLOYMENT_TARGET:-$(
  sed -n 's/^[[:space:]]*IPHONEOS_DEPLOYMENT_TARGET[[:space:]]*=[[:space:]]*"\([0-9.]*\)".*/\1/p' \
    "$ENGINE/.cargo/config.toml"
)}
[[ -n "$DEPLOYMENT_TARGET" ]] || fail "engine/.cargo/config.toml names no IPHONEOS_DEPLOYMENT_TARGET"

# The environment of a cargo call for one target, one NAME=value per line.
# `env -u` arguments for the variables that must be absent come separately
# (UNSET below), because `env` takes them before the assignments.
UNSET=(-u GDAL_HOME -u GDAL_LIB_DIR -u GDAL_INCLUDE_DIR -u GDAL_VERSION -u GDAL_DYNAMIC)
cargo_env() {
  local target=$1 prefix duckdb name
  prefix=$(prefix_of "$target")
  duckdb=$(duckdb_of "$target")
  name=${target//-/_}
  echo "PKG_CONFIG_ALLOW_CROSS_$name=1"
  echo "PKG_CONFIG_LIBDIR_$name=$prefix/lib/pkgconfig"
  echo "PKG_CONFIG_PATH_$name="
  echo "PKG_CONFIG_SYSROOT_DIR_$name="
  echo "GDAL_STATIC=1"
  echo "DUCKDB_LIB_DIR=$duckdb/lib"
  echo "DUCKDB_INCLUDE_DIR=$duckdb/include"
  echo "DUCKDB_STATIC=1"
  echo "IPHONEOS_DEPLOYMENT_TARGET=$DEPLOYMENT_TARGET"
  if [[ "$PROFILE" == release ]]; then
    echo "CARGO_PROFILE_RELEASE_LTO=${CARGO_PROFILE_RELEASE_LTO:-off}"
    echo "CARGO_PROFILE_RELEASE_CODEGEN_UNITS=${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}"
  fi
}

if [[ "$MODE" == print-env ]]; then
  for target in "${TARGETS[@]}"; do
    printf '# %s (unset: GDAL_HOME GDAL_LIB_DIR GDAL_INCLUDE_DIR GDAL_VERSION GDAL_DYNAMIC)\n' "$target"
    cargo_env "$target"
  done
  exit 0
fi

command -v cargo > /dev/null || fail "cargo is not on PATH"
command -v pkg-config > /dev/null || command -v pkgconf > /dev/null \
  || fail "pkg-config is not on PATH (brew install pkgconf)"
if command -v rustup > /dev/null; then
  installed=$(cd "$ENGINE" && rustup target list --installed)
  for target in "${TARGETS[@]}"; do
    grep -qx "$target" <<< "$installed" \
      || fail "the Rust target $target is not installed: rustup target add $target (rust-toolchain.toml lists it)"
  done
fi

# The prefix must exist, describe the three libraries the engine probes, hold
# static archives, and be built for this target's platform.
check_prefix() {
  local target=$1 prefix slice sdk package archive built platform minimum duckdb
  prefix=$(prefix_of "$target")
  slice=$(slice_of "$target")
  sdk=${slice%-arm64}
  duckdb=$(duckdb_of "$target")
  [[ -f "$duckdb/lib/libduckdb_static.a" ]] || fail "$duckdb/lib/libduckdb_static.a is missing: the engine links a static DuckDB with the spatial extension on iOS.
  Build it first (after deps/ios/build-native.sh $sdk): deps/ios/build-duckdb.sh $sdk"
  for package in gdal proj libtiff-4; do
    [[ -f "$prefix/lib/pkgconfig/$package.pc" ]] || fail "$prefix/lib/pkgconfig/$package.pc is missing.
  Build the native libraries for $target first: deps/ios/build-native.sh $sdk"
  done
  for archive in libgdal.a libproj.a libtiff.a; do
    [[ -f "$prefix/lib/$archive" ]] || fail "$prefix/lib/$archive is missing: the engine links these statically on iOS.
  Build them first: deps/ios/build-native.sh $sdk"
  done
  # Every member of an archive records its platform and minimum OS; the first
  # member of the smallest archive stands for the prefix. awk reads to the end
  # of otool's output, so the pipeline cannot fail on a closed pipe.
  built=$(xcrun otool -l "$prefix/lib/libtiff.a" 2> /dev/null | awk '
    /LC_BUILD_VERSION/ { seen = 1 }
    seen && $1 == "platform" && platform == "" { platform = $2 }
    seen && $1 == "minos" && minimum == "" { minimum = $2 }
    END { print platform, minimum }')
  platform=${built%% *}
  minimum=${built##* }
  if [[ -n "$platform" && "$platform" != "$(platform_of "$target")" ]]; then
    fail "$prefix/lib/libtiff.a is built for Mach-O platform $platform, but $target needs $(platform_of "$target") (2 is iOS, 7 the iOS simulator)"
  fi
  if [[ -n "$minimum" && "$minimum" != "$DEPLOYMENT_TARGET" ]]; then
    note "warning: $prefix is built for iOS $minimum and the engine for iOS $DEPLOYMENT_TARGET; keep them equal (engine/.cargo/config.toml, deps/ios/build-native.sh)"
  fi
}

JOBS=()
[[ -n "${CARTO_CARGO_JOBS:-}" ]] && JOBS=(-j "$CARTO_CARGO_JOBS")

# Run cargo in engine/ with the environment of `target`.
cargo_for() {
  local target=$1 line
  shift
  local assignments=()
  while IFS= read -r line; do
    assignments+=("$line")
  done < <(cargo_env "$target")
  (cd "$ENGINE" && env "${UNSET[@]}" "${assignments[@]}" cargo "$@")
}

if [[ "$MODE" == check ]]; then
  for target in "${TARGETS[@]}"; do
    check_prefix "$target"
    note "type-checking the workspace for $target"
    cargo_for "$target" check --locked --workspace --target "$target" ${JOBS[@]+"${JOBS[@]}"}
  done
  exit 0
fi

PROFILE_ARGUMENTS=()
[[ "$PROFILE" == release ]] && PROFILE_ARGUMENTS=(--release)

LIBRARIES=()
for target in "${TARGETS[@]}"; do
  check_prefix "$target"
  output="$ENGINE/target/$target/$PROFILE"
  log="$output/build-engine-ios.log"
  mkdir -p "$output"
  note "building libcarto_ffi.a for $target ($PROFILE, iOS $DEPLOYMENT_TARGET); log: $log"
  # Only the static library: carto-ffi also declares a cdylib (UniFFI reads the
  # Mac one), and an iOS dylib would need every native library at link time.
  # `--print native-static-libs` makes rustc name what the final link needs.
  if ! cargo_for "$target" rustc --locked -p carto-ffi --lib --crate-type staticlib \
    --target "$target" ${PROFILE_ARGUMENTS[@]+"${PROFILE_ARGUMENTS[@]}"} ${JOBS[@]+"${JOBS[@]}"} \
    -- --print native-static-libs > "$log" 2>&1; then
    tail -n 60 "$log" >&2
    fail "the engine did not build for $target (full log: $log)"
  fi
  library="$output/libcarto_ffi.a"
  [[ -f "$library" ]] || fail "cargo reported success but $library does not exist"
  # cargo replays the note from its cache when nothing was rebuilt; keep the
  # previous file if a run prints none.
  if natives=$(sed -n 's/^.*native-static-libs: //p' "$log" | tail -n 1) && [[ -n "$natives" ]]; then
    printf '%s\n' "$natives" > "$output/libcarto_ffi.native-static-libs.txt"
  fi
  # The point of the static prefix: GDAL must be inside the archive. Only the
  # count decides: nm exits non-zero on the archive's members that are not
  # objects (Rust metadata), and grep -c reads its whole output.
  defined=$(xcrun nm -g "$library" 2> /dev/null | grep -c ' T _GDALAllRegister$' || true)
  if [[ "${defined:-0}" == 0 ]]; then
    fail "$library does not define GDALAllRegister: GDAL was not linked statically.
  Check that $(prefix_of "$target")/lib/libgdal.a exists and that no GDAL_* variable overrides the prefix."
  fi
  # The same for DuckDB and the spatial extension inside it: libduckdb-sys
  # emits a dynamic link request when its variables are wrong, which a static
  # library silently drops.
  for symbol in _duckdb_open_ext __ZN6duckdb16SpatialExtension4LoadERNS_15ExtensionLoaderE; do
    defined=$(xcrun nm -g "$library" 2> /dev/null | grep -c " T $symbol\$" || true)
    if [[ "${defined:-0}" == 0 ]]; then
      fail "$library does not define $symbol: DuckDB with its spatial extension was not linked statically.
  Check $(duckdb_of "$target")/lib/libduckdb_static.a (deps/ios/build-duckdb.sh)."
    fi
  done
  LIBRARIES+=("$library")
  note "  $(du -h "$library" | awk '{print $1}') $library"
done

if [[ "$PACKAGE" == 0 ]]; then
  exit 0
fi

# ---------------------------------------------------------------- bindings
# UniFFI reads the interface from the library's own metadata, which does not
# depend on the platform, so the iOS archive serves; the generator itself is a
# tool for this Mac.
note "generating the Swift bindings from ${LIBRARIES[0]}"
(cd "$ENGINE" && cargo build --locked -p uniffi-bindgen ${JOBS[@]+"${JOBS[@]}"}) >&2
BINDGEN="$ENGINE/target/debug/uniffi-bindgen"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/carto-engine-ios.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

generate() { # library, output directory
  mkdir -p "$2/include"
  (cd "$ENGINE" && "$BINDGEN" generate --library "$1" --language swift --out-dir "$2") >&2
  mv "$2"/*.h "$2/include/"
  mv "$2"/*.modulemap "$2/include/module.modulemap"
}
generate "${LIBRARIES[0]}" "$WORK/ios"

# ---------------------------------------------------------------- the macOS slice
MACOS_LIBRARY=""
if [[ "$MACOS" == 1 ]]; then
  candidates=()
  [[ -n "${CARTO_MACOS_LIB:-}" ]] && candidates+=("$CARTO_MACOS_LIB")
  candidates+=("$PKG/CartoEngineFFI.xcframework/macos-arm64/libcarto_ffi.a")
  if [[ "$PROFILE" == release ]]; then
    candidates+=("$ENGINE/target/release/libcarto_ffi.a" "$ENGINE/target/debug/libcarto_ffi.a")
  else
    candidates+=("$ENGINE/target/debug/libcarto_ffi.a" "$ENGINE/target/release/libcarto_ffi.a")
  fi
  for candidate in "${candidates[@]}"; do
    if [[ -f "$candidate" ]]; then
      MACOS_LIBRARY=$candidate
      break
    fi
  done
  if [[ -n "${CARTO_MACOS_LIB:-}" && "$MACOS_LIBRARY" != "$CARTO_MACOS_LIB" ]]; then
    fail "CARTO_MACOS_LIB=$CARTO_MACOS_LIB does not exist"
  fi
  if [[ -z "$MACOS_LIBRARY" ]]; then
    note "warning: no macOS libcarto_ffi.a found; the XCFramework gets iOS slices only and the Mac app cannot link it. Run scripts/build-engine.sh, then this script again."
  else
    # One set of Swift bindings serves every slice, and UniFFI refuses at run
    # time a library whose interface checksums differ from the bindings'. So
    # the macOS library must describe the same interface as the iOS one.
    generate "$MACOS_LIBRARY" "$WORK/macos"
    if ! diff -rq "$WORK/ios" "$WORK/macos" > /dev/null; then
      fail "the macOS library $MACOS_LIBRARY was built from a different engine interface than the iOS one.
  Rebuild it from this checkout (scripts/build-engine.sh), or pass --no-macos."
    fi
    # The slice goes through a copy: the source may be inside the XCFramework
    # that is about to be replaced.
    mkdir -p "$WORK/macos-slice"
    cp "$MACOS_LIBRARY" "$WORK/macos-slice/libcarto_ffi.a"
    note "macOS slice: $MACOS_LIBRARY"
  fi
fi

# ---------------------------------------------------------------- the XCFramework
ARGUMENTS=()
for library in "${LIBRARIES[@]}"; do
  ARGUMENTS+=(-library "$library" -headers "$WORK/ios/include")
done
if [[ -n "$MACOS_LIBRARY" ]]; then
  ARGUMENTS+=(-library "$WORK/macos-slice/libcarto_ffi.a" -headers "$WORK/ios/include")
fi
xcodebuild -create-xcframework "${ARGUMENTS[@]}" -output "$WORK/CartoEngineFFI.xcframework" > /dev/null

# Install the bindings and the XCFramework together, as scripts/build-engine.sh does.
rm -rf "$PKG/Generated"
mkdir -p "$PKG/Generated" "$PKG/Sources/CartoEngine"
cp -R "$WORK/ios/include" "$PKG/Generated/include"
rm -f "$PKG/Sources/CartoEngine"/*.swift
cp "$WORK/ios"/*.swift "$PKG/Sources/CartoEngine/"
rm -rf "$XCFRAMEWORK"
mkdir -p "$(dirname "$XCFRAMEWORK")"
mv "$WORK/CartoEngineFFI.xcframework" "$XCFRAMEWORK"

slices=$(find "$XCFRAMEWORK" -mindepth 1 -maxdepth 1 -type d -exec basename {} \; | sort | tr '\n' ' ')
echo "engine ($PROFILE; ${slices% }) → $XCFRAMEWORK"
