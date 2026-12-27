#!/usr/bin/env bash
# Internal preview only: small shared GDAL, preserving replaceable GEOS.
# All generated outputs stay under the already-ignored deps/downloads directory.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
NATIVE_WORK="$ROOT/deps/downloads/preview"
NATIVE_PREFIX="$NATIVE_WORK/install"
MANIFEST="$ROOT/deps/preview/native-dependencies.json"
mkdir -p "$NATIVE_WORK"

# Refuse a silently changed Homebrew dependency set. The bundle records binary
# hashes too; these pins describe the preview build, not a future brew upgrade.
python3 "$ROOT/scripts/bundle-preview-native.py" --check-dependencies
read -r GDAL_VERSION GDAL_SHA GDAL_URL < <(python3 - "$MANIFEST" <<'PY'
import json, sys
gdal = json.load(open(sys.argv[1]))["gdal"]
print(gdal["version"], gdal["sha256"], gdal["url"])
PY
)
ARCHIVE="$NATIVE_WORK/gdal-$GDAL_VERSION.tar.gz"
if [ ! -f "$ARCHIVE" ]; then
  curl --fail --location --retry 3 --output "$ARCHIVE.partial" "$GDAL_URL"
  mv "$ARCHIVE.partial" "$ARCHIVE"
fi
printf '%s  %s\n' "$GDAL_SHA" "$ARCHIVE" | shasum -a 256 --check
# Ship complete GEOS source for replacement/relinking, and the JPEG source
# archive that contains its IJG notice (omitted from the Homebrew package root).
while read -r SOURCE_URL SOURCE_SHA; do
  NOTICE_ARCHIVE="$NATIVE_WORK/${SOURCE_URL##*/}"
  if [ ! -f "$NOTICE_ARCHIVE" ]; then
    curl --fail --location --retry 3 --output "$NOTICE_ARCHIVE.partial" "$SOURCE_URL"
    mv "$NOTICE_ARCHIVE.partial" "$NOTICE_ARCHIVE"
  fi
  printf '%s  %s\n' "$SOURCE_SHA" "$NOTICE_ARCHIVE" | shasum -a 256 --check
done < <(python3 - "$MANIFEST" <<'PY'
import json, sys
for dependency in json.load(open(sys.argv[1]))["homebrew"].values():
    if "source_url" in dependency:
        print(dependency["source_url"], dependency["source_sha256"])
PY
)
SOURCE="$NATIVE_WORK/gdal-$GDAL_VERSION"
if [ ! -d "$SOURCE" ]; then tar -xzf "$ARCHIVE" -C "$NATIVE_WORK"; fi
SDK=$(xcrun --sdk macosx --show-sdk-path)

# Autodiscovery is deliberately off: ordinary Homebrew GDAL pulls GPL Poppler
# and x265 among many unrelated drivers. System curl uses the macOS trust store.
cmake -S "$SOURCE" -B "$NATIVE_WORK/build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$NATIVE_PREFIX" \
  -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=27.0 \
  -DCMAKE_OSX_SYSROOT="$SDK" -DCMAKE_SHARED_LINKER_FLAGS=-Wl,-headerpad_max_install_names \
  -DCMAKE_INSTALL_RPATH='@loader_path' -DBUILD_SHARED_LIBS=ON \
  -DBUILD_APPS=OFF -DBUILD_TESTING=OFF -DBUILD_PYTHON_BINDINGS=OFF \
  -DBUILD_JAVA_BINDINGS=OFF -DBUILD_CSHARP_BINDINGS=OFF \
  -DGDAL_BUILD_OPTIONAL_DRIVERS=OFF -DOGR_BUILD_OPTIONAL_DRIVERS=OFF \
  -DGDAL_USE_EXTERNAL_LIBS=OFF \
  -DGDAL_USE_GEOTIFF_INTERNAL=ON -DGDAL_USE_JSONC_INTERNAL=ON \
  -DGDAL_USE_ZLIB=ON -DZLIB_INCLUDE_DIR="$SDK/usr/include" -DZLIB_LIBRARY_RELEASE="$SDK/usr/lib/libz.tbd" \
  -DGDAL_USE_CURL=ON -DCURL_INCLUDE_DIR="$SDK/usr/include" -DCURL_LIBRARY_RELEASE="$SDK/usr/lib/libcurl.tbd" \
  -DGDAL_USE_SQLITE3=ON -DSQLite3_INCLUDE_DIR="$SDK/usr/include" -DSQLite3_LIBRARY="$SDK/usr/lib/libsqlite3.tbd" \
  -DGDAL_USE_GEOS=ON -DGEOS_DIR=/opt/homebrew/opt/geos/lib/cmake/GEOS \
  -DPROJ_DIR=/opt/homebrew/opt/proj/lib/cmake/proj \
  -DGDAL_USE_TIFF=ON -DGDAL_USE_TIFF_INTERNAL=OFF -DTIFF_INCLUDE_DIR=/opt/homebrew/opt/libtiff/include -DTIFF_LIBRARY_RELEASE=/opt/homebrew/opt/libtiff/lib/libtiff.dylib \
  -DGDAL_USE_JPEG=ON -DGDAL_USE_JPEG_INTERNAL=OFF -DJPEG_INCLUDE_DIR=/opt/homebrew/opt/jpeg-turbo/include -DJPEG_LIBRARY_RELEASE=/opt/homebrew/opt/jpeg-turbo/lib/libjpeg.dylib \
  -DGDAL_USE_PNG=ON -DGDAL_USE_PNG_INTERNAL=OFF -DPNG_PNG_INCLUDE_DIR=/opt/homebrew/opt/libpng/include -DPNG_LIBRARY_RELEASE=/opt/homebrew/opt/libpng/lib/libpng.dylib \
  -DGDAL_USE_WEBP=ON -DWEBP_INCLUDE_DIR=/opt/homebrew/opt/webp/include -DWEBP_LIBRARY=/opt/homebrew/opt/webp/lib/libwebp.dylib \
  -DGDAL_USE_ZSTD=ON -Dzstd_DIR=/opt/homebrew/opt/zstd/lib/cmake/zstd \
  -DGDAL_ENABLE_DRIVER_GTIFF=ON -DGDAL_ENABLE_DRIVER_VRT=ON \
  -DGDAL_ENABLE_DRIVER_PNG=ON -DGDAL_ENABLE_DRIVER_JPEG=ON \
  -DGDAL_ENABLE_DRIVER_WEBP=ON -DGDAL_ENABLE_DRIVER_WMS=ON \
  -DGDAL_ENABLE_DRIVER_HTTP=ON -DGDAL_ENABLE_DRIVER_RAW=ON \
  -DOGR_ENABLE_DRIVER_GEOJSON=ON -DOGR_ENABLE_DRIVER_SHAPE=ON \
  -DOGR_ENABLE_DRIVER_SQLITE=ON -DOGR_ENABLE_DRIVER_GPKG=ON \
  -DOGR_ENABLE_DRIVER_CSV=ON -DOGR_ENABLE_DRIVER_OPENFILEGDB=ON
cmake --build "$NATIVE_WORK/build" --parallel "${NATIVE_JOBS:-4}"
cmake --install "$NATIVE_WORK/build"
cp "$SOURCE/LICENSE.TXT" "$NATIVE_PREFIX/LICENSE.TXT"
python3 "$ROOT/scripts/bundle-preview-native.py" --prefix "$NATIVE_PREFIX" --audit-prefix
echo "Preview native prefix: $NATIVE_PREFIX"
