#!/usr/bin/env bash
# Cross-compile the native arm64 stack (Xcode, CMake, Ninja, pkg-config, Python 3).
# Run the SDKs serially. Both produce out/GEOS.xcframework, then install
# libraries, .pc files, data and notices in out/<sdk>/prefix. The first run
# downloads the source archives and the pinned Homebrew bottle for proj.db.
#
#   deps/native/build.sh iphonesimulator && deps/native/smoke.sh
#   deps/native/build.sh iphoneos && deps/native/smoke.sh iphoneos  # link only
#
# NATIVE_JOBS sets the CMake job count. No signing identity is required.
set -euo pipefail
exec python3 -I "$(dirname "$0")/build.py" "$@"
