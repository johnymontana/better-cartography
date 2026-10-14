#!/usr/bin/env bash
# Fetch public fixtures used by tests, docs and evals.
#
#   testdata/fetch.sh         # Natural Earth 1:110 m (what the tests use, ~2 MB)
#   testdata/fetch.sh --10m   # also 1:10 m countries, rivers and places (~40 MB), the
#                             # canvas performance case of #10 (canvas_frame_time, benches)
#   testdata/fetch.sh --tetons  # also tetons-fixture-pack@1 (~85 MB from USGS: 3DEP DEM tile,
#                             # GNIS and NHD archives) via testdata/tetons/fetch.py; see
#                             # docs/qa/tetons-fixture/README.md
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
NE="$HERE/natural-earth"
mkdir -p "$NE"
BASE="https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson"
FILES="ne_110m_admin_0_countries ne_110m_populated_places ne_110m_rivers_lake_centerlines ne_110m_lakes"
if [ "${1:-}" = "--10m" ]; then
  FILES="$FILES ne_10m_admin_0_countries ne_10m_rivers_lake_centerlines ne_10m_populated_places"
fi
TETONS=
if [ "${1:-}" = "--tetons" ]; then
  TETONS=1
fi
for f in $FILES; do
  if [ ! -s "$NE/$f.geojson" ]; then
    echo "fetching $f"
    curl -fsSL "$BASE/$f.geojson" -o "$NE/$f.geojson"
  fi
done
echo "fixtures in $NE"
if [ -n "$TETONS" ]; then
  echo "running: python3 testdata/tetons/fetch.py --fetch all"
  python3 "$HERE/tetons/fetch.py" --fetch all
fi
