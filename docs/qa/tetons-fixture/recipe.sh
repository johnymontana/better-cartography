#!/usr/bin/env bash
# Reproduce the tetons-fixture-pack@1 labelled Swiss-style relief map with the
# carto CLI alone: no project.json editing, no external finishing.
#
#   docs/qa/tetons-fixture/recipe.sh [OUT_DIR]
#
# CARTO overrides the binary (default: engine/target/debug/carto; build it with
# `cd engine && cargo build -p carto-cli`). Needs the fetched DEM window:
# `python3 testdata/tetons/fetch.py --fetch tetons-n44w111` (explicit network opt-in).
# OUT_DIR (default: a new temporary directory) must not already hold the
# package. Writes tetons.bcarto, tetons-relief.png, tetons-relief.svg and
# receipt.json (argv, exit codes, timings, binary SHA-256, observed grid).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../.." && pwd)
CARTO=${CARTO:-$REPO/engine/target/debug/carto}
DEM=$REPO/testdata/downloads/tetons/tetons-n44w111.tif
PACK=$REPO/testdata/tetons
OUT=${1:-$(mktemp -d "${TMPDIR:-/tmp}/tetons-recipe.XXXXXX")}
PKG=$OUT/tetons.bcarto
STEPS=$OUT/steps.jsonl

[ -x "$CARTO" ] || { echo "no carto binary at $CARTO; cd engine && cargo build -p carto-cli" >&2; exit 2; }
[ -f "$DEM" ] || { echo "no DEM window at $DEM; run: python3 testdata/tetons/fetch.py --fetch tetons-n44w111" >&2; exit 2; }
mkdir -p "$OUT"
[ ! -e "$PKG" ] || { echo "$PKG already exists; choose a new OUT_DIR" >&2; exit 2; }
: > "$STEPS"

# Run one carto step, keep its stdout in $LAST, and append argv, exit code and
# wall time to steps.jsonl. A failing step stops the recipe (after recording).
step() {
  local start end status=0
  start=$(python3 -c 'import time; print(time.monotonic())')
  LAST=$("$CARTO" "$@") || status=$?
  end=$(python3 -c 'import time; print(time.monotonic())')
  python3 - "$STEPS" "$status" "$start" "$end" "$REPO" "$OUT" "$@" <<'PY'
import json, sys
steps, status, start, end, repo, out, *argv = sys.argv[1:]
portable = [a.replace(out, "$OUT").replace(repo, "$REPO") for a in argv]
with open(steps, "a") as f:
    f.write(json.dumps({"argv": ["carto", *portable], "exit": int(status),
                        "seconds": round(float(end) - float(start), 3)}) + "\n")
PY
  if [ "$status" -ne 0 ]; then
    echo "carto $* failed with exit $status" >&2
    exit "$status"
  fi
}
# The id of the layer called $1, from `carto layers` (field 2 is the name, the last field the id, as in ci.yml).
layer_id() { "$CARTO" layers "$PKG" | awk -v name="$1" '$2 == name { print $NF }'; }

sed "s|@DEM@|$DEM|" "$HERE/terrain-import.json.in" > "$OUT/terrain-import.json"

# 1. Document in the working CRS (NAD83 / UTM 12N, the DEM's datum).
step new "$PKG" --name "Tetons relief" --crs EPSG:26912
# 2. Terrain: managed copy of the pinned window on a 30 m EPSG:26912 grid at
#    1:100,000, Swiss generalization preset, structural validation.
step terrain project "$PKG" add --spec "$OUT/terrain-import.json" --name Relief
RELIEF=$(echo "$LAST" | tr -d '[:space:]')
step terrain project "$PKG" preset-builtin "$RELIEF" swiss-generalization-v1-100000
step terrain project "$PKG" validate "$RELIEF"
# 3. Vectors. File names pick the library presets: lakes -> water,
#    towns -> places (labelled from the `name` column).
step add "$PKG" "$PACK/lakes.geojson" --name Lakes
step add "$PKG" "$PACK/rivers.geojson" --name Rivers
RIVERS=$(layer_id Rivers)
step style set "$PKG" "$RIVERS" --json "$HERE/rivers-style.json"
step add "$PKG" "$PACK/towns.geojson" --name Towns
TOWNS=$(layer_id Towns)
# Automatic placement finds no room for Colter Bay Village between Jackson
# Lake (a label obstacle) and the Pilgrim Creek label; pin it east of its
# point, in the layer's CRS (EPSG:4326). Its feature id is its table rowid.
COLTER=$("$CARTO" table "$PKG" "$TOWNS" --filter "name = 'Colter Bay Village'" --json \
  | python3 -c 'import json, sys; print(json.loads(sys.stdin.readline())["feature_id"])')
step label set "$PKG" "$TOWNS" "$COLTER" --position=-110.603,43.9055
# 4. Drawing order, bottom first: Relief, Lakes, Rivers, Towns.
for name in Relief Lakes Rivers Towns; do
  case $name in Relief) index=0 ;; Lakes) index=1 ;; Rivers) index=2 ;; Towns) index=3 ;; esac
  step layer move "$PKG" "$(layer_id "$name")" --index "$index"
done
# Store the same padded data view as native Zoom to Fit, so opening this package
# does not inherit the blank document's world-sized extent in its UTM CRS.
step capability invoke "$PKG" view.extent.set_to_data
echo "$LAST" > "$OUT/view-fit.json"
step layers "$PKG"
echo "$LAST" > "$OUT/layers.txt"
# 5. Export every layer's extent (Zoom to All): PNG (72 dpi, CPU raster path
#    with relief streamed by the shared export) and editable Illustrator SVG.
#    --timings writes one JSON row of phase timings to stderr, kept with the
#    label warnings for the receipt.
step export "$PKG" -o "$OUT/tetons-relief.png" --extent all --width 800 --height 1000 \
  --timings 2> "$OUT/png-export.stderr"
step export "$PKG" -o "$OUT/tetons-relief.svg" --extent all --width 800 --height 1000 \
  --illustrator --timings 2> "$OUT/svg-export.stderr"
step terrain project "$PKG" show "$RELIEF"
echo "$LAST" > "$OUT/relief-show.json"

python3 - "$OUT" "$REPO" "$CARTO" "$PKG" <<'PY'
import hashlib, json, os, platform, subprocess, sys
from pathlib import Path
out, repo, carto, pkg = map(Path, sys.argv[1:])
sha = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
grid = json.loads((out / "relief-show.json").read_text())["document"]["processing"]["grid"]
def git(*args):
    try:
        return subprocess.check_output(["git", "-C", str(repo), *args], text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        return None
def observed(command):
    try:
        return subprocess.check_output(command, text=True, stderr=subprocess.DEVNULL).strip() or None
    except (OSError, subprocess.CalledProcessError):
        return None
receipt = {
    "pack": "tetons-fixture-pack@1",
    "carto_commit": os.environ.get("CARTO_BUILD_COMMIT"),
    "carto_tree": os.environ.get("CARTO_BUILD_TREE"),
    "recipe_commit": git("rev-parse", "HEAD"),
    "recipe_worktree_clean": git("status", "--porcelain") == "",
    "carto_binary_sha256": sha(carto),
    "machine": {"platform": platform.platform(), "processor": platform.processor(),
                "chip_name": observed(["sysctl", "-n", "machdep.cpu.brand_string"]),
                "metal_device_name": observed(["xcrun", "swift", "-e",
                    "import Metal; print(MTLCreateSystemDefaultDevice()?.name ?? \"\")"])},
    "gdal": subprocess.check_output(["gdalinfo", "--version"], text=True).strip(),
    "observed_grid": {"crs": grid["crs"], "origin": grid["origin"],
                      "resolution_m": grid["resolution_m"],
                      "width": grid["width"], "height": grid["height"]},
    "stored_view": json.loads((pkg / "project.json").read_text())["view"],
    "view_fit_outcome": json.loads((out / "view-fit.json").read_text()),
    "layers": (out / "layers.txt").read_text().splitlines(),
    "outputs": {name: {"bytes": (out / name).stat().st_size, "sha256": sha(out / name)}
                for name in ("tetons-relief.png", "tetons-relief.svg")},
    "steps": [json.loads(line) for line in (out / "steps.jsonl").read_text().splitlines()],
}
for kind in ("png", "svg"):
    lines = (out / f"{kind}-export.stderr").read_text().splitlines()
    prefix = "terrain-export-timings "
    receipt[f"{kind}_export_warnings"] = [l for l in lines if not l.startswith(prefix)]
    receipt[f"{kind}_export_timings"] = [json.loads(l[len(prefix):])
                                         for l in lines if l.startswith(prefix)]
(out / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n")
PY
echo "tetons recipe: $OUT (package, PNG, SVG, receipt.json)"
