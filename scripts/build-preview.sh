#!/usr/bin/env bash
# Build the internal preview locally; no hosted Actions or signing account needed.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
NATIVE_PREFIX=""
NOTICE_CACHE="$ROOT/deps/downloads/preview/license-sources"
NOTICE_FETCH=1
while (($#)); do
  case "$1" in
    --native-prefix|--notice-cache)
      if (($# < 2)); then echo "Missing value for $1" >&2; exit 2; fi
      if [[ $1 == --native-prefix ]]; then NATIVE_PREFIX=$2; else NOTICE_CACHE=$2; fi
      shift 2 ;;
    --offline-notices) NOTICE_FETCH=0; shift ;;
    *) echo "Usage: $0 [--native-prefix DIR] [--notice-cache DIR] [--offline-notices]" >&2; exit 2 ;;
  esac
done
cd "$ROOT"
if [[ -n $(git status --porcelain --untracked-files=normal) ]]; then
  echo "Commit the release source before building its distributable preview." >&2
  exit 1
fi
if [[ $(uname -m) != arm64 ]]; then
  echo "The preview is built on an Apple silicon Mac." >&2
  exit 1
fi
BUILD_COMMIT=$(git rev-parse HEAD)
scripts/check-deployment-target.sh
if [[ -n $NATIVE_PREFIX ]]; then
  python3 scripts/bundle-preview-native.py --check-dependencies
  python3 scripts/bundle-preview-native.py --prefix "$NATIVE_PREFIX" --audit-prefix
else
  deps/build-preview-native.sh
  NATIVE_PREFIX="$ROOT/deps/downloads/preview/install"
fi
# Both Cargo builds use the audited driver build, including their native
# headers. GDAL_STATIC is presence-based in gdal-sys and carto-data.
NATIVE_PREFIX=$(cd "$NATIVE_PREFIX" && pwd -P)
export GDAL_HOME="$NATIVE_PREFIX"
export GDAL_INCLUDE_DIR="$NATIVE_PREFIX/include"
export GDAL_LIB_DIR="$NATIVE_PREFIX/lib"
export GDAL_VERSION
GDAL_VERSION=$("$NATIVE_PREFIX/bin/gdal-config" --version)
export GDAL_DYNAMIC=1
unset GDAL_STATIC
export PKG_CONFIG_PATH="$NATIVE_PREFIX/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
# The curated GDAL uses @rpath. Preserve existing Cargo flags and add a build
# rpath for UniFFI and the sample generator, without a DYLD environment bypass.
export CARGO_ENCODED_RUSTFLAGS
CARGO_ENCODED_RUSTFLAGS=$(python3 - "$NATIVE_PREFIX" <<'PY'
import os, sys
existing = os.environ.get('CARGO_ENCODED_RUSTFLAGS')
flags = existing.split('\x1f') if existing else os.environ.get('RUSTFLAGS', '').split()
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
  "LD_RUNPATH_SEARCH_PATHS=\$(inherited) \"$NATIVE_PREFIX/lib\"" build
cd "$ROOT"
NOTICE_ARGS=(--cache "$NOTICE_CACHE" --output deps/downloads/preview/licenses)
if [[ $NOTICE_FETCH == 1 ]]; then NOTICE_ARGS+=(--fetch); fi
python3 scripts/collect-preview-licenses.py "${NOTICE_ARGS[@]}"
python3 - "$ROOT" "$BUILD_COMMIT" <<'PY'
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
manifest['xcode'] = subprocess.check_output(['xcodebuild', '-version'], text=True).strip()
manifest['rustc'] = subprocess.check_output(['rustc', '--version'], text=True).strip()
(root / 'app/build/PreviewBuild.json').write_text(json.dumps(manifest, indent=2) + '\n')
PY
echo "Release app built from $BUILD_COMMIT; package with scripts/package-preview.py."
echo "Offline model bundle (#503, Apache-2.0 catalog entries only; needs their verified weights in the"
echo "app's model store): scripts/package-preview.py --model-bundle [--models-source DIR]"
