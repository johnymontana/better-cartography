#!/usr/bin/env bash
# A small native-only smoke test; no Rust/Xcode rebuild and no GUI launch.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
NATIVE_PREFIX="$ROOT/deps/downloads/preview/install"
PROBE_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/carto-native-preview.XXXXXX")
trap 'rm -rf "$PROBE_ROOT"' EXIT
PROBE_APP="$PROBE_ROOT/Native Probe.app"
mkdir -p "$PROBE_APP/Contents/MacOS"
python3 - "$PROBE_APP" <<'PY'
import pathlib, plistlib, sys
path = pathlib.Path(sys.argv[1]) / "Contents/Info.plist"
path.write_bytes(plistlib.dumps({"CFBundleExecutable": "native-smoke"}))
PY
xcrun clang -arch arm64 -mmacosx-version-min=27.0 -std=c11 -Wall -Wextra -Werror \
  -I"$NATIVE_PREFIX/include" "$ROOT/deps/preview/native-smoke.c" \
  -L"$NATIVE_PREFIX/lib" -lgdal -Wl,-headerpad_max_install_names \
  -o "$PROBE_APP/Contents/MacOS/native-smoke"
cp "$PROBE_APP/Contents/MacOS/native-smoke" "$PROBE_ROOT/unrelocated-probe"
python3 "$ROOT/scripts/bundle-preview-native.py" --prefix "$NATIVE_PREFIX" --app "$PROBE_APP"
for library in "$PROBE_APP/Contents/Frameworks/"*.dylib; do
  codesign --force --sign - "$library"
done
codesign --force --sign - "$PROBE_APP/Contents/MacOS/native-smoke"
"$PROBE_APP/Contents/MacOS/native-smoke" "$PROBE_APP/Contents/Resources"
# The optional arguments are the official spatial and httpfs (#340)
# extensions; copying must leave their own Mach-O/DuckDB signatures unchanged.
# Each has an @rpath identity, not dependency.
if [ "$#" -ge 1 ]; then
  mkdir -p "$PROBE_APP/Contents/Resources/duckdb/v1.5.6/osx_arm64"
  cp "$1" "$PROBE_APP/Contents/Resources/duckdb/v1.5.6/osx_arm64/spatial.duckdb_extension"
fi
if [ "$#" -ge 2 ]; then
  cp "$2" "$PROBE_APP/Contents/Resources/duckdb/v1.5.6/osx_arm64/httpfs.duckdb_extension"
fi
python3 "$ROOT/scripts/bundle-preview-native.py" --app "$PROBE_APP" --verify-only

# A helper hidden in Resources must not bypass dependency auditing.
mkdir -p "$PROBE_APP/Contents/Resources/Hidden.bundle/Contents/MacOS"
cp "$PROBE_ROOT/unrelocated-probe" "$PROBE_APP/Contents/Resources/Hidden.bundle/Contents/MacOS/hidden"
if python3 "$ROOT/scripts/bundle-preview-native.py" --app "$PROBE_APP" --verify-only > "$PROBE_ROOT/negative.log" 2>&1; then
  echo "ERROR: external dependency hidden in a resource bundle was accepted" >&2
  exit 1
fi
cat "$PROBE_ROOT/negative.log"
rm "$PROBE_APP/Contents/Resources/Hidden.bundle/Contents/MacOS/hidden"
ln -s /usr/bin/true "$PROBE_APP/Contents/Resources/external-link"
if python3 "$ROOT/scripts/bundle-preview-native.py" --app "$PROBE_APP" --verify-only > "$PROBE_ROOT/negative.log" 2>&1; then
  echo "ERROR: symlink outside the app was accepted" >&2
  exit 1
fi
cat "$PROBE_ROOT/negative.log"
echo "Hidden Mach-O and escaping symlink rejection PASS"
