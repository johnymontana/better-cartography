#!/usr/bin/env bash
# Run after producing the engine bindings and sample as in mac-ui-smoke.yml.
# A new bundle ID prevents state restoration and preferences from an earlier run.
set -euo pipefail
cd "$(dirname "$0")/../app"
umask 077
root=$(mktemp -d /private/tmp/better-cartography-smoke.XXXXXXXX)
evidence="$root/evidence"
mkdir "$evidence"
cp ../testdata/terrain/generalization/final-export/historical/scale100k-300.png "$root/Relief.png"
echo "Mac smoke evidence: $evidence" | tee "$evidence/smoke.log"
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
  echo "evidence=$evidence" >> "$GITHUB_OUTPUT"
fi

xcodegen generate --spec project-smoke.yml
result="$root/Smoke.xcresult"
export TEST_RUNNER_CARTO_DESIGN_SYSTEM_RENDER_DIR="$evidence"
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
if (summary.get("result") != "Passed" or summary.get("passedTests") != 12
        or summary.get("failedTests") != 0 or summary.get("skippedTests") != 0):
    sys.exit("Expected all twelve Mac smoke tests to pass, with no failures or skips")
screens = ["welcome", "sample", "sample-metal", "contours", "reopened", "reopened-metal", "export",
           "swatches", "freeze-artwork", "proposal-variants", "clipboard-payload"]
for name in ("shapes", "expanded-shape", "rotated-grid", "locator", "proof-plates", "symbols", "clipboard-transfer", "detached-image", "svg-import", "clipboard"):
    screens.extend([name, name + "-metal"])
for name in screens:
    if not (evidence / f"{name}.png").read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Missing or invalid capture: {name}.png")
PY
