#!/usr/bin/env bash
# Static DuckDB with the spatial extension linked in, for the engine on iOS (arm64).
#
#   deps/ios/build-duckdb.sh iphonesimulator          # simulator slice, all steps
#   deps/ios/build-duckdb.sh iphoneos                 # device slice, all steps
#   deps/ios/build-duckdb.sh iphonesimulator check    # only the named steps
#   deps/ios/build-duckdb.sh iphonesimulator env      # print what a cargo build needs
#
# Steps, in order: sources build merge check smoke.
#
# Why this exists: an iOS process cannot load an extension file, and the
# `bundled` build of libduckdb-sys compiles only core_functions, json and
# parquet. So the engine links this library on iOS instead
# (engine/crates/carto-data/Cargo.toml, build.rs and src/runtime.rs): DuckDB's
# own CMake build with core_functions, json, parquet and spatial as statically
# linked extensions, which DuckDB loads by itself when a database is created.
#
# The spatial extension is compiled against the GDAL, PROJ and GEOS of the
# native prefix (deps/ios/build-native.sh, run that first), not against the
# private copies vcpkg gives the official extension: one process image holds
# one GDAL and one PROJ, the engine's. deps/ios/patches/duckdb-spatial holds
# the changes that needs, and its README what they change in behaviour.
#
# Output (all gitignored, under deps/ios/out):
#   src/duckdb-<tag>/                     DuckDB at the tag's commit
#   src/duckdb-spatial-<rev>/             the extension at the pinned commit
#   src/duckdb-spatial-<rev>-patched/     an export of it with the patches applied
#   build/<sdk>-arm64/duckdb/             the CMake build tree
#   duckdb/<sdk>-arm64/BUILD-ID           names the directory below
#   duckdb/<sdk>-arm64/<id>/lib/libduckdb_static.a   DuckDB, its generated
#                                         extension loader and the four
#                                         extensions, merged
#   duckdb/<sdk>-arm64/<id>/include/duckdb.h
#   duckdb/<sdk>-arm64/<id>/share/licenses/, BUILD-INFO.txt
#
# <id> is the start of the library's SHA-256. rustc copies a static library
# into the rlib of the crate that names it, and cargo rebuilds libduckdb-sys
# only when DUCKDB_LIB_DIR, DUCKDB_INCLUDE_DIR or DUCKDB_STATIC change, never
# because the file did. With the content in the path, a rebuilt library is a
# new DUCKDB_LIB_DIR and cargo links it; an identical one changes nothing.
#
# scripts/build-engine-ios.sh points libduckdb-sys at it. `env` prints the
# same three variables for a cargo call made by hand.
#
# Environment:
#   NATIVE_JOBS           parallel compile jobs, default 8
#   CARTO_IOS_OUT         output root, default deps/ios/out
#   CARTO_IOS_SIMULATOR   UDID of the simulator the smoke step runs in.
#                         Default: the first booted one; with none booted the
#                         step only links.
#   IOS_DEPLOYMENT_TARGET as for build-native.sh; must match the prefix
#
# SPIKE(ios): before this ships, production needs:
# - The pins below in deps/preview/native-dependencies.json, next to the Mac
#   release's DuckDB extension pins, with this script reading them from there.
# - A decision on the shared PROJ and GDAL: the Mac app's spatial extension
#   uses its own PROJ 9.1.1 and GDAL 3.8.5, this one the engine's (see the
#   patches' README). Either accept the difference or link spatial on the Mac
#   the same way.
# - The upstream project's view of the three patches; 0001 is needed by any
#   build against GDAL 3.13.
set -euo pipefail

usage() {
  sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

SDK_NAME=${1:-}
case "$SDK_NAME" in
  iphonesimulator) PLATFORM_ID=7 ;;
  iphoneos) PLATFORM_ID=2 ;;
  *) usage ;;
esac
shift

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=${CARTO_IOS_OUT:-$HERE/out}
IOS_MIN=${IOS_DEPLOYMENT_TARGET:-26.0}
JOBS=${NATIVE_JOBS:-8}
SLICE="$SDK_NAME-arm64"
SOURCES="$OUT/src"
BUILD="$OUT/build/$SLICE/duckdb"
PREFIX="$OUT/prefix/$SLICE"
STAGE_ROOT="$OUT/duckdb/$SLICE"

# ---------------------------------------------------------------- versions
# DuckDB must be the version libduckdb-sys was generated from: on iOS that
# crate uses its pregenerated bindings with this library (checked below).
DUCKDB_TAG=v1.5.6
DUCKDB_COMMIT=069cc9f9b5be802405797faecc284961b07c70ef
DUCKDB_URL=https://github.com/duckdb/duckdb
# The revision DuckDB v1.5.6 pins for its own spatial builds
# (.github/config/extensions/spatial.cmake in the DuckDB tree, checked below);
# the Mac app's signed extension file is built from the same one.
SPATIAL_COMMIT=04270fe7bb4eb412765cce8afde0276a9d81d3ba
SPATIAL_URL=https://github.com/duckdb/duckdb-spatial
SPATIAL_SHORT=${SPATIAL_COMMIT:0:8}
# What duckdb_extensions() reports, as the official file does.
SPATIAL_VERSION=${SPATIAL_COMMIT:0:7}
# DuckDB names no iOS platform. This only labels the build (PRAGMA platform);
# nothing is ever installed for it.
DUCKDB_PLATFORM=ios_arm64

DUCKDB_SOURCE="$SOURCES/duckdb-$DUCKDB_TAG"
SPATIAL_SOURCE="$SOURCES/duckdb-spatial-$SPATIAL_SHORT"
SPATIAL_PATCHED="$SPATIAL_SOURCE-patched"
PATCHES=("$HERE"/patches/duckdb-spatial/*.patch)
# The archives CMake writes, in the order they are merged.
ARCHIVES=(
  src/libduckdb_static.a
  extension/libduckdb_generated_extension_loader.a
  extension/core_functions/libcore_functions_extension.a
  extension/parquet/libparquet_extension.a
  extension/json/libjson_extension.a
  extension/spatial/libspatial_extension.a
)
TARGETS=(duckdb_static duckdb_generated_extension_loader core_functions_extension
  parquet_extension json_extension spatial_extension)

log() { printf '\n== %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# The directory of the current build: sets STAGE and LIBRARY.
current_stage() {
  local id
  id=$(cat "$STAGE_ROOT/BUILD-ID" 2> /dev/null) || die "no DuckDB build for $SLICE; run deps/ios/build-duckdb.sh $SDK_NAME"
  STAGE="$STAGE_ROOT/$id"
  LIBRARY="$STAGE/lib/libduckdb_static.a"
  [ -f "$LIBRARY" ] || die "$LIBRARY is missing; run deps/ios/build-duckdb.sh $SDK_NAME"
}

if [ "${1:-}" = env ]; then
  current_stage
  printf 'DUCKDB_LIB_DIR=%s\nDUCKDB_INCLUDE_DIR=%s\nDUCKDB_STATIC=1\n' "$STAGE/lib" "$STAGE/include"
  exit 0
fi

case "$OUT" in
  *[[:space:]]*) die "the output path must not contain spaces: $OUT" ;;
esac
[ -f "$PREFIX/lib/libgdal.a" ] || die "no native prefix at $PREFIX; run deps/ios/build-native.sh $SDK_NAME first"

# Nothing from the caller's shell may leak into a cross build.
unset SDKROOT MACOSX_DEPLOYMENT_TARGET IPHONEOS_DEPLOYMENT_TARGET \
  CFLAGS CXXFLAGS CPPFLAGS LDFLAGS CPATH LIBRARY_PATH \
  C_INCLUDE_PATH CPLUS_INCLUDE_PATH CMAKE_PREFIX_PATH PKG_CONFIG_PATH
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"
SDK_PATH=$(xcrun --sdk "$SDK_NAME" --show-sdk-path)
WORK=$(mktemp -d "${TMPDIR:-/tmp}/carto-duckdb.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

check_disk() {
  local free_kib
  free_kib=$(df -k "$OUT" | awk 'NR==2 {print $4}')
  [ "$free_kib" -ge $((25 * 1024 * 1024)) ] ||
    die "less than 25 GiB free on the volume of $OUT; not starting a build"
}

# git_source <directory> <url> <ref to fetch> <commit>: a repository holding
# exactly that commit, unmodified. git verifies the content against the hash.
git_source() {
  local dir=$1 url=$2 ref=$3 commit=$4
  if [ ! -d "$dir/.git" ]; then
    rm -rf "$dir" "$dir.partial"
    mkdir -p "$dir.partial"
    git -C "$dir.partial" init --quiet
    git -C "$dir.partial" fetch --quiet --depth 1 "$url" "$ref" || die "could not fetch $ref from $url"
    git -C "$dir.partial" -c advice.detachedHead=false checkout --quiet FETCH_HEAD
    mv "$dir.partial" "$dir"
  fi
  [ "$(git -C "$dir" rev-parse HEAD)" = "$commit" ] ||
    die "$dir is at $(git -C "$dir" rev-parse HEAD), expected $commit"
  [ -z "$(git -C "$dir" status --porcelain)" ] || die "$dir has local changes; delete it to fetch it again"
}

# ---------------------------------------------------------------- sources
step_sources() {
  log "sources: DuckDB $DUCKDB_TAG, duckdb-spatial $SPATIAL_SHORT"
  local locked expected pinned patch_id
  # libduckdb-sys 1.MMmmpp.x wraps DuckDB M.m.p (1.10506.0 is v1.5.6).
  locked=$(awk '/^name = "libduckdb-sys"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$ROOT/engine/Cargo.lock")
  expected=$(awk -F. '{ printf "1.%d%02d%02d", $1, $2, $3 }' <<< "${DUCKDB_TAG#v}")
  case "$locked" in
    "$expected".*) ;;
    *) die "engine/Cargo.lock has libduckdb-sys $locked, but this script builds DuckDB $DUCKDB_TAG (libduckdb-sys $expected.x). Change DUCKDB_TAG, DUCKDB_COMMIT and SPATIAL_COMMIT together." ;;
  esac

  mkdir -p "$SOURCES"
  git_source "$DUCKDB_SOURCE" "$DUCKDB_URL" "refs/tags/$DUCKDB_TAG" "$DUCKDB_COMMIT"
  pinned=$(sed -n 's/^[[:space:]]*GIT_TAG[[:space:]]*\([0-9a-f]\{40\}\).*/\1/p' \
    "$DUCKDB_SOURCE/.github/config/extensions/spatial.cmake")
  [ "$pinned" = "$SPATIAL_COMMIT" ] ||
    die "DuckDB $DUCKDB_TAG pins duckdb-spatial ${pinned:-?}, this script $SPATIAL_COMMIT"
  git_source "$SPATIAL_SOURCE" "$SPATIAL_URL" "$SPATIAL_COMMIT" "$SPATIAL_COMMIT"

  # The patched tree is an export, rebuilt whenever a patch changes. Its
  # files get new timestamps in no useful order, so the build tree goes too.
  patch_id=$(cat "${PATCHES[@]}" | shasum -a 256 | awk '{print $1}')
  if [ "$(cat "$SPATIAL_PATCHED/.carto-patches" 2>/dev/null)" != "$patch_id" ]; then
    rm -rf "$SPATIAL_PATCHED" "$SPATIAL_PATCHED.partial" "$OUT/build/iphonesimulator-arm64/duckdb" \
      "$OUT/build/iphoneos-arm64/duckdb"
    mkdir -p "$SPATIAL_PATCHED.partial"
    git -C "$SPATIAL_SOURCE" archive --format=tar HEAD | tar -x -C "$SPATIAL_PATCHED.partial"
    local patch
    for patch in "${PATCHES[@]}"; do
      patch -p1 -s -d "$SPATIAL_PATCHED.partial" < "$patch" || die "$patch does not apply"
      printf '  applied %s\n' "${patch##*/}" >&2
    done
    printf '%s\n' "$patch_id" > "$SPATIAL_PATCHED.partial/.carto-patches"
    mv "$SPATIAL_PATCHED.partial" "$SPATIAL_PATCHED"
  fi
}

# ---------------------------------------------------------------- build
step_build() {
  log "build: DuckDB $DUCKDB_TAG with json, parquet, core_functions and spatial ($SLICE)"
  [ -f "$SPATIAL_PATCHED/.carto-patches" ] || die "no patched sources; run the sources step"
  check_disk
  # The compiler, SDK, deployment target, search roots and path mapping of the
  # native prefix, so DuckDB and the libraries it calls are built alike.
  local cross=() argument
  while IFS= read -r argument; do
    cross+=("$argument")
  done < <("$HERE/build-native.sh" "$SDK_NAME" cmake-args)
  # Only the named targets are built. `all` would also link each extension as
  # a loadable dylib, which nothing on iOS can use.
  cmake -S "$DUCKDB_SOURCE" -B "$BUILD" "${cross[@]}" \
    "-DCMAKE_INSTALL_PREFIX=$STAGE_ROOT/unused" \
    "-DOVERRIDE_GIT_DESCRIBE=$DUCKDB_TAG-0-g${DUCKDB_COMMIT:0:10}" \
    "-DDUCKDB_EXPLICIT_PLATFORM=$DUCKDB_PLATFORM" \
    -DBUILD_SHELL=OFF -DBUILD_UNITTESTS=OFF -DBUILD_BENCHMARKS=OFF \
    -DENABLE_SANITIZER=OFF -DENABLE_UBSAN=OFF \
    -DEXTENSION_STATIC_BUILD=ON \
    -DENABLE_EXTENSION_AUTOLOADING=OFF -DENABLE_EXTENSION_AUTOINSTALL=OFF \
    "-DDUCKDB_EXTENSION_CONFIGS=$HERE/duckdb/extension_config.cmake" \
    "-DCARTO_SPATIAL_SOURCE_DIR=$SPATIAL_PATCHED" "-DCARTO_SPATIAL_VERSION=$SPATIAL_VERSION" \
    -DSPATIAL_USE_NETWORK=OFF -DSPATIAL_USE_GEOS=ON -DSPATIAL_EMBED_PROJ_DB=OFF \
    "-DZLIB_INCLUDE_DIR=$SDK_PATH/usr/include" "-DZLIB_LIBRARY=$SDK_PATH/usr/lib/libz.tbd" \
    "-DSQLite3_INCLUDE_DIR=$SDK_PATH/usr/include" "-DSQLite3_LIBRARY=$SDK_PATH/usr/lib/libsqlite3.tbd" \
    "-DEXPAT_INCLUDE_DIR=$SDK_PATH/usr/include" "-DEXPAT_LIBRARY=$SDK_PATH/usr/lib/libexpat.tbd" \
    -Wno-dev > "$BUILD.configure.log" 2>&1 || { tail -n 40 "$BUILD.configure.log" >&2; die "CMake could not configure DuckDB (log: $BUILD.configure.log)"; }
  grep -q "Extensions linked into DuckDB: \[json, spatial, core_functions, parquet\]" "$BUILD.configure.log" ||
    die "DuckDB was not configured with the four linked extensions (log: $BUILD.configure.log)"
  nice -n 10 cmake --build "$BUILD" --parallel "$JOBS" --target "${TARGETS[@]}"
}

# ---------------------------------------------------------------- merge
# libduckdb-sys links one library, `duckdb_static`. DuckDB's own archive of
# that name holds the core and its third-party code; the extensions and the
# loader that registers them are separate archives, merged in here.
step_merge() {
  log "merge: libduckdb_static.a ($SLICE)"
  local archive inputs=() id merged="$WORK/libduckdb_static.a"
  for archive in "${ARCHIVES[@]}"; do
    [ -f "$BUILD/$archive" ] || die "$BUILD/$archive is missing; run the build step"
    inputs+=("$BUILD/$archive")
  done
  # Members of different archives share file names; libtool keeps them all.
  # -D leaves out dates and owners, so equal objects give an equal library.
  xcrun libtool -static -D -no_warning_for_no_symbols -o "$merged" "${inputs[@]}"
  id=$(shasum -a 256 "$merged" | cut -c 1-16)
  STAGE="$STAGE_ROOT/$id"
  LIBRARY="$STAGE/lib/libduckdb_static.a"
  rm -rf "$STAGE_ROOT"
  mkdir -p "$STAGE/lib" "$STAGE/include" "$STAGE/share/licenses/duckdb" "$STAGE/share/licenses/duckdb-spatial"
  mv "$merged" "$LIBRARY"
  printf '%s\n' "$id" > "$STAGE_ROOT/BUILD-ID"
  cp "$DUCKDB_SOURCE/src/include/duckdb.h" "$STAGE/include/"
  cp "$DUCKDB_SOURCE/LICENSE" "$STAGE/share/licenses/duckdb/"
  cp "$SPATIAL_SOURCE/LICENSE" "$STAGE/share/licenses/duckdb-spatial/"
  local third
  for third in shapelib protozero yyjson; do
    find "$SPATIAL_SOURCE/src/third_party/$third" -maxdepth 2 \
      \( -iname 'LICENSE*' -o -iname 'COPYING*' \) -type f \
      -exec sh -c 'cp "$1" "$2/$3-$(basename "$1")"' sh {} "$STAGE/share/licenses/duckdb-spatial" "$third" \;
  done
  {
    printf 'duckdb %s %s\n' "$DUCKDB_TAG" "$DUCKDB_COMMIT"
    printf 'duckdb-spatial %s\n' "$SPATIAL_COMMIT"
    local patch
    for patch in "${PATCHES[@]}"; do
      printf 'patch %s sha256 %s\n' "${patch##*/}" "$(shasum -a 256 "$patch" | awk '{print $1}')"
    done
    printf 'platform %s, sdk %s %s, arm64, minimum iOS %s\n' "$DUCKDB_PLATFORM" "$SDK_NAME" \
      "$(xcrun --sdk "$SDK_NAME" --show-sdk-version)" "$IOS_MIN"
    printf 'linked extensions: core_functions json parquet spatial\n'
    printf 'spatial built against: gdal %s, proj %s, geos %s (%s)\n' \
      "$(pkg-config --modversion gdal)" "$(pkg-config --modversion proj)" \
      "$(pkg-config --modversion geos)" "deps/ios/out/prefix/$SLICE"
    for archive in "${ARCHIVES[@]}"; do
      printf 'archive %s %s bytes\n' "${archive##*/}" "$(stat -f %z "$BUILD/$archive")"
    done
    printf 'archive merged libduckdb_static.a %s bytes\n' "$(stat -f %z "$LIBRARY")"
  } > "$STAGE/BUILD-INFO.txt"
  cat "$STAGE/BUILD-INFO.txt" >&2
}

# ---------------------------------------------------------------- check
# External symbols an archive defines strongly (weak ones are inline C++
# functions every library carries a copy of).
strong_symbols() {
  xcrun nm -gm --defined-only "$1" 2> /dev/null | awk '/ external / && !/weak/ { print $NF }' | sort -u
}

step_check() {
  current_stage
  log "check: $LIBRARY"
  local built defined symbol name work="$WORK/check"
  # Every object records the platform and minimum OS it was compiled for.
  built=$(xcrun otool -l "$LIBRARY" | awk '
    /LC_BUILD_VERSION/ { seen = 1 }
    seen && $1 == "platform" { platform[$2]++ }
    seen && $1 == "minos" { minimum[$2]++; seen = 0 }
    END { for (p in platform) printf "platform=%s ", p; for (m in minimum) printf "minos=%s ", m }')
  [ "$built" = "platform=$PLATFORM_ID minos=$IOS_MIN " ] ||
    die "objects in $LIBRARY are built for '$built', expected platform=$PLATFORM_ID minos=$IOS_MIN"

  mkdir -p "$work"
  xcrun nm -g --defined-only "$LIBRARY" 2> /dev/null | awk 'NF == 3 { print $3 }' | sort -u > "$work/defined"
  # The C API, the generated loader's list, and each linked extension.
  for symbol in _duckdb_open_ext __ZN6duckdb16LinkedExtensionsEv \
    __ZN6duckdb16SpatialExtension4LoadERNS_15ExtensionLoaderE \
    __ZN6duckdb13JsonExtension4LoadERNS_15ExtensionLoaderE \
    __ZN6duckdb16ParquetExtension4LoadERNS_15ExtensionLoaderE \
    __ZN6duckdb22CoreFunctionsExtension4LoadERNS_15ExtensionLoaderE; do
    grep -qx "$symbol" "$work/defined" || die "$LIBRARY does not define $symbol"
  done
  # Built without the embedded proj.db and its SQLite VFS (patch 0002).
  for symbol in _proj_db _proj_db_len _sqlite3_memvfs_init; do
    ! grep -qx "$symbol" "$work/defined" || die "$LIBRARY defines $symbol: spatial was built with its embedded proj.db"
  done
  # The app links this archive next to the prefix's. A symbol both define
  # would bind to whichever the linker meets first.
  strong_symbols "$LIBRARY" > "$work/duckdb"
  for name in gdal proj geos geos_c tiff; do
    strong_symbols "$PREFIX/lib/lib$name.a" > "$work/$name"
    defined=$(comm -12 "$work/duckdb" "$work/$name")
    [ -z "$defined" ] || die "$LIBRARY and lib$name.a both define: $(head -n 5 <<< "$defined" | tr '\n' ' ')"
  done
  printf 'ok: %s objects for platform %s, iOS %s; four extensions linked; no symbol shared with the prefix\n' \
    "$(xcrun ar -t "$LIBRARY" | grep -c '\.o$')" "$PLATFORM_ID" "$IOS_MIN" >&2
}

# ---------------------------------------------------------------- smoke
booted_device() {
  xcrun simctl list devices booted -j | python3 -I -c '
import json, sys
for devices in json.load(sys.stdin)["devices"].values():
    for device in devices:
        if device["state"] == "Booted":
            print(device["udid"])
            sys.exit()'
}

# Link a C program against the merged library and the prefix's static closure
# and, for the simulator, run it. The engine's own probe is
# engine/crates/carto-data/examples/spatial_probe.rs.
step_smoke() {
  current_stage
  log "smoke: link a C program against the library and the prefix ($SLICE)"
  local triple binary="$OUT/build/$SLICE/smoke/duckdb-smoke" device
  case "$SDK_NAME" in
    iphonesimulator) triple="arm64-apple-ios$IOS_MIN-simulator" ;;
    iphoneos) triple="arm64-apple-ios$IOS_MIN" ;;
  esac
  mkdir -p "${binary%/*}"
  # shellcheck disable=SC2046  # pkg-config prints separate arguments
  xcrun --sdk "$SDK_NAME" clang -target "$triple" -std=c11 -Wall -Wextra -Werror -O1 \
    "$HERE/smoke/duckdb-smoke.c" "-I$STAGE/include" "$LIBRARY" \
    $(pkg-config --static --libs gdal geos) \
    -Wl,-no_warn_duplicate_libraries -o "$binary"
  printf 'linked: %s (%s bytes)\n' "$binary" "$(stat -f %z "$binary")" >&2
  xcrun otool -L "$binary" | sed -n '2,$p' >&2
  if [ "$SDK_NAME" = iphoneos ]; then
    printf 'device slice: linked only (nothing runs on a device without signing)\n' >&2
    return
  fi
  device=${CARTO_IOS_SIMULATOR:-$(booted_device)}
  if [ -z "$device" ]; then
    printf 'no booted simulator: linked only. Boot one (xcrun simctl boot <device>) and run the smoke step again.\n' >&2
    return
  fi
  # simctl passes SIMCTL_CHILD_<NAME> to the spawned process as <NAME>.
  SIMCTL_CHILD_PROJ_DATA="$PREFIX/share/proj" SIMCTL_CHILD_GDAL_DATA="$PREFIX/share/gdal" \
    xcrun simctl spawn "$device" "$binary"
}

STEPS=("$@")
[ ${#STEPS[@]} -gt 0 ] || STEPS=(sources build merge check smoke)
for step in "${STEPS[@]}"; do
  case "$step" in
    sources | build | merge | check | smoke) "step_$step" ;;
    *) usage ;;
  esac
done
