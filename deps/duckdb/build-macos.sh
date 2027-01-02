#!/usr/bin/env bash
# Static DuckDB with the spatial extension linked in, for the distributed Mac app.
#
#   deps/native/build.sh macosx       # first: GDAL, PROJ, GEOS and their codecs
#   deps/duckdb/build-macos.sh        # about 10 minutes on an M-series Mac
#   deps/duckdb/build-macos.sh env    # print what a cargo build needs
#
# Why: hardened runtime loads only code signed by Apple or by the app's own
# team. DuckDB's official extension files carry DuckDB's RSA signature after
# the Mach-O, which fails Apple's code validation and cannot be re-signed
# without breaking it (#71, #72). So the distributed app has no extension
# file: DuckDB is built here with core_functions, json, parquet and spatial
# compiled in, and the engine is built with `--cfg carto_duckdb_static`
# (engine/crates/carto-data/Cargo.toml, build.rs and src/runtime.rs).
# Development builds are unchanged and keep using the official files.
#
# spatial is compiled against the GDAL, PROJ and GEOS the app already carries.
# patches/README.md lists the changes that needs.
#
# Output (gitignored): deps/duckdb/out/<id>/{lib/libduckdb_static.a,include,licenses}
# <id> is the start of the library's SHA-256: cargo relinks when the directory
# changes, never because the file behind an unchanged path did.
#
# NATIVE_JOBS sets the number of compile jobs (default 6).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT="$HERE/out"
PREFIX="$ROOT/deps/native/out/macosx/prefix"
MINIMUM=27.0

# DuckDB must be the version libduckdb-sys was generated from, and spatial the
# revision that DuckDB release pins. Both are checked below.
DUCKDB_TAG=v1.5.6
DUCKDB_COMMIT=069cc9f9b5be802405797faecc284961b07c70ef
SPATIAL_COMMIT=04270fe7bb4eb412765cce8afde0276a9d81d3ba

DUCKDB_SOURCE="$OUT/src/duckdb-$DUCKDB_TAG"
SPATIAL_SOURCE="$OUT/src/duckdb-spatial-${SPATIAL_COMMIT:0:8}"
SPATIAL_PATCHED="$SPATIAL_SOURCE-patched"
BUILD="$OUT/build"
PATCHES=("$HERE"/patches/*.patch)
ARCHIVES=(src/libduckdb_static.a
  extension/libduckdb_generated_extension_loader.a
  extension/core_functions/libcore_functions_extension.a
  extension/parquet/libparquet_extension.a
  extension/json/libjson_extension.a
  extension/spatial/libspatial_extension.a)
TARGETS=(duckdb_static duckdb_generated_extension_loader core_functions_extension
  parquet_extension json_extension spatial_extension)

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

if [ "${1:-}" = env ]; then
  id=$(cat "$OUT/BUILD-ID" 2> /dev/null) || die "no DuckDB build; run deps/duckdb/build-macos.sh"
  [ -f "$OUT/$id/lib/libduckdb_static.a" ] || die "$OUT/$id is incomplete; run deps/duckdb/build-macos.sh"
  printf 'DUCKDB_LIB_DIR=%s\nDUCKDB_INCLUDE_DIR=%s\nDUCKDB_STATIC=1\n' "$OUT/$id/lib" "$OUT/$id/include"
  exit 0
fi
[ $# -eq 0 ] || die "usage: $0 [env]"
[ -f "$PREFIX/lib/libgdal.dylib" ] || die "no native prefix; run deps/native/build.sh macosx first"
case "$OUT" in *[[:space:]]*) die "the path must not contain spaces: $OUT" ;; esac

# libduckdb-sys 1.MMmmpp.x wraps DuckDB M.m.p (1.10506.0 is v1.5.6).
locked=$(awk '/^name = "libduckdb-sys"$/ { getline; gsub(/version = |"/, ""); print; exit }' "$ROOT/engine/Cargo.lock")
expected=$(awk -F. '{ printf "1.%d%02d%02d", $1, $2, $3 }' <<< "${DUCKDB_TAG#v}")
case "$locked" in
  "$expected".*) ;;
  *) die "engine/Cargo.lock has libduckdb-sys $locked; this script builds DuckDB $DUCKDB_TAG. Change the three pins together." ;;
esac

# Nothing from the caller's shell or from Homebrew may reach the compile.
unset SDKROOT MACOSX_DEPLOYMENT_TARGET CFLAGS CXXFLAGS CPPFLAGS LDFLAGS CPATH LIBRARY_PATH \
  C_INCLUDE_PATH CPLUS_INCLUDE_PATH CMAKE_PREFIX_PATH PKG_CONFIG_PATH
CMAKE=$(command -v cmake) || die "missing host tool: cmake"
NINJA=$(command -v ninja) || die "missing host tool: ninja"
SDK=$(xcrun --sdk macosx --show-sdk-path)

# A repository holding exactly one commit; git checks content against the hash.
git_source() {
  local dir=$1 url=$2 ref=$3 commit=$4
  if [ ! -d "$dir/.git" ]; then
    rm -rf "$dir.partial"
    mkdir -p "$dir.partial"
    git -C "$dir.partial" init --quiet
    git -C "$dir.partial" fetch --quiet --depth 1 "$url" "$ref" || die "could not fetch $ref from $url"
    git -C "$dir.partial" -c advice.detachedHead=false checkout --quiet FETCH_HEAD
    mv "$dir.partial" "$dir"
  fi
  [ "$(git -C "$dir" rev-parse HEAD)" = "$commit" ] || die "$dir is not at $commit"
  [ -z "$(git -C "$dir" status --porcelain)" ] || die "$dir has local changes; delete it to fetch it again"
}
mkdir -p "$OUT/src"
git_source "$DUCKDB_SOURCE" https://github.com/duckdb/duckdb "refs/tags/$DUCKDB_TAG" "$DUCKDB_COMMIT"
grep -q "$SPATIAL_COMMIT" "$DUCKDB_SOURCE/.github/config/extensions/spatial.cmake" ||
  die "DuckDB $DUCKDB_TAG pins another duckdb-spatial revision"
git_source "$SPATIAL_SOURCE" https://github.com/duckdb/duckdb-spatial "$SPATIAL_COMMIT" "$SPATIAL_COMMIT"

patch_id=$(cat "${PATCHES[@]}" | shasum -a 256 | awk '{print $1}')
if [ "$(cat "$SPATIAL_PATCHED/.carto-patches" 2> /dev/null)" != "$patch_id" ]; then
  rm -rf "$SPATIAL_PATCHED" "$SPATIAL_PATCHED.partial" "$BUILD"
  mkdir -p "$SPATIAL_PATCHED.partial"
  git -C "$SPATIAL_SOURCE" archive --format=tar HEAD | tar -x -C "$SPATIAL_PATCHED.partial"
  for patch in "${PATCHES[@]}"; do
    patch -p1 -s -d "$SPATIAL_PATCHED.partial" < "$patch" || die "$patch does not apply"
  done
  printf '%s\n' "$patch_id" > "$SPATIAL_PATCHED.partial/.carto-patches"
  mv "$SPATIAL_PATCHED.partial" "$SPATIAL_PATCHED"
fi

# Only the named targets: `all` would also link each extension as a loadable file.
"$CMAKE" -G Ninja "-DCMAKE_MAKE_PROGRAM=$NINJA" -S "$DUCKDB_SOURCE" -B "$BUILD" \
  -DCMAKE_BUILD_TYPE=Release "-DCMAKE_OSX_SYSROOT=$SDK" -DCMAKE_OSX_ARCHITECTURES=arm64 \
  "-DCMAKE_OSX_DEPLOYMENT_TARGET=$MINIMUM" -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
  "-DCMAKE_C_FLAGS=-ffile-prefix-map=$ROOT=." "-DCMAKE_CXX_FLAGS=-ffile-prefix-map=$ROOT=." \
  "-DCMAKE_PREFIX_PATH=$PREFIX" "-DCMAKE_IGNORE_PREFIX_PATH=/opt/homebrew;/usr/local" \
  -DCMAKE_FIND_FRAMEWORK=LAST "-DCMAKE_INSTALL_PREFIX=$OUT/unused" \
  "-DOVERRIDE_GIT_DESCRIBE=$DUCKDB_TAG-0-g${DUCKDB_COMMIT:0:10}" -DDUCKDB_EXPLICIT_PLATFORM=osx_arm64 \
  -DBUILD_SHELL=OFF -DBUILD_UNITTESTS=OFF -DBUILD_BENCHMARKS=OFF \
  -DENABLE_SANITIZER=OFF -DENABLE_UBSAN=OFF -DEXTENSION_STATIC_BUILD=ON \
  -DENABLE_EXTENSION_AUTOLOADING=OFF -DENABLE_EXTENSION_AUTOINSTALL=OFF \
  "-DDUCKDB_EXTENSION_CONFIGS=$HERE/extension_config.cmake" \
  "-DCARTO_SPATIAL_SOURCE_DIR=$SPATIAL_PATCHED" "-DCARTO_SPATIAL_VERSION=${SPATIAL_COMMIT:0:7}" \
  -DSPATIAL_USE_NETWORK=OFF -DSPATIAL_USE_GEOS=ON -DSPATIAL_EMBED_PROJ_DB=OFF \
  "-DZLIB_INCLUDE_DIR=$SDK/usr/include" "-DZLIB_LIBRARY=$SDK/usr/lib/libz.tbd" \
  "-DSQLite3_INCLUDE_DIR=$SDK/usr/include" "-DSQLite3_LIBRARY=$SDK/usr/lib/libsqlite3.tbd" \
  "-DEXPAT_INCLUDE_DIR=$SDK/usr/include" "-DEXPAT_LIBRARY=$SDK/usr/lib/libexpat.tbd" \
  -Wno-dev > "$OUT/configure.log" 2>&1 || { tail -n 40 "$OUT/configure.log" >&2; die "CMake could not configure DuckDB"; }
grep -q "Extensions linked into DuckDB: \[json, spatial, core_functions, parquet\]" "$OUT/configure.log" ||
  die "DuckDB was not configured with the four linked extensions (log: $OUT/configure.log)"
nice -n 10 "$CMAKE" --build "$BUILD" --parallel "${NATIVE_JOBS:-6}" --target "${TARGETS[@]}"

# libduckdb-sys links one library, duckdb_static. Members of different archives
# share file names; libtool keeps them all, and -D makes the result repeatable.
merged="$OUT/libduckdb_static.a"
xcrun libtool -static -D -no_warning_for_no_symbols -o "$merged" "${ARCHIVES[@]/#/$BUILD/}"
xcrun nm -g --defined-only "$merged" 2> /dev/null | awk 'NF == 3 { print $3 }' | sort -u > "$OUT/defined"
for symbol in _duckdb_open_ext __ZN6duckdb16LinkedExtensionsEv \
  __ZN6duckdb16SpatialExtension4LoadERNS_15ExtensionLoaderE \
  __ZN6duckdb13JsonExtension4LoadERNS_15ExtensionLoaderE \
  __ZN6duckdb16ParquetExtension4LoadERNS_15ExtensionLoaderE \
  __ZN6duckdb22CoreFunctionsExtension4LoadERNS_15ExtensionLoaderE; do
  grep -qx -- "$symbol" "$OUT/defined" || die "the merged library does not define $symbol"
done
for symbol in _proj_db _sqlite3_memvfs_init _GDALOpenEx _proj_create _GEOSGeom_create_r; do
  ! grep -qx -- "$symbol" "$OUT/defined" || die "the merged library has its own copy of $symbol"
done
# Link every member once, with the libraries carto-data's build.rs names. A
# symbol the shared GDAL or GEOS does not export fails here, not in the app.
xcrun clang++ -dynamiclib -arch arm64 "-mmacosx-version-min=$MINIMUM" "-Wl,-force_load,$merged" \
  "-L$PREFIX/lib" -lgdal -lproj -lgeos_c -lgeos -lsqlite3 -lexpat -lz \
  -o "$OUT/link-check.dylib" || die "the merged library does not link against the native prefix"
rm "$OUT/link-check.dylib"
id=$(shasum -a 256 "$merged" | cut -c 1-16)
stage="$OUT/$id"
mkdir -p "$stage/lib" "$stage/include" "$stage/licenses"
mv "$merged" "$stage/lib/libduckdb_static.a"
cp "$DUCKDB_SOURCE/src/include/duckdb.h" "$stage/include/"
cp "$DUCKDB_SOURCE/LICENSE" "$stage/licenses/duckdb-LICENSE"
cp "$SPATIAL_SOURCE/LICENSE" "$stage/licenses/duckdb-spatial-LICENSE"
printf '%s\n' "$id" > "$OUT/BUILD-ID"
printf 'DuckDB %s with core_functions, json, parquet and spatial: %s\n' "$DUCKDB_TAG" "$stage"
