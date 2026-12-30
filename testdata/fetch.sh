#!/usr/bin/env bash
# Fetch public fixtures used by tests, docs and evals.
#
#   testdata/fetch.sh         # Natural Earth 1:110 m (what the tests use, ~2 MB)
#   testdata/fetch.sh --census  # three 2024–25 Census 1:20m boundary ZIPs only (~2 MB)
#   testdata/fetch.sh --10m   # also 1:10 m countries, rivers and places (~40 MB), the
#                             # canvas performance case of #10 (canvas_frame_time, benches)
#   testdata/fetch.sh --natural-earth-world  # also the 1:50M de facto pack
#                             # and shaded relief archive (~21 MB extra)
#   testdata/fetch.sh --tetons  # also the pinned 3DEP DEM tile (~51 MB) for
#                             # tetons-fixture-pack@1; vectors are committed subsets. See
#                             # docs/qa/tetons-fixture/README.md
#   testdata/fetch.sh --m5    # also regenerate the M5 seed pack (testdata/m5, #839) and check
#                             # that it reproduces every sha256 in its manifest; its recipe
#                             # inputs are the Natural Earth 1:110 m files above
#
# Natural Earth is pinned (#546): the files come from one immutable natural-earth-vector
# commit (REV below), and every requested file is checked against the committed record
# testdata/natural-earth.sha256 on every run, whether it was already present or was just
# downloaded. A mismatch exits 1 with the expected and actual SHA-256. The script never
# deletes or overwrites a present file; a download lands in .<name>.geojson.part and is
# renamed into place only after it verifies.
#
# To move the pin: edit REV, delete testdata/natural-earth/, refetch, regenerate
# testdata/natural-earth.sha256, update the sha256 in evals/tasks/*.yaml deliberately and
# re-check the goldens. The full procedure is in testdata/README.md.
#
# Environment overrides, for the tests (scripts/tests/test_natural_earth_fetch.py) and
# byte-identity checks only; normal callers set none of them:
#   NATURAL_EARTH_DIR   target directory (default testdata/natural-earth)
#   NATURAL_EARTH_BASE  source URL, file:// accepted (default the pinned raw URL)
#   NATURAL_EARTH_SUMS  checksum record (default testdata/natural-earth.sha256)
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
# nvkelso/natural-earth-vector master head of 2022-06-02 (no upstream commit since); its
# files here are byte-identical to tag v5.1.2. The commit is pinned, not the tag or branch.
REV=ca96624a56bd078437bca8184e78163e5039ad19
BASE="${NATURAL_EARTH_BASE:-https://raw.githubusercontent.com/nvkelso/natural-earth-vector/$REV/geojson}"
NE="${NATURAL_EARTH_DIR:-$HERE/natural-earth}"
SUMS="${NATURAL_EARTH_SUMS:-$HERE/natural-earth.sha256}"
mkdir -p "$NE"
FILES="ne_110m_admin_0_countries ne_110m_populated_places ne_110m_rivers_lake_centerlines ne_110m_lakes"
if [ "${1:-}" = "--10m" ]; then
  FILES="$FILES ne_10m_admin_0_countries ne_10m_rivers_lake_centerlines ne_10m_populated_places"
fi
if [ "${1:-}" = "--natural-earth-world" ]; then
  FILES="$FILES ne_50m_admin_0_countries ne_50m_lakes ne_50m_rivers_lake_centerlines ne_50m_coastline ne_50m_populated_places"
fi
TETONS=
if [ "${1:-}" = "--tetons" ]; then
  TETONS=1
fi
M5=
if [ "${1:-}" = "--m5" ]; then
  M5=1
fi

die() {
  echo "testdata/fetch.sh: $*" >&2
  exit 1
}

# expected_sha256 <name>: the record's hash for <name>.geojson.
expected_sha256() {
  local sum
  sum=$(awk -v f="$1.geojson" '$2 == f { print $1 }' "$SUMS")
  [ -n "$sum" ] || die "no checksum for $1 in $SUMS"
  echo "$sum"
}

actual_sha256() {
  shasum -a 256 "$1" | cut -d' ' -f1
}

# verify <name> <path> <situation>: return if <path> matches the record, else report both
# hashes and the remedy and exit 1.
verify() {
  local name=$1 path=$2 situation=$3 expected actual
  expected=$(expected_sha256 "$name")
  actual=$(actual_sha256 "$path")
  if [ "$expected" = "$actual" ]; then
    return 0
  fi
  {
    echo "testdata/fetch.sh: $name.geojson $situation (expected $expected, actual $actual)"
    if [ "$situation" = "present but stale" ]; then
      echo "  delete $NE/$name.geojson and rerun"
    else
      echo "  upstream revision $REV no longer serves these bytes"
    fi
    echo "  to move the pin: edit REV and testdata/natural-earth.sha256, then update the sha256 in"
    echo "  evals/tasks/*.yaml deliberately and re-check the goldens (testdata/README.md)"
  } >&2
  exit 1
}

# A partial or unverified download never stays behind.
PART=
trap '[ -z "$PART" ] || rm -f "$PART"' EXIT
if [ "${1:-}" = "--census" ]; then
  DEST="$HERE/downloads/census"
  mkdir -p "$DEST"
  for level in county state acs; do
    year=2025
    file="cb_2025_us_${level}_20m.zip"
    case "$level" in
      acs) year=2024; file="cb_2024_us_county_20m.zip"; expected=c9a54fd95422436b8822e0b070a45a9bc3de08eb13f943cdba66e7a9c2a135ff ;;
      county) expected=745a193ddcb63337befa83a55c031c0fdd0c16a66fd12b56e2f274829624bb65 ;;
      state) expected=9340b6d995e971b2b4230518f4fa85e6cd9e7fe6811afabc90a6a8b1191530f6 ;;
    esac
    if [ ! -f "$DEST/$file" ]; then
      PART=$(mktemp "$DEST/.$file.XXXXXX")
      curl -fsS --max-filesize 1048576 --max-time 60 "https://www2.census.gov/geo/tiger/GENZ$year/shp/$file" -o "$PART"
      [ "$(actual_sha256 "$PART")" = "$expected" ] || die "$file failed Census SHA-256 verification"
      mv "$PART" "$DEST/$file"
      PART=
    fi
    [ "$(actual_sha256 "$DEST/$file")" = "$expected" ] || die "$file does not match the pinned $year Census edition"
    echo "verified U.S. Census Bureau $file"
  done
  exit 0
fi

for f in $FILES; do
  if [ -s "$NE/$f.geojson" ]; then
    verify "$f" "$NE/$f.geojson" "present but stale"
    echo "verified $f"
  else
    expected_sha256 "$f" >/dev/null
    PART="$NE/.$f.geojson.part"
    rm -f "$PART"
    curl -fsSL --retry 3 "$BASE/$f.geojson" -o "$PART"
    verify "$f" "$PART" "downloaded with wrong bytes"
    mv "$PART" "$NE/$f.geojson"
    PART=
    echo "fetched $f"
  fi
done
if [ "${1:-}" = "--natural-earth-world" ]; then
  RELIEF="$NE/SR_50M.zip"
  DIGEST=ff810f5f2747463fd8ffa612b23e5f5e5d593a345218976872b6749610976ab7
  if [ ! -e "$RELIEF" ]; then
    PART="$NE/.SR_50M.zip.part"
    curl -fsSL --retry 3 --max-filesize 11380369 \
      https://naturalearth.s3.amazonaws.com/50m_raster/SR_50M.zip -o "$PART"
    [ "$(actual_sha256 "$PART")" = "$DIGEST" ] || die "SR_50M.zip does not match $DIGEST"
    mv "$PART" "$RELIEF"
    PART=
  fi
  [ "$(actual_sha256 "$RELIEF")" = "$DIGEST" ] || die "SR_50M.zip present but stale, expected $DIGEST"
  echo "verified SR_50M.zip"
fi
echo "fixtures in $NE"
if [ -n "$TETONS" ]; then
  echo "running: python3 testdata/tetons/fetch.py --fetch tetons-n44w111"
  python3 "$HERE/tetons/fetch.py" --fetch tetons-n44w111
fi
if [ -n "$M5" ]; then
  echo "running: python3 scripts/m5-fixtures.py --check"
  python3 "$HERE/../scripts/m5-fixtures.py" --check
fi
