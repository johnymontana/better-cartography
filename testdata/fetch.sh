#!/usr/bin/env bash
# Fetch public fixtures used by tests, docs and evals.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
NE="$HERE/natural-earth"
mkdir -p "$NE"
BASE="https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson"
for f in ne_110m_admin_0_countries ne_110m_populated_places ne_110m_rivers_lake_centerlines ne_110m_lakes; do
  if [ ! -s "$NE/$f.geojson" ]; then
    echo "fetching $f"
    curl -fsSL "$BASE/$f.geojson" -o "$NE/$f.geojson"
  fi
done
echo "fixtures in $NE"
