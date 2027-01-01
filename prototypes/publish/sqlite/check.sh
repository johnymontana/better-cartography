#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
mode=${1:-host}
export CARGO_TARGET_DIR="$PWD/target/$mode"
export MACOSX_DEPLOYMENT_TARGET=27.0 PROJ_NETWORK=OFF
target=$(rustc -vV | awk '$1=="host:" { print $2 }')

case "$mode" in
  host) ;;
  ios)
    target=aarch64-apple-ios-sim
    export IPHONEOS_DEPLOYMENT_TARGET=27.0
    SDKROOT=$(xcrun --sdk iphonesimulator --show-sdk-path)
    export SDKROOT SQLITE3_LIB_DIR="$SDKROOT/usr/lib" SQLITE3_NO_PKG_CONFIG=1
    test -f "$SQLITE3_LIB_DIR/libsqlite3.tbd"
    echo "Link only: $SDKROOT"
    ;;
  static-control)
    prefix=$(brew --prefix sqlite)
    export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
    # A mixed .dylib/.a search path lets ld select the dynamic library.
    archives="$CARGO_TARGET_DIR/archives"
    mkdir -p "$archives"
    for name in proj sqlite3; do
      ln -sf "$(pkg-config --variable=libdir "$name")/lib$name.a" "$archives/"
    done
    export S4_STATIC_CONTROL=1 SQLITE3_STATIC=1 SQLITE3_LIB_DIR="$archives" SQLITE3_NO_PKG_CONFIG=1
    echo "Static PROJ and SQLite control only (no GDAL)"
    ;;
  release)
    : "${GDAL_HOME:?Set GDAL_HOME to the arm64-osx-release prefix}"
    for archive in gdal proj sqlite3; do test -f "$GDAL_HOME/lib/lib$archive.a"; done
    # Only the measured vcpkg archives. Work around gdal.pc treating framework
    # flags as library names and listing SDK stubs pkg-config-rs cannot parse.
    pc="$CARGO_TARGET_DIR/pc"
    mkdir -p "$pc"
    sed -E -e "s|^prefix=.*|prefix=$GDAL_HOME|" \
      -e 's/"-l-framework ([A-Za-z]+)"/-framework \1/g' \
      -e 's@[^ ]*/lib(m|iconv|charset)\.tbd@-l\1@g' \
      "$GDAL_HOME/lib/pkgconfig/gdal.pc" > "$pc/gdal.pc"
    export PKG_CONFIG_LIBDIR="$GDAL_HOME/lib/pkgconfig:$GDAL_HOME/share/pkgconfig"
    export GDAL_STATIC=1 PKG_CONFIG_PATH="$pc:$PKG_CONFIG_LIBDIR"
    export PROJ_DATA="$GDAL_HOME/share/proj" GDAL_DATA="$GDAL_HOME/share/gdal"
    export SQLITE3_STATIC=1 SQLITE3_LIB_DIR="$GDAL_HOME/lib"
    unset SQLITE3_NO_PKG_CONFIG
    ;;
  *) echo "Usage: $0 host|ios|static-control|release" >&2; exit 2 ;;
esac
if [[ $mode != ios ]]; then
  echo "pkg-config: PROJ=$(pkg-config --modversion proj) SQLite=$(pkg-config --modversion sqlite3)"
  if [[ $(uname) == Darwin && $mode == host ]]; then
    for library in gdal proj; do
      otool -L "$(pkg-config --variable=libdir "$library")/lib$library.dylib" | grep sqlite
    done
  fi
fi

for binding in hand rusqlite; do
  echo "$mode / $binding"
  features=""
  if [[ $binding == rusqlite ]]; then features=rusqlite; fi
  nice -n 10 cargo build --release --locked --target "$target" --features "$features"
  bin="$CARGO_TARGET_DIR/$target/release/sqlite-link"
  if [[ $mode != ios ]]; then "$bin"; fi
  if [[ $(uname) == Darwin ]]; then
    dependencies=$(otool -L "$bin")
    if grep -E 'lib(sqlite3|proj|gdal)' <<<"$dependencies"; then
      if [[ $mode == static-control || $mode == release ]]; then
        echo 'Unexpected shared dependency in static link' >&2
        exit 1
      fi
    fi
    if [[ $mode == ios ]]; then xcrun vtool -show-build "$bin" | grep -E 'platform|minos|sdk'; fi
  else
    ldd "$bin" | grep -E 'lib(sqlite3|proj|gdal)'
  fi
  nm -g "$bin" | awk -v mode="$mode" '
    $NF ~ /^_?sqlite3_/ {
      if ($(NF-1) == "U") ++imports
      else { ++defined; if (++seen[$NF] > 1) ++repeats }
    }
    END {
      printf "nm: sqlite3_* imports=%d definitions=%d duplicate_definitions=%d\n", imports, defined, repeats
      if (repeats || (mode == "release" || mode == "static-control" ? !defined || imports : !imports || defined)) exit 1
    }'
done
