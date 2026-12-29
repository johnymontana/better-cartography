#!/usr/bin/env bash
# Run after producing the engine bindings and sample as in mac-ui-smoke.yml.
# A new bundle ID prevents state restoration and preferences from an earlier run.
set -euo pipefail
cd "$(dirname "$0")/../app"
umask 077
root=$(mktemp -d /private/tmp/better-cartography-smoke.XXXXXXXX)
evidence="$root/evidence"
mkdir "$evidence"
cp ../testdata/m5.5/editorial.csv "$root/editorial.csv"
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
if (summary.get("result") != "Passed" or summary.get("passedTests") != 24
        or summary.get("failedTests") != 0 or summary.get("skippedTests") != 0):
    sys.exit("Expected exactly 24 passed Mac smoke tests, with no failures or skips")
for name in ("iceland-advice", "catalog-health", "relief-before", "relief-before-metal",
             "join-inspection", "join-review", "district-preview", "district-binding", "visitor-circles", "visitor-size-check",
             "vacancy-classes", "vacancy-grayscale", "vacancy-map-review", "vacancy-map", "vacancy-raw-count-control",
             "hiking-brief", "hiking-sources", "hiking-design", "hiking-map", "hiking-map-metal", "hiking-proof", "hiking-layout", "hiking-pdf-readback",
             "visitor-plan", "visitor-first-proof", "visitor-delivery", "visitor-delivery-proof",
             "welcome", "sample", "sample-metal", "contours", "reopened", "reopened-metal",
             "design-sample", "design-sample-metal", "relief-review", "softened", "softened-metal",
             "geometry-coverage", "geometry-repair", "geometry-preview", "overlay-clip", "overlay-intersect", "overlay-preview",
             "regions-merge", "regions-dissolve", "regions-preview", "buffer-trail", "buffer-trail-preview", "buffer-feet",
             "buffer-feet-preview", "join-within", "join-covered", "join-preview", "measure-trail", "measure-parcel",
             "export", "extract", "extract-rerun", "page-composition", "route-portrait", "route-landscape",
             "page-typography", "page-typography-A", "page-typography-B", "map-typography", "visual-hierarchy", "visual-hierarchy-small",
             "map-type-before-Original", "map-type-before-Grayscale", "map-type-after-Original", "map-type-after-Grayscale",
             "map-symbols", "symbols-key-before", "symbols-key-after", "symbols-key-grayscale", "name-placement", "name-frames", "map-color",
             "color-accessibility", "map-brief"):
    if not (evidence / f"{name}.png").read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Missing or invalid capture: {name}.png")
PY
