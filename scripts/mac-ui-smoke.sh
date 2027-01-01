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
cp -R ../testdata/gazetteer "$root/gazetteer"
cp ../testdata/firms/delivery.json "$root/firms-delivery.json"
echo "Mac smoke evidence: $evidence" | tee "$evidence/smoke.log"
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
  echo "evidence=$evidence" >> "$GITHUB_OUTPUT"
fi

# Synthetic WorldCover v200 sample, centred at (-105, 40) on the 1/12000° grid.
python3 - "$root/synthetic-v200.tif" <<'PY'
from pathlib import Path
import runpy
import sys

fixtures = runpy.run_path("../scripts/catalog-fixtures.py")
for name, data in fixtures["regional_smoke_grids"]().items():
    (Path(sys.argv[1]).parent / name).write_bytes(data)
tiff = fixtures["tiff"]
geokeys = [1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326]
step = 1 / 12000
codes = ([10] * 6 + [30] * 6) * 6 + ([50] * 6 + [80] * 6) * 6
chip = tiff(12, 12, codes, [step, step, 0], [0, 0, 0, -105 - 6 * step, 40 + 6 * step, 0],
            geokeys, None, nodata=0, sample_format=1, bits=16)
Path(sys.argv[1]).write_bytes(chip)
PY

# Only the public metadata for the recorded Boulder item enters the app.
python3 - "$root/landsat-review.json" <<'PY'
import json
from pathlib import Path
import sys

item = json.loads(Path("../testdata/landsat/boulder.json").read_text())
properties = item["properties"]
if item["collection"] != "landsat-c2-l2" or not all(
    asset.get("storage:requester_pays") is True and asset["href"].startswith("s3://usgs-landsat/")
    for asset in item["assets"].values()
):
    sys.exit("Expected a recorded Requester Pays scene")
west, south, east, north = item["bbox"]
if not (west <= -105.3 < -105.28 <= east and south <= 40 < 40.02 <= north):
    sys.exit("Expected Boulder inside the scene bounds")
candidate = {
    "item_id": item["id"], "collection": item["collection"], "datetime": properties["datetime"],
    "cloud_cover": properties["eo:cloud_cover"], "covers_area": True, "epsg": properties["proj:epsg"],
    "landsat": {"platform": properties["platform"], "level": properties["landsat:correction"],
                "processed": properties["landsat:product_generated"],
                "product_id": item["assets"]["red"]["href"].split("/")[-2],
                "footprint": item["geometry"]["coordinates"][0]},
}
Path(sys.argv[1]).write_text(json.dumps({
    "dataset_id": "stac.landsat-c2-l2-4f81f7d4", "requests": 0, "candidates": [candidate],
}))
PY

cp ../testdata/overture-district.json "$root/overture-district.json"
# Seed one public, immutable source without accessing any user cache.
name=ne_110m_rivers_lake_centerlines.geojson
fixture="../testdata/natural-earth-examples/$name"
digest=$(shasum -a 256 "$fixture" | cut -d' ' -f1)
grep -Fxq "$digest  $name" ../testdata/natural-earth.sha256
mkdir -p "$root/source-test/natural-earth-cache-v1"
cp "$fixture" "$root/source-test/natural-earth-cache-v1/$digest"
cp ../testdata/catalog-directory/public-catalog-v1.json "$root/source-test/"

# The optional local Geofabrik copy stays outside the evidence directory.
# Bound the copy even if the input grows. The host checks the release digest.
cp ../testdata/osm/border-v1.osm.pbf "$root/border-v1.osm.pbf"
if [[ -n "${CARTO_SMOKE_OSM_PBF:-}" ]]; then
  [[ -f "$CARTO_SMOKE_OSM_PBF" ]] || { echo "Expected a local Liechtenstein PBF."; exit 1; }
  head -c 3255784 < "$CARTO_SMOKE_OSM_PBF" > "$root/liechtenstein-260101.osm.pbf"
fi

xcodegen generate --spec project-smoke.yml
# Finish fallible setup before starting any background listeners.
../testdata/fetch.sh --census
python3 ../scripts/catalog/add_source_fixture.py "$root/ogc-address" >"$root/ogc.log" 2>&1 &
source_server_pid=$!
# The connected imagery test stops its own listener before reopening.
python3 ../scripts/catalog/connected_stac_smoke.py "$root" >"$root/stac.log" 2>&1 &
stac_pid=$!
# Serve only the pinned fixture pack, slowly enough to stop between ranges.
python3 ../scripts/catalog-fixture-serve.py --gbopen --census --water --refresh --swiss --port 0 --port-file "$root/fixture-port" --rate 180 >"$root/fixture.log" 2>&1 &
fixture_pid=$!
stop_catalog_fixtures() {
  if [[ -n "${stac_pid:-}" ]]; then
    kill "$stac_pid" 2>/dev/null || true
    wait "$stac_pid" 2>/dev/null || true
  fi
  if [[ -n "${source_server_pid:-}" ]]; then
    kill "$source_server_pid" 2>/dev/null || true
    wait "$source_server_pid" 2>/dev/null || true
  fi
  if [[ -n "${fixture_pid:-}" ]]; then
    kill "$fixture_pid" 2>/dev/null || true
    wait "$fixture_pid" 2>/dev/null || true
  fi
}
trap stop_catalog_fixtures EXIT
# Keep the private fixture log out of CI. Report only a bounded startup
# phase, a known exception type and the child status, never a traceback.
fixture_failed() {
  local phase cause
  phase=$(sed -E -n 's/^fixture-start: (verify census|bind loopback|publish port)$/\1/p' "$root/fixture.log" | tail -1)
  cause=$(sed -E -n 's/^(FileNotFoundError|FileExistsError|PermissionError|ImportError|ModuleNotFoundError|OSError|SyntaxError|TypeError|ValueError):.*/\1/p' "$root/fixture.log" | tail -1)
  echo "Loopback fixture failed to start ($1, phase: ${phase:-launch}, error: ${cause:-unknown})." | tee -a "$evidence/smoke.log" >&2
  exit 1
}
for _ in {1..300}; do
  if ! kill -0 "$fixture_pid" 2>/dev/null; then
    fixture_status=0
    wait "$fixture_pid" || fixture_status=$?
    fixture_pid=""
    fixture_failed "exit $fixture_status"
  fi
  if [[ -n "${source_server_pid:-}" ]] && ! kill -0 "$source_server_pid" 2>/dev/null; then
    source_status=0
    wait "$source_server_pid" || source_status=$?
    source_server_pid=""
    echo "Add Source fixture exited before launch (status $source_status)." | tee -a "$evidence/smoke.log" >&2
    exit 1
  fi
  if [[ -n "${stac_pid:-}" ]] && ! kill -0 "$stac_pid" 2>/dev/null; then
    stac_status=0
    wait "$stac_pid" || stac_status=$?
    stac_pid=""
    echo "Connected STAC fixture exited before launch (status $stac_status)." | tee -a "$evidence/smoke.log" >&2
    exit 1
  fi
  [[ -s "$root/fixture-port" && -s "$root/ogc-address" && -s "$root/stac-port" ]] && break
  sleep 0.1
done
[[ -s "$root/fixture-port" ]] || fixture_failed "timeout"
[[ -s "$root/ogc-address" ]] || { echo "Add Source fixture failed to start."; exit 1; }
[[ -s "$root/stac-port" ]] || { echo "Connected STAC fixture failed to start."; exit 1; }
result="$root/Smoke.xcresult"

# Score complete samples even if a different test, the result tool or a
# capture check failed. The diagnostic report must not mask that failure.
fail_smoke() {
  local code=$1
  if [[ -s "$evidence/catalog-replay-50000.json" ]]; then
    python3 ../scripts/catalog/replay.py --native "$evidence" --output "$evidence/catalog-report" --failed-smoke ||
      echo "Could not validate the replay measurements." | tee -a "$evidence/smoke.log"
  fi
  exit "$code"
}

# XCTest lives inside the app. Complete Stop in a separate host, keeping
# the same signed build, private journal and loopback server for Resume.
smoke_id=$(uuidgen)
settings=(
  -project BetterCartographySmoke.xcodeproj -scheme MacSmoke
  -configuration Debug -destination 'platform=macOS' -derivedDataPath build
  -parallel-testing-enabled NO -test-timeouts-enabled YES -default-test-execution-time-allowance 1500
  CODE_SIGN_IDENTITY=- CODE_SIGNING_REQUIRED=YES
  CARTO_SMOKE_ROOT="$root" CARTO_SMOKE_ID="$smoke_id"
)
stop_result="$root/Stop.xcresult"
printf 'stop\n' > "$root/transfer-phase"
xcodebuild test -only-testing:MacSmokeTests/CatalogTransferSmoke/testStopReopenResumeAndPrepareOffline \
  -resultBundlePath "$stop_result" "${settings[@]}" || fail_smoke "$?"
[[ -d "$stop_result" ]] || { echo "Missing Stop result bundle."; fail_smoke 1; }
xcrun xcresulttool get test-results summary --path "$stop_result" > "$root/stop-summary.json" ||
  fail_smoke "$?"
python3 - "$root" <<'PY' || fail_smoke "$?"
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
stop = json.loads((root / "stop-summary.json").read_text())
if (stop.get("result") != "Passed" or stop.get("passedTests") != 1
        or stop.get("failedTests") != 0 or stop.get("skippedTests") != 0
        or stop.get("totalTestCount") != 1 or stop.get("expectedFailures") != 0):
    sys.exit("Expected exactly one passed Stop test with no failures or skips")
paused = root / "transfer-paused.json"
if paused.is_symlink() or not paused.is_file() or not paused.stat().st_size or (root / "transfer-resumed").exists():
    sys.exit("Expected a fresh paused transfer before relaunch")
PY

unset status
printf 'resume\n' > "$root/transfer-phase"
xcodebuild test-without-building -resultBundlePath "$result" "${settings[@]}" || status=$?

# A build error, crash before launch, skipped test, empty test plan, or missing
# capture must not look green. Do not publish the bundle, package or QA stores.
if [[ ! -d "$result" ]]; then
  echo 'Xcode did not produce a result bundle.' | tee -a "$evidence/smoke.log"
  fail_smoke "${status:-1}"
fi
xcrun xcresulttool get test-results summary --path "$result" > "$evidence/summary.json" ||
  fail_smoke "${status:-$?}"
if [[ ${status:-0} -ne 0 ]]; then
  echo "xcodebuild failed ($status)." | tee -a "$evidence/smoke.log"
  fail_smoke "$status"
fi
python3 - "$evidence" <<'PY' || fail_smoke "$?"
import json
from pathlib import Path
import sys
import xml.etree.ElementTree as ET

evidence = Path(sys.argv[1])
resumed = evidence.parent / "transfer-resumed"
if resumed.is_symlink() or not resumed.is_file() or resumed.read_bytes() != b"ok":
    sys.exit("Missing transfer verification after relaunch")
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

required = {"10 · Tree cover", "30 · Grassland", "50 · Built-up", "80 · Permanent water bodies",
            "© ESA WorldCover project 2021 / Contains modified Copernicus Sentinel data (2021) processed by ESA WorldCover consortium"}
for route in ("local", "add"):
    cover = ET.parse(evidence.parent / f"catalog-worldcover-{route}-page.svg").getroot()
    labels = {"".join(node.itertext()) for node in cover.iter() if node.tag.rsplit("}", 1)[-1] == "text"}
    if required - labels:
        sys.exit(f"Missing WorldCover {route} legend labels or printed edition credit: {sorted(required - labels)}")

# Verify the mode comparison independently of the domain journey below.
for mode in ("before", "before-metal", "workbench", "drawing-board", "map-review"):
    image = evidence / f"studio-{mode}.png"
    if not image.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Missing or invalid capture: {image.name}")

summary = json.loads((evidence / "summary.json").read_text())
if (summary.get("result") != "Passed" or summary.get("passedTests") != 50
        or summary.get("failedTests") != 0 or summary.get("skippedTests") != 0):
    sys.exit("Expected exactly 50 passed Mac smoke tests, with no failures or skips")
def require_capture(filename):
    if not (evidence / filename).read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
        sys.exit(f"Missing or invalid capture: {filename}")

require_capture("catalog-landsat-review.png")

for name in ("welcome", "press-color-review", "quiet-basemap", "quiet-basemap-before", "quiet-basemap-after", "quiet-proof-before", "quiet-proof-after", "aspect-classes", "aspect-key", "source-compatibility", "map-form", "map-description", "sample", "sample-metal", "contours", "reopened", "reopened-metal", "map-brief",
             "export", "extract", "extract-rerun", "catalog-health", "catalog-overture", "catalog-transfer", "catalog-search", "catalog-compare", "catalog-library", "catalog-places", "catalog-connections", "catalog-terrain",
             "overture-district", "overture-subset", "catalog-hiking-review", "catalog-hiking-offline",
             "catalog-hydrosheds", "catalog-hydro-compare", "catalog-hydro-add",
             "iceland-advice", "compose-page", "compose-layout",
             "projection-skill", "projection-paraphrase", "direct-hide-lakes", "river-style", "map-color", "color-accessibility",
             "map-comparison", "comparison-approval", "comparison-current", "comparison-shared",
             "relief-before", "relief-before-metal", "join-inspection",
             "join-review", "district-preview", "district-binding",
             "legend-review", "legend-restore", "legend-proof",
             "visitor-circles", "visitor-size-check", "design-sample",
             "design-sample-metal", "relief-review", "softened",
             "softened-metal", "geometry-coverage", "geometry-repair",
             "estimate-reliability", "geometry-preview", "overlay-clip", "overlay-intersect",
             "overlay-preview", "regions-merge", "regions-dissolve",
             "regions-preview", "buffer-trail", "buffer-trail-preview",
             "buffer-feet", "buffer-feet-preview", "join-within",
             "join-covered", "join-preview", "analysis-sensitivity", "sensitivity-preview", "measure-trail",
             "measure-parcel", "page-composition", "route-portrait",
             "route-landscape", "frame-orientation", "frame-orientation-layout", "page-typography", "page-typography-A",
             "page-typography-B", "map-typography", "visual-hierarchy",
             "visual-hierarchy-small", "map-type-before-Original", "map-type-before-Grayscale",
             "map-type-after-Original", "map-type-after-Grayscale", "map-symbols",
             "symbols-key-before", "symbols-key-after", "symbols-key-grayscale",
             "name-placement", "name-frames", "required-names",
             "visitor-plan", "visitor-plan-needs-elevation",
             "catalog-regions", "catalog-regions-added",
             "catalog-firms", "catalog-firms-add", "catalog-firms-reopened",
             "catalog-outdoors", "catalog-outdoors-review",
             "catalog-arcgis",
             "catalog-boundaries", "catalog-gbopen", "catalog-gbopen-add",
             "catalog-replay", "catalog-assistant", "catalog-assistant-card", "catalog-add", "catalog-add-review",
             "catalog-water", "catalog-watershed-review", "catalog-watershed",
             "catalog-sentinel-c1", "catalog-connected-stac", "catalog-connected-stac-export",
             "catalog-landsat", "catalog-naip-2021", "catalog-naip",
             "workflow-catalog", "workflow-review", "workflow-continued", "catalog-census",
             "catalog-acs-join", "catalog-acs-applied",
             "catalog-gebco-plan", "catalog-gebco",
             "visitor-first-proof", "visitor-delivery", "visitor-delivery-proof",
             "hiking-brief", "hiking-sources", "hiking-design",
             "hiking-map", "hiking-map-metal", "hiking-proof",
             "hiking-layout", "hiking-pdf-readback", "jenny-brief",
             "jenny-sources", "jenny-design", "jenny-map",
             "jenny-map-metal", "jenny-proof", "jenny-layout",
             "jenny-pdf-readback",
             "vacancy-classes", "vacancy-grayscale", "vacancy-map-review",
             "vacancy-map", "vacancy-raw-count-control",
             "catalog-3dep-surveys", "catalog-3dep-review", "catalog-s1m-footprints",
             "catalog-intake", "catalog-intake-cancel", "catalog-saved-service", "catalog-saved-feature-plan",
             "catalog-refresh", "catalog-directory", "catalog-directory-online",
             "catalog-records", "catalog-dcat",
             "catalog-layer-200", "catalog-display-plan",
             "natural-earth-scales", "natural-earth-inset", "natural-earth-offline", "natural-earth-rivers",
             "catalog-opentopography",
             "catalog-swissalti3d", "catalog-swissalti3d-delivery",
             "catalog-worldcover", "catalog-worldcover-local", "catalog-worldcover-local-page",
             "catalog-worldcover-add-delivery", "catalog-worldcover-add", "catalog-worldcover-add-page",
             "catalog-osm", "catalog-osm-add"):
    require_capture(f"{name}.png")
if (evidence.parent / "liechtenstein-260101.osm.pbf").exists():
    require_capture("catalog-osm-pinned-add.png")
PY
python3 ../scripts/catalog/replay.py --native "$evidence" --output "$evidence/catalog-report"
echo "Verified Catalog transfer recovery across two app launches." | tee -a "$evidence/smoke.log"
