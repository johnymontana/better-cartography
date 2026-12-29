#!/usr/bin/env bash
# App-hosted Studio journeys, separate from the MacSmoke release checks.
set -euo pipefail
cd "$(dirname "$0")/../app"
umask 077
root=$(mktemp -d /private/tmp/cartography-studio.XXXXXXXX)
echo "Studio evidence: $root"
xcodegen generate --spec project-smoke.yml
xcodebuild test -project BetterCartographySmoke.xcodeproj -scheme StudioSmoke \
  -configuration Debug -destination 'platform=macOS' -derivedDataPath build \
  -resultBundlePath "$root/Studio.xcresult" -parallel-testing-enabled NO \
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES \
  CARTO_SMOKE_ROOT="$root" CARTO_SMOKE_ID="$(uuidgen)"
xcrun xcresulttool get test-results summary --path "$root/Studio.xcresult" > "$root/summary.json"
python3 - "$root" <<'PY'
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
summary = json.loads((root / "summary.json").read_text())
if (summary["result"] != "Passed" or summary["passedTests"] < 1
        or summary["failedTests"] or summary["skippedTests"]):
    sys.exit("Studio checks did not pass")
for size in (800, 1100, 1280):
    path = root / f"studio-draft-{size}.png"
    if not path.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Invalid screenshot {path}")
PY
