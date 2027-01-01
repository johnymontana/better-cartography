#!/usr/bin/env bash
# Static GDAL, PROJ, GEOS and libtiff for the engine on iOS (arm64).
#
#   deps/ios/build-native.sh iphonesimulator             # simulator slice, all steps
#   deps/ios/build-native.sh iphoneos                    # device slice, all steps
#   deps/ios/build-native.sh iphonesimulator gdal check  # only the named steps
#   deps/ios/build-native.sh iphonesimulator cmake-args  # print the cross arguments
#
# Steps, in dependency order: tiff proj geos gdal pc notices check.
# A finished library step leaves a stamp and is skipped on the next run;
# name the step, or set CARTO_IOS_REBUILD=1, to run it again.
#
# Output (all gitignored, under deps/ios/out):
#   downloads/            verified source archives
#   src/<name>-<version>/ one directory per extracted archive, shared by both slices
#   build/<sdk>-arm64/    CMake build trees
#   prefix/<sdk>-arm64/   lib/, include/, share/{gdal,proj,licenses},
#                         lib/pkgconfig, lib/cmake
#
# A cross build of the engine finds the prefix with:
#   PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_LIBDIR=<prefix>/lib/pkgconfig
#   GDAL_HOME=<prefix> GDAL_STATIC=1
# deps/ios/smoke-native.sh links and runs a probe against it.
#
# Environment:
#   IOS_DEPLOYMENT_TARGET   default 26.0
#   NATIVE_JOBS             parallel compile jobs, default 8
#   CARTO_IOS_OUT           output root, default deps/ios/out
#   CARTO_IOS_PROJ_DB       a proj.db to ship instead of the one this build
#                           generates; "built" keeps the generated file. See
#                           the SPIKE(ios) note at install_proj_db.
#   CARTO_IOS_GDAL_EXTRA    extra CMake arguments for GDAL (for example
#                           "-DOGR_ENABLE_DRIVER_DXF=ON")
#
# SPIKE(ios): this recipe proves the engine's native stack builds and runs on
# iOS. Before it ships, production needs:
# - PROJ at the release pin 9.8.1 (deps/preview/native-dependencies.json), and
#   the proj.db that build generates, identical to the Mac release's.
# - A decision on GEOS: ADR 0007 links LGPL GEOS dynamically. This spike links
#   it statically; iOS would need an embedded framework to keep the ADR.
# - The codecs the Mac build has and this one leaves out: WebP (driver and
#   TIFF codec), zstd, and JPEG inside TIFF. They need libwebp, zstd and
#   libjpeg-turbo built for iOS.
# - The network drivers (WMS, HTTP, /vsicurl): the iOS SDK has no libcurl.
# - Recorded SHA-256 pins for PROJ and libtiff in the dependency manifest.
#   The two below are in this script only.
set -euo pipefail

usage() {
  sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

SDK_NAME=${1:-}
case "$SDK_NAME" in
  iphonesimulator) PLATFORM_ID=7; PLATFORM_NAME=IOSSIMULATOR ;;
  iphoneos) PLATFORM_ID=2; PLATFORM_NAME=IOS ;;
  *) usage ;;
esac
shift

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
MANIFEST="$ROOT/deps/preview/native-dependencies.json"
OUT=${CARTO_IOS_OUT:-$HERE/out}
ARCH=arm64
IOS_MIN=${IOS_DEPLOYMENT_TARGET:-26.0}
JOBS=${NATIVE_JOBS:-8}
SLICE="$SDK_NAME-$ARCH"
DOWNLOADS="$OUT/downloads"
SOURCES="$OUT/src"
BUILD="$OUT/build/$SLICE"
PREFIX="$OUT/prefix/$SLICE"
# The libraries compile this path in as their default data directory. It must
# not exist: an app sets GDAL_DATA and the PROJ search path to its bundle, and
# a simulator process could otherwise read this Mac's files and hide a missing
# resource. Files are installed to PREFIX with `cmake --install --prefix`.
NEUTRAL_PREFIX=/carto-ios-native
case "$OUT" in
  *[[:space:]]*) printf 'error: the output path must not contain spaces: %s\n' "$OUT" >&2; exit 1 ;;
esac

# Nothing from the caller's shell may leak into a cross build.
unset SDKROOT MACOSX_DEPLOYMENT_TARGET IPHONEOS_DEPLOYMENT_TARGET \
  CFLAGS CXXFLAGS CPPFLAGS LDFLAGS CPATH LIBRARY_PATH \
  C_INCLUDE_PATH CPLUS_INCLUDE_PATH CMAKE_PREFIX_PATH PKG_CONFIG_PATH
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"

SDK_PATH=$(xcrun --sdk "$SDK_NAME" --show-sdk-path)
SDK_VERSION=$(xcrun --sdk "$SDK_NAME" --show-sdk-version)

# ---------------------------------------------------------------- versions
# GDAL and GEOS follow the release manifest, including its SHA-256 pins.
read -r GDAL_VERSION GDAL_SHA GDAL_URL GEOS_VERSION GEOS_SHA GEOS_URL < <(python3 -I - "$MANIFEST" <<'PY'
import json, sys
manifest = json.load(open(sys.argv[1]))
gdal, geos = manifest["gdal"], manifest["homebrew"]["geos"]
print(gdal["version"], gdal["sha256"], gdal["url"],
      geos["version"], geos["source_sha256"], geos["source_url"])
PY
)
# SPIKE(ios): 9.9.0 is this Mac's Homebrew PROJ. The bundled Tetons sample
# records that version and its proj.db hash, and the engine refuses a terrain
# layer on any mismatch (carto-data terrain/projection.rs). The release pin
# is 9.8.1. The hash is the one Homebrew's proj 9.9.0 formula records.
PROJ_VERSION=${CARTO_IOS_PROJ_VERSION:-9.9.0}
PROJ_SHA=${CARTO_IOS_PROJ_SHA256:-791a0610547eeabb17006cfd49cdbd2034f3240f47ed5e88a1031811f4e2bcf3}
PROJ_URL="https://download.osgeo.org/proj/proj-$PROJ_VERSION.tar.gz"
# The manifest pins Homebrew libtiff 4.7.1_1 without a source hash. This one
# was recorded from download.osgeo.org on 2026-12-31.
TIFF_VERSION=4.7.1
TIFF_SHA=f698d94f3103da8ca7438d84e0344e453fe0ba3b7486e04c5bf7a9a3fabe9b69
TIFF_URL="https://download.osgeo.org/libtiff/tiff-$TIFF_VERSION.tar.gz"

# ---------------------------------------------------------------- cross arguments
# __FILE__ and friends would otherwise carry this checkout's absolute path
# into the archives and from there into the app binary.
PATH_MAP="-ffile-prefix-map=$SOURCES=src -ffile-prefix-map=$BUILD=build"
CMAKE_CROSS=(
  -G Ninja
  -DCMAKE_BUILD_TYPE=Release
  -DCMAKE_SYSTEM_NAME=iOS
  -DCMAKE_SYSTEM_PROCESSOR=arm64
  "-DCMAKE_OSX_SYSROOT=$SDK_NAME"
  "-DCMAKE_OSX_ARCHITECTURES=$ARCH"
  "-DCMAKE_OSX_DEPLOYMENT_TARGET=$IOS_MIN"
  "-DCMAKE_INSTALL_PREFIX=$NEUTRAL_PREFIX"
  -DCMAKE_INSTALL_LIBDIR=lib
  -DBUILD_SHARED_LIBS=OFF
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON
  "-DCMAKE_C_FLAGS=$PATH_MAP"
  "-DCMAKE_CXX_FLAGS=$PATH_MAP"
  # Search only this prefix and the SDK. CMake's default search path on an
  # Apple silicon host includes /opt/homebrew, whose libraries are macOS ones.
  "-DCMAKE_FIND_ROOT_PATH=$PREFIX;$SDK_PATH"
  "-DCMAKE_PREFIX_PATH=$PREFIX"
  -DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER
  -DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY
  -DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY
  -DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY
  -DCMAKE_FIND_FRAMEWORK=NEVER
)
SDK_ZLIB=("-DZLIB_INCLUDE_DIR=$SDK_PATH/usr/include" "-DZLIB_LIBRARY=$SDK_PATH/usr/lib/libz.tbd")
SDK_SQLITE=("-DSQLite3_INCLUDE_DIR=$SDK_PATH/usr/include" "-DSQLite3_LIBRARY=$SDK_PATH/usr/lib/libsqlite3.tbd")

log() { printf '\n== %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

check_disk() {
  local free_kib
  free_kib=$(df -k "$OUT" | awk 'NR==2 {print $4}')
  [ "$free_kib" -ge $((25 * 1024 * 1024)) ] ||
    die "less than 25 GiB free on the volume of $OUT; not starting a build"
}

# fetch, unpack and source_of run inside command substitutions, where bash
# clears `set -e`, so each failure is handled explicitly.

# fetch <url> <sha256>: download once, verify every time, print the archive path.
fetch() {
  local url=$1 sha=$2 archive="$DOWNLOADS/${1##*/}"
  mkdir -p "$DOWNLOADS"
  if [ ! -f "$archive" ]; then
    curl --fail --location --silent --show-error --retry 3 --proto '=https' \
      --output "$archive.partial" "$url" || die "could not download $url"
    mv "$archive.partial" "$archive"
  fi
  printf '%s  %s\n' "$sha" "$archive" | shasum -a 256 --check --status ||
    die "SHA-256 mismatch for $archive (expected $sha)"
  printf '%s\n' "$archive"
}

# unpack <archive> <name>: each archive gets its own directory under src/.
unpack() {
  local archive=$1 dir="$SOURCES/$2"
  if [ ! -d "$dir" ]; then
    rm -rf "$dir.partial"
    mkdir -p "$dir.partial"
    tar -xf "$archive" -C "$dir.partial" --strip-components=1 || die "could not unpack $archive"
    mv "$dir.partial" "$dir"
  fi
  printf '%s\n' "$dir"
}

# source_of <name-version> <url> <sha256>: the verified, unpacked source tree.
source_of() {
  local archive
  archive=$(fetch "$2" "$3") || return 1
  unpack "$archive" "$1"
}

installed() { [ -f "$BUILD/$1/.installed" ]; }

# configure_build_install <name> <source dir> <cmake arguments...>
configure_build_install() {
  local name=$1 source=$2
  shift 2
  check_disk
  rm -f "$BUILD/$name/.installed"
  cmake -S "$source" -B "$BUILD/$name" "${CMAKE_CROSS[@]}" "$@"
  nice -n 10 cmake --build "$BUILD/$name" --parallel "$JOBS"
  cmake --install "$BUILD/$name" --prefix "$PREFIX" >"$BUILD/$name/install.log"
}

# geos-config and gdal-config report the neutral configure prefix, and a
# cross build must not run them anyway. pkg-config is the supported lookup.
drop_config_script() {
  rm -f "$PREFIX/bin/$1"
  rmdir "$PREFIX/bin" 2>/dev/null || true
}

# The installers' own .pc files name the configure prefix and packages that
# have no .pc file on iOS (zlib, sqlite3). These replacements are relocatable
# and carry the whole static closure: Libs.private for SDK libraries,
# Requires.private for the libraries in this prefix.
write_pc() {
  local file="$PREFIX/lib/pkgconfig/$1.pc"
  mkdir -p "$PREFIX/lib/pkgconfig"
  # shellcheck disable=SC2016  # pkg-config expands these variables, not the shell
  {
    printf 'prefix=${pcfiledir}/../..\n'
    printf 'exec_prefix=${prefix}\nlibdir=${prefix}/lib\nincludedir=${prefix}/include\n'
    printf 'datarootdir=${prefix}/share\n'
    cat
  } >"$file"
}

# ---------------------------------------------------------------- libtiff
# Deflate and LZW are all the engine writes (COMPRESS=DEFLATE/LZW/NONE) and
# all PROJ's grids use. See the SPIKE(ios) list above for the other codecs.
step_tiff() {
  log "libtiff $TIFF_VERSION ($SLICE)"
  local source config="$PREFIX/lib/cmake/tiff/TiffConfig.cmake"
  source=$(source_of "tiff-$TIFF_VERSION" "$TIFF_URL" "$TIFF_SHA")
  configure_build_install tiff "$source" "${SDK_ZLIB[@]}" \
    -Dtiff-tools=OFF -Dtiff-tests=OFF -Dtiff-contrib=OFF -Dtiff-docs=OFF \
    -Dtiff-cxx=OFF -Dtiff-opengl=OFF -Dzlib=ON -Dpixarlog=ON \
    -Dlibdeflate=OFF -Djpeg=OFF -Dold-jpeg=OFF -Djbig=OFF -Dlerc=OFF \
    -Dlzma=OFF -Dzstd=OFF -Dwebp=OFF \
    -DCMAKE_DISABLE_FIND_PACKAGE_Deflate=ON -DCMAKE_DISABLE_FIND_PACKAGE_JPEG=ON \
    -DCMAKE_DISABLE_FIND_PACKAGE_JBIG=ON -DCMAKE_DISABLE_FIND_PACKAGE_LERC=ON \
    -DCMAKE_DISABLE_FIND_PACKAGE_liblzma=ON -DCMAKE_DISABLE_FIND_PACKAGE_ZSTD=ON \
    -DCMAKE_DISABLE_FIND_PACKAGE_WebP=ON -DCMAKE_DISABLE_FIND_PACKAGE_OpenGL=ON
  # The static TIFF::tiff target links ZLIB::ZLIB and CMath::CMath, but
  # libtiff's package file leaves finding them as a TODO, so a consumer
  # (PROJ, GDAL, DuckDB spatial) fails at generate time without this.
  {
    printf '# Added by deps/ios/build-native.sh: the dependencies of the static library.\n'
    printf 'include(CMakeFindDependencyMacro)\nfind_dependency(ZLIB)\n'
    printf 'if(NOT TARGET CMath::CMath)\n  add_library(CMath::CMath INTERFACE IMPORTED) # libm is in libSystem\nendif()\n'
    cat "$config"
  } >"$config.new"
  mv "$config.new" "$config"
  pc_tiff
  touch "$BUILD/tiff/.installed"
}

pc_tiff() {
  write_pc libtiff-4 <<EOF

Name: libtiff
Description: Tag Image File Format (TIFF) library, static for iOS
Version: $TIFF_VERSION
Libs: -L\${libdir} -ltiff
Libs.private: -lz
Cflags: -I\${includedir}
EOF
}

# ---------------------------------------------------------------- PROJ
step_proj() {
  log "PROJ $PROJ_VERSION ($SLICE)"
  local source
  source=$(source_of "proj-$PROJ_VERSION" "$PROJ_URL" "$PROJ_SHA")
  # proj.db stays a file: the engine requires proj/proj.db on disk and hashes
  # it (carto-data runtime.rs, terrain/projection.rs). No curl: the engine
  # turns PROJ's network off, and the iOS SDK has no libcurl. The host's
  # sqlite3 generates proj.db; the library links the SDK's.
  configure_build_install proj "$source" "${SDK_SQLITE[@]}" "${SDK_ZLIB[@]}" \
    "-DTiff_DIR=$PREFIX/lib/cmake/tiff" \
    -DEXE_SQLITE3=/usr/bin/sqlite3 \
    -DBUILD_APPS=OFF -DBUILD_TESTING=OFF -DBUILD_EXAMPLES=OFF \
    -DENABLE_CURL=OFF -DENABLE_TIFF=ON \
    -DEMBED_RESOURCE_FILES=OFF -DUSE_ONLY_EMBEDDED_RESOURCE_FILES=OFF \
    -DEMBED_PROJ_DATA_PATH=OFF -DNLOHMANN_JSON_ORIGIN=internal
  install_proj_db
  pc_proj
  touch "$BUILD/proj/.installed"
}

pc_proj() {
  write_pc proj <<EOF
datadir=\${datarootdir}/proj

Name: PROJ
Description: Coordinate transformation software library, static for iOS
Version: $PROJ_VERSION
Requires.private: libtiff-4
Libs: -L\${libdir} -lproj
Libs.private: -lsqlite3 -lc++
Cflags: -I\${includedir}
EOF
}

sha256_of() { shasum -a 256 "$1" | awk '{print $1}'; }
proj_db_metadata() { /usr/bin/sqlite3 "$1" "SELECT value FROM metadata WHERE key = '$2'"; }

# SPIKE(ios): the shipped proj.db is by default this Mac's Homebrew copy, so
# that the sample prepared on this Mac opens: the engine compares the
# database's SHA-256 with the one a terrain layer recorded. A production
# build ships the proj.db of its own pinned PROJ build, the same bytes on
# every platform, and never reads a Homebrew path.
install_proj_db() {
  local built="$BUILD/proj/data/proj.db" shipped="$PREFIX/share/proj/proj.db"
  local source=${CARTO_IOS_PROJ_DB:-/opt/homebrew/share/proj/proj.db}
  [ -f "$built" ] || die "PROJ did not generate $built"
  mkdir -p "$PREFIX/share/proj"
  cp "$built" "$BUILD/proj/proj.db.built"
  if [ "$source" = built ] || [ ! -f "$source" ]; then
    cp "$built" "$shipped"
    printf 'built\n' >"$BUILD/proj/proj.db.origin"
    return
  fi
  # Only a database of the same PROJ release and layout may replace ours.
  local key
  for key in PROJ.VERSION DATABASE.LAYOUT.VERSION.MAJOR DATABASE.LAYOUT.VERSION.MINOR; do
    [ "$(proj_db_metadata "$source" "$key")" = "$(proj_db_metadata "$built" "$key")" ] ||
      die "$source differs from the built proj.db in $key; set CARTO_IOS_PROJ_DB=built"
  done
  rm -f "$shipped"
  cp "$source" "$shipped"
  chmod 644 "$shipped"
  printf '%s\n' "$source" >"$BUILD/proj/proj.db.origin"
}

# ---------------------------------------------------------------- GEOS
step_geos() {
  log "GEOS $GEOS_VERSION ($SLICE)"
  local source
  source=$(source_of "geos-$GEOS_VERSION" "$GEOS_URL" "$GEOS_SHA")
  configure_build_install geos "$source" \
    -DBUILD_TESTING=OFF -DBUILD_DOCUMENTATION=OFF -DBUILD_GEOSOP=OFF \
    -DBUILD_BENCHMARKS=OFF
  drop_config_script geos-config
  pc_geos
  touch "$BUILD/geos/.installed"
}

pc_geos() {
  write_pc geos <<EOF

Name: GEOS
Description: Geometry Engine, Open Source - C API, static for iOS
Version: $GEOS_VERSION
Libs: -L\${libdir} -lgeos_c
Libs.private: -lgeos -lc++
Cflags: -I\${includedir}
EOF
}

# ---------------------------------------------------------------- GDAL
# The driver set is what the engine names, not what GDAL can build:
# - raster: GTiff and COG, VRT, MEM (always built), PNG and JPEG (placed and
#   map images, tiles), and the raw formats the Mac preview recipe includes.
# - vector: GeoJSON, Shapefile, GPKG (with SQLite), CSV and OpenFileGDB
#   (carto-data local/vector.rs, delivery/output.rs), plus GPX, GML and
#   FlatGeobuf, which the Mac reads through DuckDB spatial's own GDAL
#   (ST_Read, gml.rs). On iOS spatial is linked against this GDAL.
# KML is left out on purpose: the engine parses it itself and refuses it to
# generic drivers (carto-data vector.rs guard_kml).
step_gdal() {
  log "GDAL $GDAL_VERSION ($SLICE)"
  local source extra=()
  source=$(source_of "gdal-$GDAL_VERSION" "$GDAL_URL" "$GDAL_SHA")
  # shellcheck disable=SC2206
  [ -z "${CARTO_IOS_GDAL_EXTRA:-}" ] || extra=($CARTO_IOS_GDAL_EXTRA)
  # GDAL looks for a Python interpreter even with the bindings off, and
  # CMake 4 refuses that search in a cross build (policy CMP0190).
  configure_build_install gdal "$source" \
    -DBUILD_APPS=OFF -DBUILD_TESTING=OFF -DBUILD_DOCS=OFF \
    -DBUILD_PYTHON_BINDINGS=OFF -DBUILD_JAVA_BINDINGS=OFF -DBUILD_CSHARP_BINDINGS=OFF \
    -DCMAKE_DISABLE_FIND_PACKAGE_Python=ON \
    -DGDAL_BUILD_OPTIONAL_DRIVERS=OFF -DOGR_BUILD_OPTIONAL_DRIVERS=OFF \
    -DGDAL_USE_EXTERNAL_LIBS=OFF -DGDAL_USE_INTERNAL_LIBS=OFF \
    -DGDAL_USE_GEOTIFF_INTERNAL=ON -DGDAL_USE_JSONC_INTERNAL=ON \
    -DGDAL_USE_JPEG_INTERNAL=ON -DGDAL_USE_JPEG12_INTERNAL=OFF -DGDAL_USE_PNG_INTERNAL=ON \
    -DGDAL_USE_ZLIB=ON -DGDAL_USE_ZLIB_INTERNAL=OFF \
    "-DZLIB_INCLUDE_DIR=$SDK_PATH/usr/include" "-DZLIB_LIBRARY_RELEASE=$SDK_PATH/usr/lib/libz.tbd" \
    -DGDAL_USE_SQLITE3=ON "${SDK_SQLITE[@]}" \
    -DGDAL_USE_EXPAT=ON "-DEXPAT_INCLUDE_DIR=$SDK_PATH/usr/include" "-DEXPAT_LIBRARY=$SDK_PATH/usr/lib/libexpat.tbd" \
    -DGDAL_USE_LIBXML2=ON "-DLIBXML2_INCLUDE_DIR=$SDK_PATH/usr/include/libxml2" "-DLIBXML2_LIBRARY=$SDK_PATH/usr/lib/libxml2.tbd" \
    -DGDAL_USE_ICONV=ON "-DIconv_INCLUDE_DIR=$SDK_PATH/usr/include" "-DIconv_LIBRARY=$SDK_PATH/usr/lib/libiconv.tbd" \
    -DGDAL_USE_CURL=OFF \
    -DGDAL_USE_GEOS=ON "-DGEOS_DIR=$PREFIX/lib/cmake/GEOS" \
    "-DPROJ_DIR=$PREFIX/lib/cmake/proj" \
    -DGDAL_USE_TIFF=ON -DGDAL_USE_TIFF_INTERNAL=OFF "-DTiff_DIR=$PREFIX/lib/cmake/tiff" \
    -DGDAL_ENABLE_DRIVER_GTIFF=ON -DGDAL_ENABLE_DRIVER_VRT=ON \
    -DGDAL_ENABLE_DRIVER_PNG=ON -DGDAL_ENABLE_DRIVER_JPEG=ON \
    -DGDAL_ENABLE_DRIVER_RAW=ON \
    -DOGR_ENABLE_DRIVER_GEOJSON=ON -DOGR_ENABLE_DRIVER_SHAPE=ON \
    -DOGR_ENABLE_DRIVER_SQLITE=ON -DOGR_ENABLE_DRIVER_GPKG=ON \
    -DOGR_ENABLE_DRIVER_CSV=ON -DOGR_ENABLE_DRIVER_OPENFILEGDB=ON \
    -DOGR_ENABLE_DRIVER_GPX=ON -DOGR_ENABLE_DRIVER_GML=ON \
    -DOGR_ENABLE_DRIVER_FLATGEOBUF=ON \
    ${extra[@]+"${extra[@]}"}
  [ -f "$PREFIX/share/gdal/gdalvrt.xsd" ] || die "share/gdal/gdalvrt.xsd was not installed"
  drop_config_script gdal-config
  pc_gdal
  touch "$BUILD/gdal/.installed"
}

pc_gdal() {
  write_pc gdal <<EOF
datadir=\${datarootdir}/gdal

Name: libgdal
Description: Geospatial Data Abstraction Library, static for iOS
Version: $GDAL_VERSION
Requires.private: proj geos libtiff-4
Libs: -L\${libdir} -lgdal
Libs.private: -lsqlite3 -lexpat -lxml2 -liconv -lz -lc++
Cflags: -I\${includedir}
EOF
}

# Rewrite the .pc file of every library that is installed.
step_pc() {
  log "pkg-config files ($SLICE)"
  local name
  for name in tiff proj geos gdal; do
    if installed "$name"; then "pc_$name"; fi
  done
  ls "$PREFIX/lib/pkgconfig"
}

# ---------------------------------------------------------------- notices
# Each installed library's licence text, for the app's notices. The shell
# completions, man pages and documents belong to command-line tools this
# recipe does not build.
step_notices() {
  log "licence files ($SLICE)"
  local row name
  for row in "tiff tiff-$TIFF_VERSION/LICENSE.md" "proj proj-$PROJ_VERSION/COPYING" \
    "geos geos-$GEOS_VERSION/COPYING" "gdal gdal-$GDAL_VERSION/LICENSE.TXT"; do
    name=${row%% *}
    installed "$name" || continue
    mkdir -p "$PREFIX/share/licenses/$name"
    cp "$SOURCES/${row#* }" "$PREFIX/share/licenses/$name/"
  done
  rm -rf "$PREFIX/share/bash-completion" "$PREFIX/share/man" "$PREFIX/share/doc"
  ls "$PREFIX/share/licenses"
}

# ---------------------------------------------------------------- check
# Every archive member must be arm64 for this platform and deployment target,
# and the archives must not carry this machine's paths.
step_check() {
  log "archive check ($SLICE)"
  local archive builds failed=0
  for archive in "$PREFIX"/lib/*.a; do
    builds=$(otool -l "$archive" | awk '
      /LC_BUILD_VERSION/ { wanted = 1 }
      wanted && $1 == "platform" { platform = $2 }
      wanted && $1 == "minos" { print platform, $2; wanted = 0 }' | sort -u | tr '\n' ';')
    printf '%-14s %12s bytes  archs=%s  platform,minos=%s\n' "${archive##*/}" \
      "$(stat -f %z "$archive")" "$(lipo -archs "$archive")" "$builds"
    [ "$(lipo -archs "$archive")" = "$ARCH" ] || failed=1
    [ "$builds" = "$PLATFORM_ID $IOS_MIN;" ] || failed=1
    # grep -c reads to the end: with pipefail, grep -q would end the pipe
    # early and turn a match into a failure status.
    if [ "$(strings -a "$archive" | grep -c -e "$HOME" -e /opt/homebrew || true)" != 0 ]; then
      printf '  carries a path of this machine\n'
      failed=1
    fi
  done
  [ "$failed" = 0 ] || die "an archive is not $ARCH $PLATFORM_NAME $IOS_MIN, or carries a local path"
  local package
  for package in libtiff-4 proj geos gdal; do
    printf '%-10s %-8s %s\n' "$package" \
      "$(PKG_CONFIG_ALLOW_CROSS=1 pkg-config --modversion "$package")" \
      "$(PKG_CONFIG_ALLOW_CROSS=1 pkg-config --static --libs "$package")"
  done
  write_build_info
  printf 'prefix: %s (%s)\n' "$PREFIX" "$(du -sh "$PREFIX" | awk '{print $1}')"
}

write_build_info() {
  local built="$BUILD/proj/proj.db.built" shipped="$PREFIX/share/proj/proj.db"
  mkdir -p "$PREFIX/share/carto-native"
  python3 -I - "$PREFIX/share/carto-native/build-info.json" <<PY
import json, sys
json.dump({
    "sdk": "$SDK_NAME", "sdk_version": "$SDK_VERSION", "arch": "$ARCH",
    "platform": "$PLATFORM_NAME", "deployment_target": "$IOS_MIN",
    "sources": {
        "gdal": {"version": "$GDAL_VERSION", "url": "$GDAL_URL", "sha256": "$GDAL_SHA"},
        "proj": {"version": "$PROJ_VERSION", "url": "$PROJ_URL", "sha256": "$PROJ_SHA"},
        "geos": {"version": "$GEOS_VERSION", "url": "$GEOS_URL", "sha256": "$GEOS_SHA"},
        "libtiff": {"version": "$TIFF_VERSION", "url": "$TIFF_URL", "sha256": "$TIFF_SHA"},
    },
    "proj_db": {
        "shipped_sha256": "$(sha256_of "$shipped")",
        "shipped_from": "$(cat "$BUILD/proj/proj.db.origin")",
        "built_sha256": "$(sha256_of "$built")",
    },
}, open(sys.argv[1], "w"), indent=2)
PY
}

# ---------------------------------------------------------------- main
if [ "${1:-}" = cmake-args ]; then
  # For other cross builds against this prefix (one argument per line), with
  # the real prefix as the install destination.
  for argument in "${CMAKE_CROSS[@]}"; do
    case "$argument" in
      -DCMAKE_INSTALL_PREFIX=*) printf -- '-DCMAKE_INSTALL_PREFIX=%s\n' "$PREFIX" ;;
      *) printf '%s\n' "$argument" ;;
    esac
  done
  exit 0
fi

EXPLICIT=1
if [ $# -eq 0 ]; then
  EXPLICIT=0
  set -- tiff proj geos gdal pc notices check
fi
mkdir -p "$DOWNLOADS" "$SOURCES" "$BUILD" "$PREFIX"
for step in "$@"; do
  case "$step" in
    tiff|proj|geos|gdal)
      if [ "$EXPLICIT" = 0 ] && [ -z "${CARTO_IOS_REBUILD:-}" ] && installed "$step"; then
        log "$step: already installed for $SLICE"
      else
        "step_$step"
      fi ;;
    pc|notices|check) "step_$step" ;;
    *) die "unknown step: $step" ;;
  esac
done
