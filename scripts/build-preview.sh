#!/usr/bin/env bash
# Build the Release app that scripts/package-beta.py packages. No signing account
# is needed here. .github/workflows/release.yml runs the same script.
#
# The native libraries and DuckDB are built first if they are missing
# (deps/native/build.sh macosx, deps/duckdb/build-macos.sh); both are pinned.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
NATIVE_PREFIX="$ROOT/deps/native/out/macosx/prefix"
NOTICE_CACHE="$ROOT/deps/downloads/preview/license-sources"
NOTICE_FETCH=1
while (($#)); do
  case "$1" in
    --notice-cache)
      if (($# < 2)); then echo "Missing value for $1" >&2; exit 2; fi
      NOTICE_CACHE=$2; shift 2 ;;
    --offline-notices) NOTICE_FETCH=0; shift ;;
    *) echo "Usage: $0 [--notice-cache DIR] [--offline-notices]" >&2; exit 2 ;;
  esac
done
cd "$ROOT"
if [[ -n $(git status --porcelain --untracked-files=normal) ]]; then
  echo "Commit the release source before building a distributable app." >&2
  exit 1
fi
if [[ $(uname -m) != arm64 ]]; then
  echo "The app is built on an Apple silicon Mac." >&2
  exit 1
fi
BUILD_COMMIT=$(git rev-parse HEAD)
scripts/check-deployment-target.sh
[[ -f $NATIVE_PREFIX/lib/libgdal.dylib ]] || deps/native/build.sh macosx
deps/duckdb/build-macos.sh env > /dev/null 2>&1 || deps/duckdb/build-macos.sh
python3 scripts/bundle-preview-native.py --audit-prefix > /dev/null
# Both Cargo builds use the audited driver build, including its native
# headers. GDAL_STATIC is presence-based in gdal-sys and carto-data.
export GDAL_HOME="$NATIVE_PREFIX"
export GDAL_INCLUDE_DIR="$NATIVE_PREFIX/include"
export GDAL_LIB_DIR="$NATIVE_PREFIX/lib"
export GDAL_VERSION
GDAL_VERSION=$(PKG_CONFIG_PATH="$NATIVE_PREFIX/lib/pkgconfig" pkg-config --modversion gdal)
export GDAL_DYNAMIC=1
unset GDAL_STATIC
export PKG_CONFIG_PATH="$NATIVE_PREFIX/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
# The prefix names no data directory of its own; the app configures the bundled one.
export GDAL_DATA="$NATIVE_PREFIX/share/gdal" PROJ_DATA="$NATIVE_PREFIX/share/proj"
# DUCKDB_LIB_DIR, DUCKDB_INCLUDE_DIR and DUCKDB_STATIC.
while IFS= read -r assignment; do export "${assignment?}"; done < <(deps/duckdb/build-macos.sh env)
# Link that DuckDB, with spatial compiled in, instead of the bundled one. The
# curated GDAL uses @rpath: preserve existing Cargo flags and add a build rpath
# for UniFFI and the sample generator, without a DYLD environment bypass.
export CARGO_ENCODED_RUSTFLAGS
CARGO_ENCODED_RUSTFLAGS=$(python3 - "$NATIVE_PREFIX" <<'PY'
import os, sys
existing = os.environ.get('CARGO_ENCODED_RUSTFLAGS')
flags = existing.split('\x1f') if existing else os.environ.get('RUSTFLAGS', '').split()
flags.extend(('--cfg', 'carto_duckdb_static'))
for argument in ('-Xlinker', '-rpath', '-Xlinker', sys.argv[1] + '/lib'):
    flags.extend(('-C', 'link-arg=' + argument))
print('\x1f'.join(flags))
PY
)
scripts/build-engine.sh release
python3 scripts/prepare-beta-sample.py --profile release
cd app
xcodegen generate
xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography \
  -configuration Release -destination 'platform=macOS,arch=arm64' \
  -derivedDataPath "$ROOT/app/build" -jobs 4 \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES \
  "LIBRARY_SEARCH_PATHS=\"$NATIVE_PREFIX/lib\" \$(inherited)" \
  "OTHER_LDFLAGS=\$(inherited) -lgeos_c -lgeos -lsqlite3 -lexpat -lz" \
  "LD_RUNPATH_SEARCH_PATHS=\$(inherited) \"$NATIVE_PREFIX/lib\"" build
cd "$ROOT"
NOTICE_ARGS=(--cache "$NOTICE_CACHE" --output deps/downloads/preview/licenses)
if [[ $NOTICE_FETCH == 1 ]]; then NOTICE_ARGS+=(--fetch); fi
python3 scripts/collect-preview-licenses.py "${NOTICE_ARGS[@]}"
python3 - "$ROOT" "$BUILD_COMMIT" "$DUCKDB_LIB_DIR/libduckdb_static.a" <<'PY'
import hashlib, json, pathlib, subprocess, sys
root = pathlib.Path(sys.argv[1])
commit = sys.argv[2]
if subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip() != commit:
    raise SystemExit('Source commit changed during build')
if subprocess.check_output(['git', 'status', '--porcelain', '--untracked-files=normal'], text=True).strip():
    raise SystemExit('Source changed during build')
exe = root / 'app/build/Build/Products/Release/Better Cartography.app/Contents/MacOS/Better Cartography'
manifest = dict(source_commit=commit, configuration='Release', architecture='arm64',
                executable_sha256=hashlib.file_digest(exe.open('rb'), 'sha256').hexdigest())
resolved = root / 'app/BetterCartography.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved'
manifest['swift_packages'] = json.loads(resolved.read_text())['pins']
manifest['cargo_lock_sha256'] = hashlib.sha256((root / 'engine/Cargo.lock').read_bytes()).hexdigest()
duckdb = pathlib.Path(sys.argv[3])
manifest['duckdb'] = dict(version='1.5.6', spatial_revision='04270fe7bb4eb412765cce8afde0276a9d81d3ba',
                          linked_extensions=['core_functions', 'json', 'parquet', 'spatial'],
                          library_sha256=hashlib.file_digest(duckdb.open('rb'), 'sha256').hexdigest())
manifest['xcode'] = subprocess.check_output(['xcodebuild', '-version'], text=True).strip()
manifest['rustc'] = subprocess.check_output(['rustc', '--version'], text=True).strip()
(root / 'app/build/PreviewBuild.json').write_text(json.dumps(manifest, indent=2) + '\n')
PY
echo "Release app built from $BUILD_COMMIT; package with scripts/package-beta.py."
echo "Offline model bundle (#503, Apache-2.0 catalog entries only; needs their verified weights in the"
echo "app's model store): scripts/package-preview.py --model-bundle [--models-source DIR]"
