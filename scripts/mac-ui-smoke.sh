#!/usr/bin/env bash
# Run after producing the engine bindings and sample as in mac-ui-smoke.yml.
# A new bundle ID prevents state restoration and preferences from an earlier run.
set -euo pipefail
cd "$(dirname "$0")/../app"
umask 077
root=$(mktemp -d /private/tmp/better-cartography-smoke.XXXXXXXX)
evidence="$root/evidence"
mkdir "$evidence"
echo "Mac smoke evidence: $evidence" | tee "$evidence/smoke.log"
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
  echo "evidence=$evidence" >> "$GITHUB_OUTPUT"
fi

xcodegen generate --spec project-smoke.yml
result="$root/Smoke.xcresult"
xcodebuild test -project BetterCartographySmoke.xcodeproj -scheme MacSmoke \
  -configuration Debug -destination 'platform=macOS' -derivedDataPath build \
  -resultBundlePath "$result" -parallel-testing-enabled NO \
  -test-timeouts-enabled YES -default-test-execution-time-allowance 1500 \
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES \
  CARTO_SMOKE_ROOT="$root" CARTO_SMOKE_ID="$(uuidgen)" || status=$?

# A build error, crash before launch, skipped test, empty test plan, or missing
# capture must not look green. Do not publish the bundle, package or QA stores.
if [[ ! -d "$result" ]]; then
  echo 'Xcode did not produce a result bundle.' | tee -a "$evidence/smoke.log"
  exit 1
fi
xcrun xcresulttool get test-results summary --path "$result" > "$evidence/summary.json"
if [[ ${status:-0} -ne 0 ]]; then
  echo "xcodebuild failed ($status)." | tee -a "$evidence/smoke.log"
  exit "$status"
fi
# Check the native exports independently of the app's DuckDB/GDAL stack.
python3 ../testdata/intake/check_delivery.py "$root" | tee -a "$evidence/smoke.log"
python3 - "$evidence" <<'PY'
import json
from pathlib import Path
import sys
import xml.etree.ElementTree as ET

evidence = Path(sys.argv[1])
# Terrain tiles also have clipping paths. Verify actual vector geometry
# inside a named sample layer, separately from an embedded relief raster.
def visible_art(node, layer=None):
    tag = node.tag.rsplit("}", 1)[-1]
    if tag in {"defs", "clipPath", "mask", "pattern"}:
        return
    layer = node.get("data-layer", layer)
    if tag == "path" and node.get("d") and layer in {"Lakes", "Rivers"}:
        yield "vector"
    if tag == "image" and any(v.startswith("data:image/png;base64,iVBORw0KGgo") for v in node.attrib.values()):
        yield "relief"
    for child in node:
        yield from visible_art(child, layer)

svg = ET.parse(evidence.parent / "Smoketest.svg").getroot()
if set(visible_art(svg)) != {"relief", "vector"}:
    sys.exit("Expected embedded terrain and Lakes or Rivers vector geometry in the exported SVG")
print("Verified embedded terrain PNG and named vector-layer paths in the SVG.")

summary = json.loads((evidence / "summary.json").read_text())
if (summary.get("result") != "Passed" or summary.get("passedTests") != 7
        or summary.get("failedTests") != 0 or summary.get("skippedTests") != 0):
    sys.exit("Expected exactly seven passed Mac smoke tests, with no failures or skips")
core = ["welcome", "sample", "sample-metal", "contours", "reopened", "reopened-metal",
        "export", "extract", "extract-rerun"]
milestone = [
    "433-local-data", "434-workbook", "434-join", "435-tracks", "435-export",
    "436-kmz", "436-refresh", "437-filegdb", "438-geometry", "438-revision",
    "439-breaks", "440-magnitude", "441-preset", "442-geometry",
    "442-repair", "443-vector", "444-measurement", "444-buffer", "445-location",
    "446-local-copy", "447-shared-edge", "448-overview", "448-protected",
    "449-shields", "449-shields-metal",
    "450-raster", "451-samples", "452-geopackage", "452-geojson", "452-csv", "453-profile",
]
captures = {}
for name in core + milestone:
    file = evidence / f"{name}.png"
    if not file.is_file() or not file.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Missing or invalid capture: {file.name}")
    if name in milestone:
        captures.setdefault(name.split("-")[0], []).append(file.name)
with (evidence / "smoke.log").open("a", encoding="utf-8") as report:
    for issue, files in sorted(captures.items()):
        print(f"#{issue}  {'  '.join(files)}", file=report)
print(f"Verified {len(milestone)} native captures for {len(captures)} M5.5 issues.")
PY
