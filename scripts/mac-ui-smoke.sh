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

# The optional local Geofabrik copy stays outside the evidence directory.
# Bound the copy even if the input grows. The host checks the release digest.
cp ../testdata/osm/border-v1.osm.pbf "$root/border-v1.osm.pbf"
if [[ -n "${CARTO_SMOKE_OSM_PBF:-}" ]]; then
  [[ -f "$CARTO_SMOKE_OSM_PBF" ]] || { echo "Expected a local Liechtenstein PBF."; exit 1; }
  head -c 3255784 < "$CARTO_SMOKE_OSM_PBF" > "$root/liechtenstein-260101.osm.pbf"
fi

python3 ../scripts/catalog/add_source_fixture.py "$root/ogc-address" &
source_fixture_pid=$!
trap 'kill "$source_fixture_pid" 2>/dev/null || true' EXIT
# Seed one public, immutable source without accessing any user cache.
name=ne_110m_rivers_lake_centerlines.geojson
fixture="../testdata/natural-earth-examples/$name"
digest=$(shasum -a 256 "$fixture" | cut -d' ' -f1)
grep -Fxq "$digest  $name" ../testdata/natural-earth.sha256
mkdir -p "$root/source-test/natural-earth-cache-v1"
cp "$fixture" "$root/source-test/natural-earth-cache-v1/$digest"

cp ../testdata/overture-district.json "$root/overture-district.json"
xcodegen generate --spec project-smoke.yml
# Serve only the pinned fixture pack, slowly enough to stop between ranges.
python3 ../scripts/catalog-fixture-serve.py --port 0 --port-file "$root/fixture-port" --rate 180 >"$root/fixture.log" 2>&1 &
fixture_pid=$!
trap 'kill "$source_fixture_pid" "$fixture_pid" 2>/dev/null || true; wait "$source_fixture_pid" "$fixture_pid" 2>/dev/null || true' EXIT
for _ in {1..100}; do
  [[ -s "$root/fixture-port" ]] && break
  sleep 0.1
done
[[ -s "$root/fixture-port" ]] || { echo "Loopback fixture failed to start."; exit 1; }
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
if (summary.get("result") != "Passed" or summary.get("passedTests") != 7
        or summary.get("failedTests") != 0 or summary.get("skippedTests") != 0):
    sys.exit("Expected exactly seven passed Mac smoke tests, with no failures or skips")
captures = ["welcome", "sample", "sample-metal", "catalog-connections", "catalog-overture", "overture-district", "overture-subset", "catalog-hiking-review", "catalog-hiking-offline", "contours", "reopened", "reopened-metal",
             "export", "extract", "extract-rerun", "catalog-health", "catalog-osm", "catalog-osm-add", "catalog-search", "catalog-library", "catalog-intake-cancel", "catalog-intake", "catalog-transfer",
             "natural-earth-scales", "natural-earth-inset", "natural-earth-offline", "natural-earth-rivers", "map-brief",
             "visitor-plan", "visitor-plan-needs-elevation",
             "workflow-catalog", "workflow-review", "workflow-continued", "iceland-advice",
             "projection-skill", "projection-paraphrase", "direct-hide-lakes", "catalog-3dep-surveys", "catalog-3dep-review"]
if (evidence.parent / "liechtenstein-260101.osm.pbf").exists():
    captures.append("catalog-osm-pinned-add")
for name in captures:
    if not (evidence / f"{name}.png").read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Missing or invalid capture: {name}.png")
PY
