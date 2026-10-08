#!/usr/bin/env bash
# Build static GDAL/PROJ/GEOS (and their dependencies) with vcpkg for release packaging.
# Development builds use Homebrew instead; see README.md.
#
# Output: deps/vcpkg_installed/arm64-osx-release/{lib,include}
# Point the Rust build at it with:
#   export GDAL_HOME="$PWD/deps/vcpkg_installed/arm64-osx-release"
#   export GDAL_STATIC=1
#   export PKG_CONFIG_PATH="$GDAL_HOME/lib/pkgconfig"
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"

if [ ! -d vcpkg ]; then
  git clone --depth 1 https://github.com/microsoft/vcpkg.git vcpkg
fi
if [ ! -x vcpkg/vcpkg ]; then
  ./vcpkg/bootstrap-vcpkg.sh -disableMetrics
fi

export VCPKG_DISABLE_METRICS=1
./vcpkg/vcpkg install \
  --triplet arm64-osx-release \
  --overlay-triplets="$HERE/triplets" \
  --x-install-root="$HERE/vcpkg_installed"

echo "done: $HERE/vcpkg_installed/arm64-osx-release"
