#!/usr/bin/env bash
# Build the internal preview locally; no hosted Actions or signing account needed.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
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
deps/build-preview-native.sh
scripts/build-engine.sh release
cd app
xcodegen generate
xcodebuild -project BetterCartography.xcodeproj -scheme BetterCartography \
  -configuration Release -destination 'platform=macOS,arch=arm64' \
  -derivedDataPath "$ROOT/app/build" -jobs 4 \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES build
cd "$ROOT"
python3 scripts/collect-preview-licenses.py --fetch --output deps/downloads/preview/licenses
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
