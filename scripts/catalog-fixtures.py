#!/usr/bin/env python3
"""Generate the M4 catalog fixture pack (testdata/catalog-fixtures, #335).

Every byte is generated here from literal values, with the Python standard
library only, so the pack is identical on every machine:

- GeoJSON and CSV are hand-written text with sorted keys and literal
  coordinates (at most six decimals, written with Python's shortest repr).
- PNG terrarium tiles use stored (level 0) deflate blocks, so their bytes
  do not depend on the zlib version.
- GeoTIFF rasters are minimal uncompressed single-strip TIFFs with
  ModelPixelScale, ModelTiepoint, GeoKeyDirectory, GDAL_METADATA and
  GDAL_NODATA tags written field by field. GDAL is never called.
- The vector tile is hand-encoded protobuf.

The expected facts of each output (counts, ids, extents, nodata, units,
clip counts and the sha256 snapshot identity) are literals in SPEC below.
The generator checks its own output against them and refuses to write or
pass a check otherwise. Expectations are never derived from the output:
regenerating the pack cannot silently approve a behaviour change. Changing
a fixture means changing its data and its SPEC entry together, in review.

Usage (from the repository root):

    python3 scripts/catalog-fixtures.py --check          # compare with the committed pack
    python3 scripts/catalog-fixtures.py --write          # write testdata/catalog-fixtures
    python3 scripts/catalog-fixtures.py --write --out D  # write into directory D
    python3 scripts/catalog-fixtures.py --print-hashes   # sha256 of each output, unchecked

UPDATE_GOLDEN does not apply to this pack.
"""
import argparse
import hashlib
import json
import math
import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PACK_DIR = ROOT / "testdata" / "catalog-fixtures"
GENERATOR = "scripts/catalog-fixtures.py"
LICENCE = "CC0-1.0 (synthetic)"
SIZE_CAP = 256 * 1024
# Files in the pack directory that are not generated outputs.
HAND_WRITTEN = {"README.md"}

WORLD = 40075016.68557849  # EPSG:3857 world width, 2 * pi * 6378137
HALF = 20037508.342789244
QUARTER = 10018754.171394622

# --- Literal source data --------------------------------------------------

# (id or None, lon, lat, name, class, population)
PLACES_V1 = [
    ("A", 10.01, 50.01, "Alder", "town", 1200),
    ("B", 10.02, 50.05, "Birch", "village", 300),
    ("C", 10.05, 50.02, "Cedar", "village", 450),
    ("D", 10.05, 50.06, "Dunmore", "hamlet", 80),
    ("E", 10.08, 50.04, "Elm", "village", 520),
    ("E", 10.09, 50.07, "Elm Mill", "hamlet", 60),
    ("F", 10.12, 50.03, "Fenwick", "town", 2100),
    (None, 10.03, 50.07, "Unnamed", "hamlet", 0),
]

# v2: `class` renamed to `kind`, `elevation_m` added, A split into A.1 and
# A.2, B moved, C removed, G added. (id, lon, lat, name, kind, population, elevation_m)
PLACES_V2 = [
    ("A.1", 10.008, 50.012, "Alder West", "town", 700, 212),
    ("A.2", 10.012, 50.008, "Alder East", "town", 500, 215),
    ("B", 10.022, 50.052, "Birch", "village", 300, 240),
    ("D", 10.05, 50.06, "Dunmore", "hamlet", 80, 198),
    ("E", 10.08, 50.04, "Elm", "village", 520, 230),
    ("E", 10.09, 50.07, "Elm Mill", "hamlet", 60, 226),
    ("F", 10.12, 50.03, "Fenwick", "town", 2100, 251),
    (None, 10.03, 50.07, "Unnamed", "hamlet", 0, 219),
    ("G", 10.07, 50.01, "Greystone", "village", 410, 205),
]

DATELINE = [
    ("DL-1", {"type": "Point", "coordinates": [179.95, -16.5]}, "East of the line"),
    ("DL-2", {"type": "Point", "coordinates": [-179.95, -16.4]}, "West of the line"),
    ("DL-3", {"type": "MultiLineString", "coordinates": [
        [[179.5, -16.8], [180.0, -16.6]],
        [[-180.0, -16.6], [-179.5, -16.3]],
    ]}, "Crossing ferry route"),
    ("DL-4", {"type": "Point", "coordinates": [0.0, -16.5]}, "Inside the naive box only"),
]

# A concave U: the notch 10.04..10.06 x 50.03..50.08 is outside the
# polygon but inside its bounding box.
AOI_POLYGON = [[10.0, 50.0], [10.1, 50.0], [10.1, 50.08], [10.06, 50.08], [10.06, 50.03],
               [10.04, 50.03], [10.04, 50.08], [10.0, 50.08], [10.0, 50.0]]

# One area across the antimeridian, split at +-180 (RFC 7946 section 3.1.9).
AOI_DATELINE = [
    [[[179.0, -18.0], [180.0, -18.0], [180.0, -15.0], [179.0, -15.0], [179.0, -18.0]]],
    [[[-180.0, -18.0], [-179.0, -18.0], [-179.0, -15.0], [-180.0, -15.0], [-180.0, -18.0]]],
]

# The same three places in lon/lat degrees and in EPSG:3857 metres
# (x/y literal to the centimetre; the generator checks them against the
# spherical Mercator formula).
MIXED_CRS = [
    ("M1", "Marsh", "10.005", "50.005", "1113751.51", "6447141.80"),
    ("M2", "Mead", "10.015", "50.015", "1114864.70", "6448873.98"),
    ("M3", "Moor", "10.025", "50.025", "1115977.90", "6450606.53"),
]

PAGES = [
    [("P1", 10.011, 50.011), ("P2", 10.021, 50.021), ("P3", 10.031, 50.031)],
    [("P4", 10.041, 50.041), ("P5", 10.051, 50.051), ("P6", 10.061, 50.061)],
    [("P7", 10.071, 50.071)],
]
NEXT_PLACEHOLDER = "{{next}}"
# The service URL placeholder in ogc/ documents; harnesses rewrite it to the
# fault server's base URL.
BASE_PLACEHOLDER = "{{base}}"

# A WFS 2.0.0 / OGC API Features service (#349): one feature type `fx:places`
# (collection `places`) of four points, served in pages of two.
# (gml:id / GeoJSON id, lon, lat, name, population)
SERVICE_PLACES = [
    ("places.1", 10.012, 50.012, "Ash", 120),
    ("places.2", 10.022, 50.022, "Beech", 80),
    ("places.3", 10.032, 50.032, "Cherry", 45),
    ("places.4", 10.042, 50.042, "Damson", 300),
]
SERVICE_PAGE_SIZE = 2

DEM_NODATA = -9999.0
DEM_NODATA_CELLS = {(0, 0), (2, 5), (5, 2), (7, 7)}

# Terrarium heights, one per tile, in metres: (z, x, y) -> height.
TERRARIUM = {
    (1, 0, 0): 100.0,
    (1, 1, 0): -12.5,
    (2, 0, 0): 200.25,
    (2, 1, 0): 210.0,
    (2, 0, 1): 220.0,
    (2, 1, 1): 230.0,
}
TILE_PX = 16

# (id, name, tile x, tile y) at extent 4096 in tile 0/0/0.
MVT_FEATURES = [("T1", "North-west", 1024, 1024), ("T2", "Centre", 2048, 2048),
                ("T3", "North-east", 3072, 1024)]

# Overture-shaped GeoParquet parts (#340): (id, lon, lat, name, category,
# confidence). Part 0 has two row groups: the first inside 10.0..10.1 E /
# 50.0..50.08 N, the second at 10.15..10.19 E, so an area over the first
# leaves the second unread. Part 1 is one row group near 20 E 60 N that a
# job for that area never touches.
OVERTURE_PART0 = [
    [
        ("ov-p-001", 10.01, 50.01, "Alder Inn", "hotel", 0.91),
        ("ov-p-002", 10.03, 50.05, "Birch Bakery", "bakery", 0.88),
        ("ov-p-003", 10.05, 50.02, "Cedar Hall", "community_center", 0.75),
        ("ov-p-004", 10.07, 50.06, "Dunmore Park", "park", 0.97),
        ("ov-p-005", 10.09, 50.04, "Elm Pharmacy", "pharmacy", 0.64),
    ],
    [
        ("ov-p-006", 10.15, 50.03, "Fenwick Mill", "museum", 0.82),
        ("ov-p-007", 10.17, 50.05, "Greystone Cafe", "cafe", 0.71),
        ("ov-p-008", 10.19, 50.07, "Heath Station", "train_station", 0.99),
    ],
]
OVERTURE_PART1 = [
    [
        ("ov-p-101", 20.01, 60.01, "Isle Lodge", "hotel", 0.86),
        ("ov-p-102", 20.02, 60.02, "Juniper Store", "grocery_store", 0.77),
    ],
]
# Unused bytes between row groups and before the footer. DuckDB merges reads
# less than 16 KiB apart and reads at least the last 16 KiB of a file for its
# footer; 32 KiB on both sides keeps an unread row group's bytes unrequested.
OVERTURE_GAP = 32 * 1024
OVERTURE_COLUMNS = ["id", "geometry", "bbox.xmin", "bbox.xmax", "bbox.ymin", "bbox.ymax",
                    "names.primary", "taxonomy.primary", "confidence"]

# The National Map products search (#354): synthetic answers near 100 W
# 40 N with fictional sources, in TNM's shape ({total, items, errors,
# messages}); downloadURLs use the {{base}} placeholder. The 4269 raster is
# served as every 1 arc-second file a test adds.
TNM_ONE = "/StagedProducts/Elevation/1/TIFF/historical"
TNM_THIRD = "/StagedProducts/Elevation/13/TIFF/historical"
TNM_METRE = "/StagedProducts/Elevation/1m/Projects"
TNM_EMPTY_MESSAGE = ("The offset is greater than the total number of results for this query. "
                     "No items returned.")
# 16 x 16 Float32 cells of 1/3600 degree in EPSG:4269 (NAD83), the north-west
# corner at 100 W 40.5 N, inside the 1 degree cell n41w100.
DEM_4269_ORIGIN = (-100.0, 40.5)
DEM_4269_NODATA = -999999.0


def tnm_cell(name):
    """The bounding box TNM lists for a 1 degree cell: 6 cells of overlap."""
    lat = int(name[1:3])
    lon = -int(name[4:7])
    margin = 6 / 3600
    return {"minX": lon - margin, "maxX": lon + 1 + margin, "minY": lat - 1 - margin,
            "maxY": lat + margin}


def tnm_item(source_id, title, url, published, updated, size, box, **drop):
    item = {
        "sourceId": source_id, "title": title, "publicationDate": published,
        "lastUpdated": updated, "sizeInBytes": size, "downloadURL": BASE_PLACEHOLDER + url,
        "boundingBox": box, "format": "GeoTIFF",
        "metaUrl": BASE_PLACEHOLDER + "/catalog/item/" + source_id,
        "extent": "1 x 1 degree" if "/1m/" not in url else "10000 x 10000 meter",
    }
    for key in drop:
        del item[key]
    return item


def tnm_one(source_id, cell, date, published, updated, size, **drop):
    return tnm_item(source_id, f"USGS 1 Arc Second {cell} {date}",
                    f"{TNM_ONE}/{cell}/USGS_1_{cell}_{date}.tif", published, updated, size,
                    tnm_cell(cell), **drop)


def tnm_page(total, items, errors=(), messages=None):
    if messages is None:
        messages = [f"Retrieved {total} item(s) Retrieved (1 through 50)"]
    return (dumps({"total": total, "items": items, "errors": list(errors),
                   "messages": messages}) + "\n").encode()


# --- Expected facts: literals, never computed from the output --------------

SPEC = {
    "vector/places-v1.geojson": {
        "kind": "vector", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 8, "unique_ids": 6, "duplicate_ids": ["E"], "missing_id_count": 1,
            "extent": [10.01, 50.01, 10.12, 50.07],
            "snapshot_id": "sha256:7125621074155f409f89ee25497e119d31516300a8a7fefee0d1a37bb4c695d8",
        },
    },
    "vector/places-v2.geojson": {
        "kind": "vector", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 9, "unique_ids": 7, "duplicate_ids": ["E"], "missing_id_count": 1,
            "extent": [10.008, 50.008, 10.12, 50.07],
            "changes": {
                "base": "vector/places-v1.geojson",
                "added": ["A.1", "A.2", "G"], "removed": ["A", "C"],
                "geometry_changed": ["B"], "split": {"A": ["A.1", "A.2"]},
                "properties_added": ["elevation_m"], "properties_renamed": {"class": "kind"},
            },
            "snapshot_id": "sha256:58da7001b51312239ee8b01d76501ba1f005a50df8487ec6727b474962a2acaf",
        },
    },
    "vector/dateline.geojson": {
        "kind": "vector", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 4, "unique_ids": 4, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [-180.0, -16.8, 180.0, -16.3],
            "snapshot_id": "sha256:b3f15b867edea281e61e9519816fe99d308df7798879faed13fdba3d9853c0c8",
        },
    },
    "vector/mixed-crs/places-4326.csv": {
        "kind": "table", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 3, "unique_ids": 3, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.005, 50.005, 10.025, 50.025],
            "snapshot_id": "sha256:44b2ce59dc88281fdda91e827377652c25f7b9c3de565525c487385e58067a73",
        },
    },
    "vector/mixed-crs/places-3857.csv": {
        "kind": "table", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {
            "feature_count": 3, "unique_ids": 3, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [1113751.51, 6447141.8, 1115977.9, 6450606.53],
            "snapshot_id": "sha256:b17f88f5b1250225d5b791e17f699f9339197187eff1f34332fdc21bdf0de55f",
        },
    },
    "aoi/polygon.geojson": {
        "kind": "aoi", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 1, "extent": [10.0, 50.0, 10.1, 50.08],
            "clip": {
                "vector/places-v1.geojson": {"polygon": 6, "bbox": 7},
                "vector/places-v2.geojson": {"polygon": 7, "bbox": 8},
            },
            "snapshot_id": "sha256:f717c53a374a36e96b6913d7570c6d8eb60c9ed99c092e7da5019f2bedcb13a9",
        },
    },
    "aoi/dateline.geojson": {
        "kind": "aoi", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 1, "extent": [-180.0, -18.0, 180.0, -15.0],
            "antimeridian_bounds": [179.0, -18.0, -179.0, -15.0],
            "clip": {"vector/dateline.geojson": {"polygon": 3, "bbox": 4}},
            "snapshot_id": "sha256:749561012e1bc5c0d0fe0bd37f4800c62c44dab50cc54b298e8a146ded4e8232",
        },
    },
    "pages/page-1.json": {
        "kind": "page", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 3, "unique_ids": 3, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.011, 50.011, 10.031, 50.031], "pages": 3, "number_matched": 7,
            "snapshot_id": "sha256:9f57592940ce1ae6c8fcc575d8dd8b9b0db8f9354474b34b6035edd5e39b1f0d",
        },
    },
    "pages/page-2.json": {
        "kind": "page", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 3, "unique_ids": 3, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.041, 50.041, 10.061, 50.061], "pages": 3, "number_matched": 7,
            "snapshot_id": "sha256:3ee4bfdc8d10afbd826247696e879d810aae50408d18245a0bc33140bcab090c",
        },
    },
    "pages/page-3.json": {
        "kind": "page", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 1, "unique_ids": 1, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.071, 50.071, 10.071, 50.071], "pages": 3, "number_matched": 7,
            "snapshot_id": "sha256:228c48e3cfcdbae2160f09df04cc46da6d53e635af49ceff42de8cff68768a61",
        },
    },
    "raster/dem-nodata.tif": {
        "kind": "raster", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "extent": [10.0, 50.0, 10.08, 50.08], "nodata": -9999.0, "nodata_count": 4,
            "value_range": [101.0, 176.0], "vertical_unit": "metre",
            "snapshot_id": "sha256:30c9f630720aeab1ff1891dc7b42c0d27bb51cf4e24eaf1ac8f000cb58feea04",
        },
    },
    "raster/dem-3857-ft.tif": {
        "kind": "raster", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {
            "extent": [1113000.0, 6448000.0, 1115000.0, 6450000.0], "nodata_count": 0,
            "value_range": [1000.0, 1077.0], "vertical_unit": "foot",
            "snapshot_id": "sha256:2aec49c6936979d649f8811949a25bbe57ac725810922ead74d5bf445e8e14aa",
        },
    },
    "tiles/terrarium/1/0/0.png": {
        "kind": "tile", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {"extent": [-HALF, 0.0, 0.0, HALF], "value_range": [100.0, 100.0],
                     "snapshot_id": "sha256:50a4fe629a73e9539c2a2d10d6682bdb5f8b1003e7d658912114b2c8326d9579"},
    },
    "tiles/terrarium/1/1/0.png": {
        "kind": "tile", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {"extent": [0.0, 0.0, HALF, HALF], "value_range": [-12.5, -12.5],
                     "snapshot_id": "sha256:86ec11408485f6df48c935c0bca0982638b742b4e081ecda9772d7c525d716e5"},
    },
    "tiles/terrarium/2/0/0.png": {
        "kind": "tile", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {"extent": [-HALF, QUARTER, -QUARTER, HALF], "value_range": [200.25, 200.25],
                     "snapshot_id": "sha256:c9c416e27c17a7caa19dbf29a605eb9faeb3ccc7c909b492fe766a9ee6a39259"},
    },
    "tiles/terrarium/2/1/0.png": {
        "kind": "tile", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {"extent": [-QUARTER, QUARTER, 0.0, HALF], "value_range": [210.0, 210.0],
                     "snapshot_id": "sha256:c616ba9ef21f74f6ffa6bcd42436d0142b8b684c9530c7b6102063169a6d3db0"},
    },
    "tiles/terrarium/2/0/1.png": {
        "kind": "tile", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {"extent": [-HALF, 0.0, -QUARTER, QUARTER], "value_range": [220.0, 220.0],
                     "snapshot_id": "sha256:0e176daeef956c63fe6e7a26880e73a48147631e1be18f1f6734b972f5cd23d5"},
    },
    "tiles/terrarium/2/1/1.png": {
        "kind": "tile", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {"extent": [-QUARTER, 0.0, 0.0, QUARTER], "value_range": [230.0, 230.0],
                     "snapshot_id": "sha256:2432d29c961f83a48ee2c38bd5c2b5d715ff83d4db598a6803ea720ef076afef"},
    },
    "tiles/vector/0/0/0.mvt": {
        "kind": "tile", "crs": "EPSG:3857", "axis_order": "x_y",
        "expected": {
            "feature_count": 3, "unique_ids": 3, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [-QUARTER, 0.0, QUARTER, QUARTER],
            "snapshot_id": "sha256:12ffe8b7a226ebf8c4e458b69167e925262fec434d11cf617750c9168ff3afc5",
        },
    },
    "vector/overture/part-0.parquet": {
        "kind": "vector", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 8, "unique_ids": 8, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.01, 50.01, 10.19, 50.07],
            "footer_bytes": 1652,
            "row_groups": [
                {"rows": 5, "offset": 4, "bytes": 596, "bbox": [10.01, 50.01, 10.09, 50.06]},
                {"rows": 3, "offset": 33368, "bytes": 424, "bbox": [10.15, 50.03, 10.19, 50.07]},
            ],
            "columns": OVERTURE_COLUMNS,
            "geo": {"version": "1.1.0", "primary_column": "geometry", "columns": {"geometry": {
                "encoding": "WKB", "geometry_types": ["Point"], "bbox": [10.01, 50.01, 10.19, 50.07],
                "covering": {"bbox": {"xmin": ["bbox", "xmin"], "ymin": ["bbox", "ymin"],
                                      "xmax": ["bbox", "xmax"], "ymax": ["bbox", "ymax"]}}}}},
            "snapshot_id": "sha256:414e0e4240461a34e3b4ef9b9ee7fc3c542a9aa592d3476468eaff2d87503c21",
        },
    },
    "vector/overture/part-1.parquet": {
        "kind": "vector", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 2, "unique_ids": 2, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [20.01, 60.01, 20.02, 60.02],
            "footer_bytes": 1072,
            "row_groups": [
                {"rows": 2, "offset": 4, "bytes": 332, "bbox": [20.01, 60.01, 20.02, 60.02]},
            ],
            "columns": OVERTURE_COLUMNS,
            "geo": {"version": "1.1.0", "primary_column": "geometry", "columns": {"geometry": {
                "encoding": "WKB", "geometry_types": ["Point"], "bbox": [20.01, 60.01, 20.02, 60.02],
                "covering": {"bbox": {"xmin": ["bbox", "xmin"], "ymin": ["bbox", "ymin"],
                                      "xmax": ["bbox", "xmax"], "ymax": ["bbox", "ymax"]}}}}},
            "snapshot_id": "sha256:465699a4b527502dd556d4d71d3ea0cb0dc225c11abd85f59e5bb57e4686d737",
        },
    },
    # --- WFS 2.0.0 and OGC API Features (#349) --------------------------------
    "ogc/wfs-capabilities.xml": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {
            "version": "2.0.0", "feature_types": ["fx:places"], "default_crs": "urn:ogc:def:crs:EPSG::4326",
            "output_formats": ["application/gml+xml; version=3.2", "application/json"],
            "paging": True, "count_default": 2,
            "extent": [10.012, 50.012, 10.042, 50.042],
            "snapshot_id": "sha256:dff923b24eb8dbc30f6c26a51174d195e03069c3ce047eb5c4965e51072b7c56",
        },
    },
    "ogc/wfs-capabilities-1.1.0.xml": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {"version": "1.1.0", "feature_types": ["fx:places"],
                     "snapshot_id": "sha256:d562e21c867936eafffc853e5fa38796671da5f41d707e9c7932eab8ff24e01e"},
    },
    "ogc/wfs-describe.xsd": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {
            "columns": {"name": "xsd:string", "population": "xsd:int"},
            "geometry": "gml:PointPropertyType",
            "snapshot_id": "sha256:1fe0ef6f1111541173a33c2f417074af972abfabef06b57b17ab00293af0374f",
        },
    },
    "ogc/wfs-hits.xml": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {"number_matched": 4, "feature_count": 0, "snapshot_id": "sha256:f83f24a281c0bd9b5baddb2480f2b498224e9b6fbab02a8a2a9f04f4f7ec7024"},
    },
    "ogc/wfs-exception.xml": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {"exception_code": "InvalidParameterValue",
                     "exception_text": "TYPENAMES fx:nope does not exist",
                     "snapshot_id": "sha256:88398316638ac9f5a6797d07783e68973c06584c68dc1ba5a1c09f05578b86ca"},
    },
    "ogc/wfs-page-1.json": {
        "kind": "page", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 2, "unique_ids": 2, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.012, 50.012, 10.022, 50.022], "pages": 2, "number_matched": 4,
            "snapshot_id": "sha256:1809c57d54e0e48fc12a08884e4e2b0d0f6de8791d5d4fd9c43d2de15aae8089",
        },
    },
    "ogc/wfs-page-2.json": {
        "kind": "page", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "feature_count": 2, "unique_ids": 2, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.032, 50.032, 10.042, 50.042], "pages": 2, "number_matched": 4,
            "snapshot_id": "sha256:d8704a9cf7d53a8608a2a138c11f485c17fe652f6204a040f837bb074f30499f",
        },
    },
    "ogc/wfs-page-1.gml": {
        "kind": "page", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {
            "feature_count": 2, "unique_ids": 2, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.012, 50.012, 10.022, 50.022], "pages": 2, "number_matched": 4,
            "snapshot_id": "sha256:2a8d26cf7091bd11e6e5b252bed5958a0f2dc3e163e15a5aa1d3feb14fdb1288",
        },
    },
    "ogc/wfs-page-2.gml": {
        "kind": "page", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {
            "feature_count": 2, "unique_ids": 2, "duplicate_ids": [], "missing_id_count": 0,
            "extent": [10.032, 50.032, 10.042, 50.042], "pages": 2, "number_matched": 4,
            "snapshot_id": "sha256:eaf6a838f8c67ef70353862193122e624cbbd601339d0bf719244d55b6151ea5",
        },
    },
    "ogc/landing.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {"title": "Fixture features", "snapshot_id": "sha256:36b7acfd85de24a492f3f54d81935324447b33f03c92ec32ed2600e1ea9befb4"},
    },
    "ogc/conformance.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {"conforms": ["core", "geojson"], "snapshot_id": "sha256:e4826b10284c3ad4cc377a6d73f249971b0e63db890adb57fa8947b5df7834e7"},
    },
    "ogc/collections.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {"collections": ["places", "coverage"], "extent": [10.0, 50.0, 10.1, 50.08],
                     "snapshot_id": "sha256:dfe47d8f955c2bffb2b56ca45434e9115a1737d8734b0d15a80824ed79e2e890"},
    },
    "ogc/queryables.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {"columns": {"name": "string"}, "snapshot_id": "sha256:845c4949a8d1daf77f28ebbf53d6021a87782e89597c73a58765e524f58122c1"},
    },
    # --- STAC (#347) ---------------------------------------------------------
    "stac/api/landing.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'stac_version': '1.0.0', 'conforms': ['core', 'item-search', 'collections'], 'snapshot_id': 'sha256:ec5d0ab061fb69bce490d7fdfae7663793e721971365987b55b198926e9c0022'},
    },
    "stac/api/conformance.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'conforms': ['core', 'item-search', 'collections'], 'snapshot_id': 'sha256:e159b1114096c4e23e62fea54c20cf6d9b162509d694dadcce2b341ce38c82b2'},
    },
    "stac/api/collection-s2.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'collection': 's2-fixture', 'item_assets': ['blue', 'green', 'red', 'scl'], 'licence_link': 'https://example.org/fixture-terms', 'snapshot_id': 'sha256:2918eb0fc5ad1ce433b923416fbe56a71050d34e02d7d2bac9e2b134afb4c453'},
    },
    "stac/api/search-page-1.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'items': ['s2-32632', 's2-32633'], 'number_matched': 4, 'next': '{{base}}/stac/api/search?page=2', 'snapshot_id': 'sha256:5fe1413ded81086902f00b1ca99227107d6bf6bcace9232145af747da88a55b9'},
    },
    "stac/api/search-page-2.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'items': ['cloudy', 'partial'], 'number_matched': 4, 'next': None, 'snapshot_id': 'sha256:69e57fde806397706ff64f350e27b9dce67bc7da4728afe400d16217f3c4ddf8'},
    },
    "stac/api/search-malformed-next.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'items': ['s2-32632'], 'number_matched': 4, 'next_methods': ['GET', 'POST'], 'snapshot_id': 'sha256:2b4daf7cf3f6baac9c39ac1acf031b3e859db48381a871e57676d76dbd5093c4'},
    },
    "stac/static/catalog.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'children': ['./collection.json'], 'snapshot_id': 'sha256:4d563524b2bd0d81eb0ea6eeb066817b138e794cc4c57bb7b1bfde33ecb68205'},
    },
    "stac/static/collection.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'collection': 's2-fixture', 'item_links': ['../items/s2-32632.json', '../items/s2-32633.json'], 'snapshot_id': 'sha256:7d9fb318ae3b9d0fdda5956a2b15cd97295d58d8261ab94e3e7a9bd300daa77a'},
    },
    "stac/items/s2-32632.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'item': 's2-32632', 'epsg': 32632, 'cloud': 5.0, 'assets': ['red', 'green', 'blue', 'scl'], 'snapshot_id': 'sha256:07bc53ffd7b45b6341c01759252d6cc4639e4cff7a7fb505583111b9a87565de'},
    },
    "stac/items/s2-32633.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'item': 's2-32633', 'epsg': 32633, 'cloud': 12.0, 'assets': ['red', 'green', 'blue'], 'snapshot_id': 'sha256:06f92899f3d72e396ef923a5aff4a5708bf7093c4545231582ea3cd99e3b6bc5'},
    },
    "stac/items/partial.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'item': 'partial', 'epsg': 32632, 'cloud': 2.0, 'assets': ['red', 'green', 'blue'], 'snapshot_id': 'sha256:153d13fd2fcd6097a5e4381c790c8e1df5243b748becbd68b27213afb182c4dc'},
    },
    "stac/items/cloudy.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'item': 'cloudy', 'epsg': 32632, 'cloud': 80.0, 'assets': ['red', 'green', 'blue'], 'snapshot_id': 'sha256:5f6afb1cd9a42787403189210ae2b21581ac12fe6120c33fbc0fd1bbb2702540'},
    },
    "stac/items/missing-band.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'item': 'missing-band', 'epsg': 32632, 'cloud': 3.0, 'assets': ['red', 'blue'], 'snapshot_id': 'sha256:23955ab288683a2446c3e7aaa44cec8b3b7c5b2d984c2ad5d720c43462436002'},
    },
    "stac/items/signed.json": {
        "kind": "service", "crs": "OGC:CRS84", "axis_order": "lon_lat",
        "expected": {'item': 'signed', 'epsg': 32632, 'cloud': 4.0, 'assets': ['red', 'green', 'blue'], 'signed_query': 'X-Amz-Signature=fixture&X-Amz-Expires=3600', 'snapshot_id': 'sha256:18d6409dd5d2a2623419e5804126fea011c7daa62c90ef05ae2d67faa18c31a1'},
    },
    "stac/bands/s2-32632/B04.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [570000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [1001, 1119], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:05b4ab39ee08ba1e117e8ff9a733ac28f5247c04249dd26826b5306cf7cc1cbd'},
    },
    "stac/bands/s2-32632/B03.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [570000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [1301, 1419], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:25cd56970614e21a7f014d2407c21bd1e08b9c3b7491b221632d72a42ed1a393'},
    },
    "stac/bands/s2-32632/B02.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [570000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [1601, 1719], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:52b5128d5be1642afdc4277eac266abc499baeeafe616bd2e449e8264aef8bdd'},
    },
    "stac/bands/s2-32632/SCL.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [570000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 0, 'value_range': [4, 6], 'data_type': 'uint16', 'snapshot_id': 'sha256:8789c15fe974c1458b83d6ebe526eea40d6579f429aa8f631a2baeea2117a754'},
    },
    "stac/bands/s2-32633/B04.tif": {
        "kind": "raster", "crs": "EPSG:32633", "axis_order": "x_y",
        "expected": {'extent': [141000.0, 5549000.0, 151000.0, 5560000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [2001, 2109], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:e6f9004e7ec4bfe280f203803fd508fae68355c0b9ba6c515c6fa0a1c3715eed'},
    },
    "stac/bands/s2-32633/B03.tif": {
        "kind": "raster", "crs": "EPSG:32633", "axis_order": "x_y",
        "expected": {'extent': [141000.0, 5549000.0, 151000.0, 5560000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [2301, 2409], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:24db5e4d8e736b935a7e6ca7fb2b856194fb6b98a6a3dd94cf676261d102303f'},
    },
    "stac/bands/s2-32633/B02.tif": {
        "kind": "raster", "crs": "EPSG:32633", "axis_order": "x_y",
        "expected": {'extent': [141000.0, 5549000.0, 151000.0, 5560000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [2601, 2709], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:597f7ea6e8e7caade16d58aebbba072862d475d9aac281f347df74c3baa983ec'},
    },
    "stac/bands/partial/B04.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [575000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [3001, 3114], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:83aa9aba8e4de0a6eee88f82665de8c279f7281c61e8854a288e1165dda2d145'},
    },
    "stac/bands/partial/B03.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [575000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [3301, 3414], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:c026037450264bce012de869eef34bbeaef32a48e3fcd5b473562b56128c7bcb'},
    },
    "stac/bands/partial/B02.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [575000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [3601, 3714], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:31c4f046a7238049745c8c35c2d2f65298e540cd42445ca6a72e53c48abbe4a1'},
    },
    "stac/bands/cloudy/B04.tif": {
        "kind": "raster", "crs": "EPSG:32632", "axis_order": "x_y",
        "expected": {'extent': [570000.0, 5538000.0, 580000.0, 5550000.0], 'nodata': 0.0, 'nodata_count': 1, 'value_range': [4001, 4119], 'data_type': 'uint16', 'scale': 0.0001, 'offset': -0.1, 'snapshot_id': 'sha256:11e4bd5e3977d0216c4c0da3c8c0cdf6092d4b62284bc938460cc25037268bed'},
    },
    # --- The National Map products search (#354) ------------------------------
    "tnm/products-1as-page-1.json": {
        "kind": "service", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {"total": 3, "items": ["fx1as0000000000000000002", "fx1as0000000000000000001"],
                     "snapshot_id": "sha256:e0b26ffd852b17e642cb307b15832327e6ce23b15b2cb8c47e32f51236643363"},
    },
    "tnm/products-1as-page-2.json": {
        "kind": "service", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {"total": 3, "items": ["fx1as0000000000000000003"],
                     "snapshot_id": "sha256:3226b1cea41f2affb192bd3f7cd0ab8d809d905cfa7145e43514bd1ff22080ec"},
    },
    "tnm/products-mixed.json": {
        "kind": "service", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {"total": 4, "items": ["fx1as0000000000000000011", "fx13as000000000000000012",
                                           "fx1m00000000000000000013", "fx1m00000000000000000014"],
                     "snapshot_id": "sha256:69f8963bfc3929b2eb2d8a03faa42da698f4eb394d4360fd61ac90e87d614ce5"},
    },
    "tnm/products-missing.json": {
        "kind": "service", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {"total": 3, "items": ["fx1as0000000000000000021", "fx1as0000000000000000022",
                                           "fx1as0000000000000000023"],
                     "missing": {"fx1as0000000000000000021": "sizeInBytes",
                                 "fx1as0000000000000000022": "publicationDate",
                                 "fx1as0000000000000000023": "boundingBox"},
                     "snapshot_id": "sha256:b7d780dd18203a936e0a9a7967a25cca01c6e5a77ecab59db159df205e636ad5"},
    },
    "tnm/products-coastal.json": {
        "kind": "service", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {"total": 1, "items": ["fx1as0000000000000000031"],
                     "snapshot_id": "sha256:e1f125b1f680d61e9bbfa41a8ac11a8ed6f740954cb522ec154a036dca04d1b5"},
    },
    "tnm/products-empty.json": {
        "kind": "service", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {"total": 0, "items": [],
                     "message": "The offset is greater than the total number of results for this query. No items returned.",
                     "snapshot_id": "sha256:d72c2b5324c5622be7ab95504af80f0154156b57cf7739dd920d293322a3dbf9"},
    },
    "tnm/products-error.json": {
        "kind": "service", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {"total": 0, "items": [], "errors": 1, "snapshot_id": "sha256:de26f4396317413f4564cb030a82bfe5aa78b95459f3673d5609acf861dcedfd"},
    },
    "raster/dem-4269-1as.tif": {
        "kind": "raster", "crs": "EPSG:4269", "axis_order": "lon_lat",
        "expected": {
            "extent": [-100.0, 40.49555555555556, -99.99555555555555, 40.5], "nodata": -999999.0,
            "nodata_count": 0, "value_range": [1500.0, 1665.0], "vertical_unit": "metre",
            "snapshot_id": "sha256:9425d0835b6a307e2ef5c4ec3bfee2d7b9d1e4a17146041c8e26ff3e4bbe744d",
        },
    },
}

# --- Writers -----------------------------------------------------------------


def dumps(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def feature_collection(features, **members):
    """Sorted top-level keys; one feature per line."""
    body = {"type": "FeatureCollection", **members}
    parts = []
    for key in sorted(list(body) + ["features"]):
        if key == "features":
            lines = ",\n".join(dumps(f) for f in features)
            parts.append('"features":[\n' + lines + "\n]")
        else:
            parts.append(json.dumps(key) + ":" + dumps(body[key]))
    return ("{" + ",".join(parts) + "}\n").encode()


def point(lon, lat):
    return {"type": "Point", "coordinates": [lon, lat]}


def place_feature(pid, geometry, properties):
    feature = {"type": "Feature", "geometry": geometry, "properties": properties}
    if pid is not None:
        feature["id"] = pid
    return feature


def places_v1():
    return feature_collection([
        place_feature(pid, point(lon, lat), {"name": name, "class": cls, "population": pop})
        for pid, lon, lat, name, cls, pop in PLACES_V1
    ])


def places_v2():
    return feature_collection([
        place_feature(pid, point(lon, lat),
                      {"name": name, "kind": kind, "population": pop, "elevation_m": elev})
        for pid, lon, lat, name, kind, pop, elev in PLACES_V2
    ])


def dateline():
    return feature_collection([place_feature(pid, geom, {"name": name})
                               for pid, geom, name in DATELINE])


def aoi_polygon():
    return feature_collection([place_feature("aoi-u", {"type": "Polygon", "coordinates": [AOI_POLYGON]},
                                             {"name": "Concave valley AOI"})])


def aoi_dateline():
    return feature_collection([place_feature("aoi-dateline",
                                             {"type": "MultiPolygon", "coordinates": AOI_DATELINE},
                                             {"name": "Antimeridian AOI"})])


def csv_4326():
    rows = ["id,name,lon,lat"] + [f"{i},{n},{lon},{lat}" for i, n, lon, lat, _, _ in MIXED_CRS]
    return ("\n".join(rows) + "\n").encode()


def csv_3857():
    rows = ["id,name,x,y"] + [f"{i},{n},{x},{y}" for i, n, _, _, x, y in MIXED_CRS]
    return ("\n".join(rows) + "\n").encode()


def page(index):
    features = [place_feature(pid, point(lon, lat), {"name": f"Page place {pid}"})
                for pid, lon, lat in PAGES[index]]
    links = []
    if index + 1 < len(PAGES):
        links.append({"href": NEXT_PLACEHOLDER, "rel": "next", "type": "application/geo+json"})
    return feature_collection(features, links=links,
                              numberMatched=sum(len(p) for p in PAGES),
                              numberReturned=len(PAGES[index]))


# TIFF field types
SHORT, LONG, ASCII, DOUBLE = 3, 4, 2, 12
TYPE_SIZE = {SHORT: 2, LONG: 4, ASCII: 1, DOUBLE: 8}


def tiff(width, height, values, scale, tiepoint, geokeys, unit, nodata=None,
         sample_format=3, bits=32, value_scale=None, value_offset=None):
    """A little-endian, uncompressed, single-strip GeoTIFF: Float32 by
    default. With 16 bits, sample formats 1 and 2 write UInt16 and
    Int16 respectively. value_scale and value_offset are GDAL metadata."""
    fmt = {(3, 32): "<f", (1, 16): "<H", (2, 16): "<h"}[(sample_format, bits)]
    pixels = b"".join(struct.pack(fmt, v) for v in values)
    assert len(pixels) == width * height * bits // 8
    items = []
    if unit is not None:
        items.append(f'<Item name="UNITTYPE" sample="0" role="unittype">{unit}</Item>')
    if value_offset is not None:
        items.append(f'<Item name="OFFSET" sample="0" role="offset">{value_offset!r}</Item>')
    if value_scale is not None:
        items.append(f'<Item name="SCALE" sample="0" role="scale">{value_scale!r}</Item>')
    metadata = ("<GDALMetadata>\n" + "".join(f"  {i}\n" for i in items)
                + "</GDALMetadata>\n").encode() + b"\0"
    entries = [
        (256, SHORT, [width]),
        (257, SHORT, [height]),
        (258, SHORT, [bits]),
        (259, SHORT, [1]),
        (262, SHORT, [1]),
        (273, LONG, None),  # StripOffsets, filled below
        (277, SHORT, [1]),
        (278, SHORT, [height]),
        (279, LONG, [len(pixels)]),
        (284, SHORT, [1]),
        (339, SHORT, [sample_format]),
        (33550, DOUBLE, scale),
        (33922, DOUBLE, tiepoint),
        (34735, SHORT, geokeys),
        (42112, ASCII, metadata),
    ]
    if nodata is not None:
        entries.append((42113, ASCII, (repr(nodata).removesuffix(".0")).encode() + b"\0"))
    return encode_tiff(entries, pixels)


def encode_tiff(entries, pixels):
    ifd_offset = 8
    ifd_size = 2 + 12 * len(entries) + 4
    data_offset = ifd_offset + ifd_size
    out_of_line = bytearray()
    encoded = []
    for tag, kind, value in entries:
        if value is None:
            encoded.append((tag, kind, 1, None))
            continue
        if kind == ASCII:
            raw = bytes(value)
            count = len(raw)
        else:
            fmt = {SHORT: "<H", LONG: "<I", DOUBLE: "<d"}[kind]
            raw = b"".join(struct.pack(fmt, v) for v in value)
            count = len(value)
        encoded.append((tag, kind, count, raw))
    # Lay out values that do not fit in four bytes, word aligned.
    placed = []
    for tag, kind, count, raw in encoded:
        if raw is not None and len(raw) > 4:
            if len(out_of_line) % 2:
                out_of_line += b"\0"
            placed.append((tag, kind, count, raw, data_offset + len(out_of_line)))
            out_of_line += raw
        else:
            placed.append((tag, kind, count, raw, None))
    if len(out_of_line) % 2:
        out_of_line += b"\0"
    strip_offset = data_offset + len(out_of_line)
    ifd = bytearray(struct.pack("<H", len(placed)))
    for tag, kind, count, raw, offset in placed:
        if tag == 273:
            raw = struct.pack("<I", strip_offset)
        if offset is None:
            ifd += struct.pack("<HHI", tag, kind, count) + raw.ljust(4, b"\0")
        else:
            ifd += struct.pack("<HHII", tag, kind, count, offset)
    ifd += struct.pack("<I", 0)
    assert len(ifd) == ifd_size
    return b"II*\0" + struct.pack("<I", ifd_offset) + bytes(ifd) + bytes(out_of_line) + pixels


def regional_smoke_grids():
    """Test-owned crops matching the two regional raster import tests (#1165)."""
    geographic = [1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326]
    projected = [1, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, 6933]
    return {
        "synthetic-mapbiomas.tif": tiff(2, 2, [3, 33, 3, 33], [0.00027, 0.00027, 0],
                                        [0, 0, 0, -51, -19, 0], geographic, None,
                                        sample_format=1, bits=16),
        # Zero observations is valid. Only -999 means missing.
        "synthetic-deafrica.tif": tiff(2, 2, [0, 9, 32767, -999], [30, 30, 0],
                                       [0, 0, 0, 2000000, 100000, 0], projected, None,
                                       nodata=-999, sample_format=2, bits=16),
    }


def worldcover_smoke_tile():
    """Synthetic v200 N39W108. Only one 512² block of the 36,000² grid exists."""
    side = 512
    across = (36000 + side - 1) // side
    x, y = 30000, 24000  # (-105.5, 40), on native-grid boundaries.
    block = bytearray(side * side)
    for row in range(12):
        start = (y % side - 6 + row) * side + x % side - 6
        left, right = (10, 30) if row < 6 else (50, 80)
        block[start:start + 12] = bytes([left] * 6 + [right] * 6)
    pixels = zlib.compress(block)
    offsets = [0] * (across * across)
    sizes = [0] * len(offsets)
    index = (y // side) * across + x // side
    sizes[index] = len(pixels)
    colors = {10: "006400", 20: "ffbb22", 30: "ffff4c", 40: "f096ff", 50: "fa0000",
              60: "b4b4b4", 70: "f0f0f0", 80: "0064c8", 90: "0096a0", 95: "00cf75", 100: "fae6a0"}
    palette = [0] * 768
    for code, rgb in colors.items():
        for component, value in enumerate(bytes.fromhex(rgb)):
            palette[component * 256 + code] = value * 257
    attrs = {"product_type": "LandCover Map", "product_tile": "N39W108", "product_version": "V2.0.0",
             "algorithm_version": "V2.0.0", "time_start": "2021-01-01T00:00:00Z", "time_end": "2021-12-31T23:59:59Z"}
    items = "".join(f'<Item name="{key}">{value}</Item>' for key, value in attrs.items())
    entries = [
        (256, SHORT, [36000]), (257, SHORT, [36000]), (258, SHORT, [8]),
        (259, SHORT, [8]), (262, SHORT, [3]), (277, SHORT, [1]), (284, SHORT, [1]),
        (320, SHORT, palette), (322, SHORT, [side]), (323, SHORT, [side]),
        (324, LONG, offsets), (325, LONG, sizes), (339, SHORT, [1]),
        (33550, DOUBLE, [1 / 12000, 1 / 12000, 0]), (33922, DOUBLE, [0, 0, 0, -108, 42, 0]),
        (34735, SHORT, [1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326]),
        (42112, ASCII, f"<GDALMetadata>{items}</GDALMetadata>".encode() + b"\0"),
        (42113, ASCII, b"0\0"),
    ]
    offsets[index] = len(encode_tiff(entries, b""))
    return encode_tiff(entries, pixels)


def dem_nodata():
    values = [DEM_NODATA if (r, c) in DEM_NODATA_CELLS else 100.0 + 10 * r + c
              for r in range(8) for c in range(8)]
    # GTModelType geographic, RasterType PixelIsArea, GeographicType 4326.
    geokeys = [1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4326]
    return tiff(8, 8, values, [0.01, 0.01, 0.0], [0.0, 0.0, 0.0, 10.0, 50.08, 0.0],
                geokeys, "metre", nodata=DEM_NODATA)


def dem_3857_ft():
    values = [1000.0 + 10 * r + c for r in range(8) for c in range(8)]
    # GTModelType projected, RasterType PixelIsArea, ProjectedCSType 3857.
    geokeys = [1, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, 3857]
    return tiff(8, 8, values, [250.0, 250.0, 0.0], [0.0, 0.0, 0.0, 1113000.0, 6450000.0, 0.0],
                geokeys, "foot")


def png_chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def stored_zlib(raw):
    """zlib stream of stored deflate blocks: no compressor, no version drift."""
    out = bytearray(b"\x78\x01")
    blocks = [raw[i:i + 65535] for i in range(0, len(raw), 65535)] or [b""]
    for i, block in enumerate(blocks):
        out.append(1 if i == len(blocks) - 1 else 0)
        out += struct.pack("<HH", len(block), len(block) ^ 0xFFFF)
        out += block
    out += struct.pack(">I", zlib.adler32(raw))
    return bytes(out)


def terrarium_rgb(height):
    value = height + 32768.0
    r = int(value // 256)
    g = int(value) % 256
    b = int(round((value - math.floor(value)) * 256))
    return bytes([r, g, b])


def terrarium_png(height):
    row = b"\0" + terrarium_rgb(height) * TILE_PX
    raw = row * TILE_PX
    ihdr = struct.pack(">IIBBBBB", TILE_PX, TILE_PX, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", ihdr) + png_chunk(b"IDAT", stored_zlib(raw))
            + png_chunk(b"IEND", b""))


def varint(n):
    out = bytearray()
    while True:
        byte = n & 0x7F
        n >>= 7
        if n:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def field(number, wire, payload):
    key = varint(number << 3 | wire)
    if wire == 2:
        return key + varint(len(payload)) + payload
    return key + payload


def zigzag(n):
    return (n << 1) ^ (n >> 31)


def mvt():
    keys = ["provider_id", "name"]
    values = []
    features = b""
    for index, (pid, name, x, y) in enumerate(MVT_FEATURES):
        tags = []
        for key_index, text in enumerate([pid, name]):
            values.append(text)
            tags += [key_index, len(values) - 1]
        geometry = [9, zigzag(x), zigzag(y)]  # MoveTo(1)
        feature = (field(1, 0, varint(index + 1))
                   + field(2, 2, b"".join(varint(t) for t in tags))
                   + field(3, 0, varint(1))
                   + field(4, 2, b"".join(varint(g) for g in geometry)))
        features += field(2, 2, feature)
    layer = (field(15, 0, varint(2)) + field(1, 2, b"places") + features
             + b"".join(field(3, 2, k.encode()) for k in keys)
             + b"".join(field(4, 2, field(1, 2, v.encode())) for v in values)
             + field(5, 0, varint(4096)))
    return field(3, 2, layer)



# --- GeoParquet (Overture-shaped, #340) ---------------------------------------
# A minimal Parquet writer: Thrift compact protocol, PLAIN encoding, no
# compression, data page v1, a required-only schema (so no definition or
# repetition levels), min_value/max_value statistics on every leaf.

T_TRUE, T_FALSE, T_I16, T_I32, T_I64, T_BINARY, T_LIST, T_STRUCT = 1, 2, 4, 5, 6, 8, 9, 12
PQ_FLOAT, PQ_DOUBLE, PQ_BYTE_ARRAY = 4, 5, 6


def zz(n):
    return (n << 1) ^ (n >> 63)


class Thrift:
    """Thrift compact encoding of one struct, field by field."""

    def __init__(self):
        self.out = bytearray()
        self.last = [0]

    def header(self, fid, kind):
        delta = fid - self.last[-1]
        if 0 < delta <= 15:
            self.out.append(delta << 4 | kind)
        else:
            self.out.append(kind)
            self.out += varint(zz(fid))
        self.last[-1] = fid

    def i32(self, fid, value):
        self.header(fid, T_I32)
        self.out += varint(zz(value))
        return self

    def i64(self, fid, value):
        self.header(fid, T_I64)
        self.out += varint(zz(value))
        return self

    def binary(self, fid, value):
        value = value.encode() if isinstance(value, str) else value
        self.header(fid, T_BINARY)
        self.out += varint(len(value)) + value
        return self

    def struct(self, fid, inner):
        self.header(fid, T_STRUCT)
        self.out += inner.end()
        return self

    def list(self, fid, kind, items):
        self.header(fid, T_LIST)
        n = len(items)
        self.out += bytes([n << 4 | kind]) if n < 15 else bytes([0xF0 | kind]) + varint(n)
        for item in items:
            if kind == T_STRUCT:
                self.out += item.end()
            elif kind == T_BINARY:
                item = item.encode() if isinstance(item, str) else item
                self.out += varint(len(item)) + item
            else:
                self.out += varint(zz(item))
        return self

    def end(self):
        return bytes(self.out) + b"\0"


def wkb_point(lon, lat):
    return struct.pack("<BIdd", 1, 1, lon, lat)


def overture_leaves(rows):
    """(path, physical type, PLAIN values, [min, max] statistics bytes) per leaf."""
    def text(values):
        raw = [v.encode() for v in values]
        return b"".join(struct.pack("<I", len(v)) + v for v in raw), [min(raw), max(raw)]

    def binary(values):
        return b"".join(struct.pack("<I", len(v)) + v for v in values), [min(values), max(values)]

    def f32(values):
        return b"".join(struct.pack("<f", v) for v in values), [struct.pack("<f", min(values)),
                                                                struct.pack("<f", max(values))]

    def f64(values):
        return b"".join(struct.pack("<d", v) for v in values), [struct.pack("<d", min(values)),
                                                                struct.pack("<d", max(values))]

    lons = [r[1] for r in rows]
    lats = [r[2] for r in rows]
    return [
        ("id", PQ_BYTE_ARRAY) + text([r[0] for r in rows]),
        ("geometry", PQ_BYTE_ARRAY) + binary([wkb_point(r[1], r[2]) for r in rows]),
        ("bbox.xmin", PQ_FLOAT) + f32(lons),
        ("bbox.xmax", PQ_FLOAT) + f32(lons),
        ("bbox.ymin", PQ_FLOAT) + f32(lats),
        ("bbox.ymax", PQ_FLOAT) + f32(lats),
        ("names.primary", PQ_BYTE_ARRAY) + text([r[3] for r in rows]),
        ("taxonomy.primary", PQ_BYTE_ARRAY) + text([r[4] for r in rows]),
        ("confidence", PQ_DOUBLE) + f64([r[5] for r in rows]),
    ]


def overture_schema():
    def leaf(name, kind, utf8=False):
        t = Thrift().i32(1, kind).i32(3, 0).binary(4, name)
        if utf8:
            t.i32(6, 0).struct(10, Thrift().struct(1, Thrift()))
        return t

    def group(name, children):
        return Thrift().i32(3, 0).binary(4, name).i32(5, children)

    return [
        Thrift().binary(4, "schema").i32(5, 6),
        leaf("id", PQ_BYTE_ARRAY, True),
        leaf("geometry", PQ_BYTE_ARRAY),
        group("bbox", 4),
        leaf("xmin", PQ_FLOAT), leaf("xmax", PQ_FLOAT), leaf("ymin", PQ_FLOAT), leaf("ymax", PQ_FLOAT),
        group("names", 1), leaf("primary", PQ_BYTE_ARRAY, True),
        group("taxonomy", 1), leaf("primary", PQ_BYTE_ARRAY, True),
        leaf("confidence", PQ_DOUBLE),
    ]


def overture_geo(groups):
    lons = [r[1] for g in groups for r in g]
    lats = [r[2] for g in groups for r in g]
    covering = {k: ["bbox", k] for k in ("xmin", "ymin", "xmax", "ymax")}
    return dumps({"version": "1.1.0", "primary_column": "geometry", "columns": {"geometry": {
        "encoding": "WKB", "geometry_types": ["Point"],
        "bbox": [min(lons), min(lats), max(lons), max(lats)],
        "covering": {"bbox": covering}}}})


def overture_part(groups):
    """A GeoParquet file with one row group per entry of `groups`, each
    followed by OVERTURE_GAP unused bytes."""
    out = bytearray(b"PAR1")
    row_groups = []
    for rows in groups:
        start = len(out)
        chunks = []
        for path, kind, data, (low, high) in overture_leaves(rows):
            stats = Thrift().binary(5, high).binary(6, low).i64(3, 0)
            page = Thrift().i32(1, 0).i32(2, len(data)).i32(3, len(data)).struct(
                5, Thrift().i32(1, len(rows)).i32(2, 0).i32(3, 3).i32(4, 3)).end()
            offset = len(out)
            out += page + data
            size = len(page) + len(data)
            meta = (Thrift().i32(1, kind).list(2, T_I32, [0]).list(3, T_BINARY, path.split("."))
                    .i32(4, 0).i64(5, len(rows)).i64(6, size).i64(7, size).i64(9, offset)
                    .struct(12, stats))
            chunks.append((Thrift().i64(2, offset).struct(3, meta), size))
        span = len(out) - start
        row_groups.append(Thrift().list(1, T_STRUCT, [c for c, _ in chunks]).i64(2, span)
                          .i64(3, len(rows)).i64(5, start).i64(6, span).i32(7, len(row_groups)))
        out += bytes(OVERTURE_GAP)
    orders = [Thrift().struct(1, Thrift()) for _ in OVERTURE_COLUMNS]
    footer = (Thrift().i32(1, 1).list(2, T_STRUCT, overture_schema())
              .i64(3, sum(len(g) for g in groups)).list(4, T_STRUCT, row_groups)
              .list(5, T_STRUCT, [Thrift().binary(1, "geo").binary(2, overture_geo(groups))])
              .binary(6, "scripts/catalog-fixtures.py").list(7, T_STRUCT, orders).end())
    return bytes(out + footer + struct.pack("<I", len(footer)) + b"PAR1")


def overture_part0():
    return overture_part(OVERTURE_PART0)


def overture_part1():
    return overture_part(OVERTURE_PART1)


SERVICE_NS = 'xmlns:wfs="http://www.opengis.net/wfs/2.0" xmlns:gml="http://www.opengis.net/gml/3.2" ' \
    'xmlns:ows="http://www.opengis.net/ows/1.1" xmlns:fx="http://example.invalid/fixture"'


def wfs_capabilities(version="2.0.0"):
    """A minimal WFS capabilities document; {{base}} is the service URL."""
    formats = "".join(f"<ows:Value>{f}</ows:Value>" for f in
                      ["application/gml+xml; version=3.2", "application/json"])
    lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        f'<wfs:WFS_Capabilities version="{version}" {SERVICE_NS}>',
        "<ows:ServiceIdentification><ows:Title>Fixture WFS</ows:Title>"
        "<ows:ServiceType>WFS</ows:ServiceType>"
        f"<ows:ServiceTypeVersion>{version}</ows:ServiceTypeVersion>"
        "<ows:Fees>none</ows:Fees><ows:AccessConstraints>none</ows:AccessConstraints>"
        "</ows:ServiceIdentification>",
        "<ows:OperationsMetadata>",
        '<ows:Operation name="GetFeature"><ows:DCP><ows:HTTP><ows:Get xlink:href="{{base}}" '
        'xmlns:xlink="http://www.w3.org/1999/xlink"/></ows:HTTP></ows:DCP>'
        f'<ows:Parameter name="outputFormat"><ows:AllowedValues>{formats}</ows:AllowedValues></ows:Parameter>'
        f'<ows:Constraint name="CountDefault"><ows:NoValues/><ows:DefaultValue>{SERVICE_PAGE_SIZE}</ows:DefaultValue></ows:Constraint>'
        "</ows:Operation>",
        '<ows:Constraint name="ImplementsResultPaging"><ows:NoValues/><ows:DefaultValue>TRUE</ows:DefaultValue></ows:Constraint>',
        "</ows:OperationsMetadata>",
        "<wfs:FeatureTypeList><wfs:FeatureType><wfs:Name>fx:places</wfs:Name>"
        "<wfs:Title>Fixture service places</wfs:Title><wfs:Abstract>Four synthetic points.</wfs:Abstract>"
        "<wfs:DefaultCRS>urn:ogc:def:crs:EPSG::4326</wfs:DefaultCRS>"
        "<ows:WGS84BoundingBox><ows:LowerCorner>10.012 50.012</ows:LowerCorner>"
        "<ows:UpperCorner>10.042 50.042</ows:UpperCorner></ows:WGS84BoundingBox>"
        "</wfs:FeatureType></wfs:FeatureTypeList>",
        "</wfs:WFS_Capabilities>",
    ]
    if version != "2.0.0":
        lines[1] = (f'<WFS_Capabilities version="{version}" xmlns="http://www.opengis.net/wfs" '
                    'xmlns:ows="http://www.opengis.net/ows">')
        lines[-1] = "</WFS_Capabilities>"
        lines[2:-2] = ["<FeatureTypeList><FeatureType><Name>fx:places</Name></FeatureType></FeatureTypeList>"]
        lines.pop(-2)
    return ("\n".join(lines) + "\n").encode()


def wfs_describe():
    return ("""<?xml version="1.0" encoding="UTF-8"?>
<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:gml="http://www.opengis.net/gml/3.2" xmlns:fx="http://example.invalid/fixture" targetNamespace="http://example.invalid/fixture" elementFormDefault="qualified">
<xsd:element name="places" type="fx:placesType" substitutionGroup="gml:AbstractFeature"/>
<xsd:complexType name="placesType"><xsd:complexContent><xsd:extension base="gml:AbstractFeatureType"><xsd:sequence>
<xsd:element name="geom" type="gml:PointPropertyType" minOccurs="0"/>
<xsd:element name="name" type="xsd:string" minOccurs="0"/>
<xsd:element name="population" type="xsd:int" minOccurs="0"/>
</xsd:sequence></xsd:extension></xsd:complexContent></xsd:complexType>
</xsd:schema>
""").encode()


def wfs_hits():
    return ('<?xml version="1.0" encoding="UTF-8"?>\n'
            f'<wfs:FeatureCollection {SERVICE_NS} numberMatched="{len(SERVICE_PLACES)}" '
            'numberReturned="0" timeStamp="2026-10-21T00:00:00Z"/>\n').encode()


def wfs_exception():
    return ("""<?xml version="1.0" encoding="UTF-8"?>
<ows:ExceptionReport xmlns:ows="http://www.opengis.net/ows/1.1" version="2.0.0">
<ows:Exception exceptionCode="InvalidParameterValue" locator="typenames">
<ows:ExceptionText>TYPENAMES fx:nope does not exist</ows:ExceptionText>
</ows:Exception>
</ows:ExceptionReport>
""").encode()


def service_rows(index):
    return SERVICE_PLACES[index * SERVICE_PAGE_SIZE:(index + 1) * SERVICE_PAGE_SIZE]


def wfs_page_json(index):
    features = [{"type": "Feature", "id": fid, "geometry": point(lon, lat),
                 "properties": {"name": name, "population": pop}}
                for fid, lon, lat, name, pop in service_rows(index)]
    return feature_collection(features, numberMatched=len(SERVICE_PLACES),
                              numberReturned=len(features))


def wfs_page_gml(index):
    rows = service_rows(index)
    members = "\n".join(
        f'<wfs:member><fx:places gml:id="{fid}"><fx:geom><gml:Point gml:id="g{fid}" '
        f'srsName="urn:ogc:def:crs:EPSG::4326"><gml:pos>{lat} {lon}</gml:pos></gml:Point></fx:geom>'
        f"<fx:name>{name}</fx:name><fx:population>{pop}</fx:population></fx:places></wfs:member>"
        for fid, lon, lat, name, pop in rows)
    return ('<?xml version="1.0" encoding="UTF-8"?>\n'
            f'<wfs:FeatureCollection {SERVICE_NS} numberMatched="{len(SERVICE_PLACES)}" '
            f'numberReturned="{len(rows)}" timeStamp="2026-10-21T00:00:00Z">\n'
            f"{members}\n</wfs:FeatureCollection>\n").encode()


def ogc_landing():
    return (dumps({
        "title": "Fixture features",
        "description": "A synthetic OGC API Features service (#349).",
        "links": [
            {"rel": "self", "type": "application/json", "href": BASE_PLACEHOLDER},
            {"rel": "conformance", "type": "application/json", "href": BASE_PLACEHOLDER + "/conformance"},
            {"rel": "data", "type": "application/json", "href": BASE_PLACEHOLDER + "/collections"},
        ],
    }) + "\n").encode()


def ogc_conformance():
    return (dumps({"conformsTo": [
        "http://www.opengis.net/spec/ogcapi-features-1/1.0/conf/core",
        "http://www.opengis.net/spec/ogcapi-features-1/1.0/conf/geojson",
    ]}) + "\n").encode()


def ogc_collections():
    return (dumps({"collections": [
        {"id": "places", "title": "Fixture service places", "itemType": "feature",
         "description": "Seven synthetic points in pages of three.", "keywords": ["fixture"],
         "extent": {"spatial": {"bbox": [[10.0, 50.0, 10.1, 50.08]],
                                "crs": "http://www.opengis.net/def/crs/OGC/1.3/CRS84"}},
         "links": []},
        {"id": "coverage", "title": "A coverage", "itemType": "coverage", "links": []},
    ], "links": []}) + "\n").encode()


def ogc_queryables():
    return (dumps({"type": "object", "title": "Fixture service places", "properties": {
        "geometry": {"format": "geometry-any", "x-ogc-role": "primary-geometry"},
        "name": {"title": "name", "type": "string"},
    }}) + "\n").encode()


# --- STAC (#347) --------------------------------------------------------------
#
# A STAC API (two search pages, a malformed next link) and a static catalog
# of one Sentinel-2-like collection over the conformance AOI
# (10.0..10.1 E, 50.0..50.08 N, UTM 32N), with tiny UInt16 band files at a
# synthetic 1000 m: raw values with GDAL_NODATA 0 and GDAL scale/offset
# metadata matching the items' raster:bands. Hrefs use {{base}}.

STAC_RES = 1000.0
STAC_SCALE = 0.0001
STAC_OFFSET = -0.1
# item id -> (epsg, x0, y0, width, height, cloud, datetime, own band files,
# extra); an item's assets are STAC_ASSETS[item] (default: its own files).
STAC_ITEMS = {
    "s2-32632": (32632, 570000.0, 5550000.0, 10, 12, 5.0, "2026-08-01T10:00:00Z",
                 ("B04", "B03", "B02", "SCL"), {}),
    "s2-32633": (32633, 141000.0, 5560000.0, 10, 11, 12.0, "2026-08-03T10:00:00Z",
                 ("B04", "B03", "B02"), {}),
    "partial": (32632, 575000.0, 5550000.0, 5, 12, 2.0, "2026-07-20T10:00:00Z",
                ("B04", "B03", "B02"), {}),
    "cloudy": (32632, 570000.0, 5550000.0, 10, 12, 80.0, "2026-08-20T10:00:00Z",
               ("B04",), {}),
    "missing-band": (32632, 570000.0, 5550000.0, 10, 12, 3.0, "2026-08-05T10:00:00Z",
                     (), {}),
    "signed": (32632, 570000.0, 5550000.0, 10, 12, 4.0, "2026-08-10T10:00:00Z",
               (), {"signed": True}),
}
# Which band files an item's assets point at: (item, band) -> (file item, band).
STAC_FILES = {
    ("cloudy", "B03"): ("s2-32632", "B03"),
    ("cloudy", "B02"): ("s2-32632", "B02"),
    ("missing-band", "B04"): ("s2-32632", "B04"),
    ("missing-band", "B02"): ("s2-32632", "B02"),
    ("signed", "B04"): ("s2-32632", "B04"),
    ("signed", "B03"): ("s2-32632", "B03"),
    ("signed", "B02"): ("s2-32632", "B02"),
}
STAC_ASSETS = {
    "cloudy": ("B04", "B03", "B02"),
    "missing-band": ("B04", "B02"),
    "signed": ("B04", "B03", "B02"),
}
STAC_COMMON = {"B04": "red", "B03": "green", "B02": "blue"}
STAC_KEY = {"B04": "red", "B03": "green", "B02": "blue", "SCL": "scl"}
STAC_CONFORMANCE = [
    "https://api.stacspec.org/v1.0.0/core",
    "https://api.stacspec.org/v1.0.0/item-search",
    "https://api.stacspec.org/v1.0.0/collections",
]


def stac_band_value(item, band, row, col):
    """Raw UInt16 of a band pixel: distinct per item and band; 0 is nodata."""
    base = {"s2-32632": 1000, "s2-32633": 2000, "partial": 3000, "cloudy": 4000}[item]
    shift = {"B04": 0, "B03": 300, "B02": 600, "SCL": 0}[band]
    if band == "SCL":
        return 4 + (row + col) % 3
    # One nodata cell per band file, so nodata handling is exercised.
    if (row, col) == (0, 0):
        return 0
    return base + shift + 10 * row + col


def stac_band(item, band):
    epsg, x0, y0, w, h, *_ = STAC_ITEMS[item]
    values = [stac_band_value(item, band, r, c) for r in range(h) for c in range(w)]
    # GTModelType projected, RasterType PixelIsArea, ProjectedCSType epsg.
    geokeys = [1, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, epsg]
    scl = band == "SCL"
    return tiff(w, h, values, [STAC_RES, STAC_RES, 0.0], [0.0, 0.0, 0.0, x0, y0, 0.0],
                geokeys, None, nodata=0, sample_format=1, bits=16,
                value_scale=None if scl else STAC_SCALE,
                value_offset=None if scl else STAC_OFFSET)


def stac_band_files():
    files = {}
    for item, (_, _, _, _, _, _, _, bands, _) in STAC_ITEMS.items():
        for band in bands:
            files[f"stac/bands/{item}/{band}.tif"] = stac_band(item, band)
    return files


def stac_lonlat_bbox(item):
    """The item's lon/lat bbox, literal (computed once with PROJ and
    rounded outward to 1e-4 degrees)."""
    return STAC_BBOX[item]


STAC_BBOX = {
    "s2-32632": [9.9765, 49.9889, 10.1186, 50.0982],
    "s2-32633": [9.966, 49.9844, 10.1302, 50.0986],
    "partial": [10.0462, 49.9889, 10.1186, 50.0982],
    "cloudy": [9.9765, 49.9889, 10.1186, 50.0982],
    "missing-band": [9.9765, 49.9889, 10.1186, 50.0982],
    "signed": [9.9765, 49.9889, 10.1186, 50.0982],
}


def multihash(data):
    """`file:checksum`: sha2-256 multihash (0x12, 0x20) in hex."""
    return "1220" + hashlib.sha256(data).hexdigest()


def stac_item(item, bands_bytes):
    epsg, x0, y0, w, h, cloud, when, bands, extra = STAC_ITEMS[item]
    assets = {}
    for band in STAC_ASSETS.get(item, bands):
        src_item, src_band = STAC_FILES.get((item, band), (item, band))
        name = f"stac/bands/{src_item}/{src_band}.tif"
        href = BASE_PLACEHOLDER + "/" + name
        if extra.get("signed"):
            href += "?X-Amz-Signature=fixture&X-Amz-Expires=3600"
        asset = {
            "href": href,
            "type": "image/tiff; application=geotiff; profile=cloud-optimized",
            "roles": ["data"],
            "file:checksum": multihash(bands_bytes[name]),
            "file:size": len(bands_bytes[name]),
        }
        if band == "SCL":
            asset["raster:bands"] = [{"data_type": "uint8", "nodata": 0}]
        else:
            asset["title"] = f"{STAC_COMMON[band].title()} ({band})"
            asset["eo:bands"] = [{"name": band, "common_name": STAC_COMMON[band]}]
            asset["raster:bands"] = [{"data_type": "uint16", "nodata": 0, "scale": STAC_SCALE,
                                      "offset": STAC_OFFSET, "spatial_resolution": STAC_RES}]
        assets[STAC_KEY[band]] = asset
    return {
        "type": "Feature",
        "stac_version": "1.0.0",
        "stac_extensions": [],
        "id": item,
        "collection": "s2-fixture",
        "bbox": stac_lonlat_bbox(item),
        "geometry": None,
        "properties": {"datetime": when, "eo:cloud_cover": cloud, "proj:epsg": epsg,
                       "processing:level": "L2A"},
        "assets": assets,
        "links": [
            {"rel": "self", "href": f"{BASE_PLACEHOLDER}/stac/items/{item}.json"},
            {"rel": "collection", "href": f"{BASE_PLACEHOLDER}/stac/static/collection.json"},
        ],
    }


def stac_collection(static):
    item_assets = {}
    for band in ("B04", "B03", "B02"):
        item_assets[STAC_KEY[band]] = {
            "title": f"{STAC_COMMON[band].title()} ({band})",
            "type": "image/tiff; application=geotiff; profile=cloud-optimized",
            "roles": ["data"],
            "eo:bands": [{"name": band, "common_name": STAC_COMMON[band]}],
            "raster:bands": [{"data_type": "uint16", "nodata": 0, "scale": STAC_SCALE,
                              "offset": STAC_OFFSET, "spatial_resolution": STAC_RES}],
        }
    item_assets["scl"] = {"type": "image/tiff; application=geotiff; profile=cloud-optimized",
                          "roles": ["data"], "raster:bands": [{"data_type": "uint8", "nodata": 0}]}
    links = [{"rel": "license", "href": "https://example.org/fixture-terms",
              "title": "Fixture imagery terms"}]
    if static:
        links += [{"rel": "item", "href": "../items/s2-32632.json"},
                  {"rel": "item", "href": "../items/s2-32633.json"},
                  {"rel": "root", "href": "./catalog.json"}]
    return {
        "type": "Collection",
        "stac_version": "1.0.0",
        "id": "s2-fixture",
        "title": "Fixture Sentinel-2 L2A",
        "description": "Synthetic true-colour bands over the conformance area (#347).",
        "license": "various",
        "extent": {"spatial": {"bbox": [[9.9, 49.9, 10.2, 50.2]]},
                   "temporal": {"interval": [["2026-07-01T00:00:00Z", None]]}},
        "summaries": {"constellation": ["fixture"]},
        "item_assets": item_assets,
        "links": links,
    }


def stac_json(value):
    return (dumps(value) + "\n").encode()


def stac_outputs():
    bands = stac_band_files()
    items = {f"stac/items/{i}.json": stac_json(stac_item(i, bands)) for i in STAC_ITEMS}
    page = lambda ids, links, matched: stac_json({
        "type": "FeatureCollection",
        "features": [stac_item(i, bands) for i in ids],
        "links": links,
        "numberMatched": matched,
        "numberReturned": len(ids),
    })
    files = dict(bands)
    files.update(items)
    files.update({
        "stac/api/landing.json": stac_json({
            "type": "Catalog", "stac_version": "1.0.0", "id": "fixture-api",
            "title": "Fixture STAC API", "description": "A synthetic STAC API (#347).",
            "conformsTo": STAC_CONFORMANCE,
            "links": [{"rel": "self", "href": BASE_PLACEHOLDER + "/stac/api"},
                      {"rel": "conformance", "href": BASE_PLACEHOLDER + "/stac/api/conformance"},
                      {"rel": "data", "href": BASE_PLACEHOLDER + "/stac/api/collections"},
                      {"rel": "search", "href": BASE_PLACEHOLDER + "/stac/api/search",
                       "method": "GET"}],
        }),
        "stac/api/conformance.json": stac_json({"conformsTo": STAC_CONFORMANCE}),
        "stac/api/collection-s2.json": stac_json(stac_collection(False)),
        "stac/api/search-page-1.json": page(
            ["s2-32632", "s2-32633"],
            [{"rel": "next", "href": BASE_PLACEHOLDER + "/stac/api/search?page=2",
              "method": "GET"}], 4),
        "stac/api/search-page-2.json": page(["cloudy", "partial"], [], 4),
        "stac/api/search-malformed-next.json": page(
            ["s2-32632"],
            [{"rel": "next", "href": "https://elsewhere.example/stac/search?page=2"},
             {"rel": "next", "href": BASE_PLACEHOLDER + "/stac/api/search", "method": "POST",
              "body": {"token": "page-2"}}], 4),
        "stac/static/catalog.json": stac_json({
            "type": "Catalog", "stac_version": "1.0.0", "id": "fixture-static",
            "title": "Fixture static catalog", "description": "A synthetic static STAC catalog.",
            "links": [{"rel": "child", "href": "./collection.json"},
                      {"rel": "root", "href": "./catalog.json"}],
        }),
        "stac/static/collection.json": stac_json(stac_collection(True)),
    })
    return files
def dem_4269_1as():
    values = [1500.0 + 10 * r + c for r in range(16) for c in range(16)]
    # GTModelType geographic, RasterType PixelIsArea, GeographicType 4269.
    geokeys = [1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, 4269]
    pixel = 1 / 3600
    x0, y0 = DEM_4269_ORIGIN
    return tiff(16, 16, values, [pixel, pixel, 0.0], [0.0, 0.0, 0.0, x0, y0, 0.0],
                geokeys, "metre", nodata=DEM_4269_NODATA)


def tnm_products_1as_page(index):
    """Cell n41w100 in two dated versions, n41w101 in one; total 3 over two pages."""
    size = len(dem_4269_1as())
    items = [
        tnm_one("fx1as0000000000000000002", "n41w100", "20240101", "2024-01-02",
                "2024-02-01T10:00:00.000-07:00", size),
        tnm_one("fx1as0000000000000000001", "n41w100", "20200101", "2020-01-02",
                "2026-09-10T10:00:00.000-06:00", size),
        tnm_one("fx1as0000000000000000003", "n41w101", "20220101", "2022-01-02",
                "2022-03-01T10:00:00.000-07:00", size),
    ]
    return tnm_page(3, items[:2] if index == 1 else items[2:])


def tnm_products_mixed():
    size = len(dem_4269_1as())
    metre = [
        ("fx1m00000000000000000013", 14, 45, 449, "FX_ProjectA_2020", "2021-05-01",
         {"minX": -100.06, "maxX": -99.94, "minY": 40.45, "maxY": 40.55}),
        ("fx1m00000000000000000014", 13, 76, 449, "FX_ProjectB_2022", "2023-05-01",
         {"minX": -102.1, "maxX": -101.98, "minY": 40.45, "maxY": 40.55}),
    ]
    items = [
        tnm_one("fx1as0000000000000000011", "n41w100", "20240101", "2024-01-02",
                "2024-02-01T10:00:00.000-07:00", size),
        tnm_item("fx13as000000000000000012", "USGS 1/3 Arc Second n41w100 20240101",
                 f"{TNM_THIRD}/n41w100/USGS_13_n41w100_20240101.tif", "2024-01-02",
                 "2024-02-01T10:00:00.000-07:00", 415445573, tnm_cell("n41w100")),
    ] + [
        tnm_item(sid, f"USGS 1 Meter {zone} x{x}y{y} {project}",
                 f"{TNM_METRE}/{project}/TIFF/USGS_1M_{zone}_x{x}y{y}_{project}.tif",
                 published, published + "T10:00:00.000-06:00", 240000000, box)
        for sid, zone, x, y, project, published, box in metre
    ]
    return tnm_page(len(items), items)


def tnm_products_missing():
    size = len(dem_4269_1as())
    items = [
        tnm_one("fx1as0000000000000000021", "n41w100", "20240101", "2024-01-02",
                "2024-02-01T10:00:00.000-07:00", size, sizeInBytes=True),
        tnm_one("fx1as0000000000000000022", "n41w101", "20240101", "2024-01-02",
                "2024-02-01T10:00:00.000-07:00", size, publicationDate=True),
        tnm_one("fx1as0000000000000000023", "n41w102", "20240101", "2024-01-02",
                "2024-02-01T10:00:00.000-07:00", size, boundingBox=True),
    ]
    return tnm_page(len(items), items)


def tnm_products_coastal():
    """Only cell n41w100 is listed: an area reaching into n41w101 has a gap there."""
    size = len(dem_4269_1as())
    items = [
        tnm_one("fx1as0000000000000000031", "n41w100", "20240101", "2024-01-02",
                "2024-02-01T10:00:00.000-07:00", size),
    ]
    return tnm_page(len(items), items)


def tnm_products_empty():
    return tnm_page(0, [], messages=[TNM_EMPTY_MESSAGE])


def tnm_products_error():
    return tnm_page(0, [], errors=["[BadRequest] Value 'x' of property bbox must be numeric and "
                                   "have at least four numbers"], messages=[])


# --- WMS 1.1.1/1.3.0 and WMTS 1.0.0 imagery (#348) ---------------------------
# Kept in one block, apart from the other providers' entries, so peers append
# without colliding. Documents carry the {{base}} placeholder.

IMAGERY_SPEC = {
    "ogc-imagery/wms-1.1.1-capabilities.xml": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {
            "version": "1.1.1", "named_layers": ["fx:relief", "fx:contours"],
            "relief_crs": ["EPSG:4326", "AUTO:42001", "EPSG:2056", "EPSG:31467"],
            "relief_styles": ["default", "grey"], "relief_dimensions": {"time": "2026-01-01", "elevation": "0"},
            "contours_dimensions": {"time": "2025-01-01"}, "relief_attribution": "Fixture Survey",
            "contours_attribution": "Contour Office", "max_size": None,
            "bbox_xy": {"EPSG:2056": [2485000.0, 1075000.0, 2834000.0, 1296000.0],
                        "EPSG:31467": [3300000.0, 5000000.0, 3600000.0, 5300000.0]},
            "geographic": [5.9, 45.8, 10.5, 47.9], "access_constraints": "none", "fees": "none",
            "snapshot_id": "sha256:c5001a2fc0a228394843293beacc942df9089b7fbf14cf16963ab582a6ee997b",
        },
    },
    "ogc-imagery/wms-1.3.0-capabilities.xml": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lat_lon",
        "expected": {
            "version": "1.3.0", "named_layers": ["fx:relief", "fx:contours"],
            "relief_crs": ["EPSG:4326", "CRS:84", "AUTO2:42001", "EPSG:2056", "EPSG:31467"],
            "relief_styles": ["default", "grey"], "relief_dimensions": {"time": "2026-01-01", "elevation": "0"},
            "contours_dimensions": {"time": "2025-01-01"}, "relief_attribution": "Fixture Survey",
            "contours_attribution": "Contour Office", "max_size": [256, 256],
            "bbox_xy": {"EPSG:2056": [2485000.0, 1075000.0, 2834000.0, 1296000.0],
                        "EPSG:31467": [3300000.0, 5000000.0, 3600000.0, 5300000.0]},
            "geographic": [5.9, 45.8, 10.5, 47.9], "access_constraints": "none", "fees": "none",
            "snapshot_id": "sha256:df9612315fd23fa7142bcf88ec86aab1e617cde2896261462b6c478dd74275d6",
        },
    },
    "ogc-imagery/wmts-capabilities.xml": {
        "kind": "service", "crs": "EPSG:2056", "axis_order": "x_y",
        "expected": {
            "version": "1.0.0", "layers": ["fx:relief"],
            "tile_matrix_sets": {"GoogleMapsCompatible": "urn:ogc:def:crs:EPSG::3857",
                                 "WorldCRS84Quad": "urn:ogc:def:crs:OGC:1.3:CRS84",
                                 "lv95": "urn:ogc:def:crs:EPSG::2056",
                                 "EPSG4326": "urn:ogc:def:crs:EPSG::4326"},
            "top_left_as_written": {"GoogleMapsCompatible": [-20037508.3427892, 20037508.3427892],
                                    "WorldCRS84Quad": [-180.0, 90.0], "lv95": [2420000.0, 1350000.0],
                                    "EPSG4326": [90.0, -180.0]},
            "time": {"default": "2026-01-01", "values": ["2025-01-01", "2026-01-01"]},
            "resource_urls": [
                ["image/png", "{{base}}/tile/{Style}/{Time}/{TileMatrixSet}/{TileMatrix}/{TileRow}/{TileCol}.png"],
                ["image/jpeg", "{{base}}/tile/{Style}/{Time}/{TileMatrixSet}/{TileMatrix}/{TileRow}/{TileCol}.jpg"],
            ],
            "access_constraints": "Internal use only; no stored copies", "fees": "none",
            "snapshot_id": "sha256:891c6f46e78d0f428153894c387783075519cbed4731880397317ff2a38fd1a7",
        },
    },
    "ogc-imagery/wms-exception-1.1.1.xml": {
        "kind": "service", "crs": "EPSG:4326", "axis_order": "lon_lat",
        "expected": {"exception_code": "InvalidDimensionValue",
                     "exception_text": "TIME 1999-01-01 is not available", "snapshot_id": "sha256:e25066b31217918403ee95764bc6f1e860e28745f845dd1298c3b8376f9bd28a"},
    },
    "ogc-imagery/ows-exception.xml": {
        "kind": "service", "crs": "EPSG:2056", "axis_order": "x_y",
        "expected": {"exception_code": "TileOutOfRange",
                     "exception_text": "TILEROW is out of range", "snapshot_id": "sha256:60065cc837b4ac50ffa2d6f89f2335bc36c5b18536aaf75ab5bb5aaa12188d56"},
    },
    "ogc-imagery/split-256.png": {
        "kind": "tile", "crs": None, "axis_order": "x_y",
        "expected": {"size": [256, 256], "split_x": 128, "left_rgba": [255, 0, 0, 255],
                     "right_rgba": [0, 0, 255, 255], "snapshot_id": "sha256:56285cb0d97f4cd1e77c88bea06ec1e6f48725eb49a20afe1bfc23979d75f6f1"},
    },
    "ogc-imagery/quadrant-256.png": {
        "kind": "tile", "crs": None, "axis_order": "x_y",
        "expected": {"size": [256, 256], "split_x": 96, "split_y": 160, "left_rgba": [255, 0, 0, 255],
                     "right_rgba": [0, 0, 255, 255], "snapshot_id": "sha256:1d5083bb4e31910578b7a896b9914924ea94ae28e57e965936da6f99f48e95c1"},
    },
    "ogc-imagery/tile-256.png": {
        "kind": "tile", "crs": None, "axis_order": "x_y",
        "expected": {"size": [256, 256], "split_x": None, "left_rgba": [0, 160, 0, 255],
                     "right_rgba": [0, 160, 0, 255], "snapshot_id": "sha256:576558e2ace18db9c5d47a3c4d8c8bd5c5d83594ceda43d8c00a369f5d3f7246"},
    },
}
SPEC.update(IMAGERY_SPEC)

XLINK = 'xmlns:xlink="http://www.w3.org/1999/xlink"'


def wms_capabilities(version):
    """The same two layers as WMS 1.1.1 or 1.3.0: a group (no Name) with
    CRSs, a style, a time dimension and an Attribution that `fx:relief`
    inherits; `fx:relief` adds CRSs, a style and an elevation dimension;
    `fx:contours` replaces the time dimension and the Attribution."""
    v13 = version == "1.3.0"
    crs = "CRS" if v13 else "SRS"
    root = (f'<WMS_Capabilities version="1.3.0" xmlns="http://www.opengis.net/wms" {XLINK}>' if v13
            else f'<WMT_MS_Capabilities version="1.1.1" {XLINK}>')
    end = "</WMS_Capabilities>" if v13 else "</WMT_MS_Capabilities>"
    service = ("<Service><Name>WMS</Name><Title>Fixture WMS</Title>"
               '<OnlineResource xlink:type="simple" xlink:href="{{base}}"/>'
               "<Fees>none</Fees><AccessConstraints>none</AccessConstraints>"
               + ("<MaxWidth>256</MaxWidth><MaxHeight>256</MaxHeight>" if v13 else "")
               + "</Service>")
    get = '<DCPType><HTTP><Get><OnlineResource xlink:type="simple" xlink:href="{{base}}?"/></Get></HTTP></DCPType>'
    caps_format = "text/xml" if v13 else "application/vnd.ogc.wms_xml"
    request = (f"<Request><GetCapabilities><Format>{caps_format}</Format>{get}</GetCapabilities>"
               "<GetMap><Format>image/png</Format><Format>image/jpeg</Format><Format>image/tiff</Format>"
               f"{get}</GetMap></Request>")
    exception = "<Exception><Format>XML</Format></Exception>" if v13 else \
        "<Exception><Format>application/vnd.ogc.se_xml</Format></Exception>"
    if v13:
        geographic = ("<EX_GeographicBoundingBox><westBoundLongitude>5.9</westBoundLongitude>"
                      "<eastBoundLongitude>10.5</eastBoundLongitude><southBoundLatitude>45.8</southBoundLatitude>"
                      "<northBoundLatitude>47.9</northBoundLatitude></EX_GeographicBoundingBox>")
        # 1.3.0: a BoundingBox is in its CRS's axis order (EPSG:4326 lat/lon,
        # EPSG:31467 northing/easting).
        group_bbox = '<BoundingBox CRS="EPSG:4326" minx="45.8" miny="5.9" maxx="47.9" maxy="10.5"/>'
        relief_bbox = ('<BoundingBox CRS="EPSG:2056" minx="2485000" miny="1075000" maxx="2834000" maxy="1296000"/>'
                       '<BoundingBox CRS="EPSG:31467" minx="5000000" miny="3300000" maxx="5300000" maxy="3600000"/>')
        group_crs = "<CRS>EPSG:4326</CRS><CRS>CRS:84</CRS><CRS>AUTO2:42001</CRS>"
        time = '<Dimension name="time" units="ISO8601" default="2026-01-01">2025-01-01,2026-01-01</Dimension>'
        elevation = '<Dimension name="elevation" units="EPSG:5030" default="0">0,100,200</Dimension>'
        contours_time = '<Dimension name="time" units="ISO8601" default="2025-01-01">2025-01-01</Dimension>'
    else:
        geographic = '<LatLonBoundingBox minx="5.9" miny="45.8" maxx="10.5" maxy="47.9"/>'
        # 1.1.1: a BoundingBox is always x,y (easting/longitude first).
        group_bbox = '<BoundingBox SRS="EPSG:4326" minx="5.9" miny="45.8" maxx="10.5" maxy="47.9"/>'
        relief_bbox = ('<BoundingBox SRS="EPSG:2056" minx="2485000" miny="1075000" maxx="2834000" maxy="1296000"/>'
                       '<BoundingBox SRS="EPSG:31467" minx="3300000" miny="5000000" maxx="3600000" maxy="5300000"/>')
        group_crs = "<SRS>EPSG:4326</SRS><SRS>AUTO:42001</SRS>"
        time = ('<Dimension name="time" units="ISO8601"/>'
                '<Extent name="time" default="2026-01-01">2025-01-01,2026-01-01</Extent>')
        elevation = ('<Dimension name="elevation" units="EPSG:5030"/>'
                     '<Extent name="elevation" default="0">0,100,200</Extent>')
        contours_time = '<Extent name="time" default="2025-01-01">2025-01-01</Extent>'
    attribution = ('<Attribution><Title>Fixture Survey</Title>'
                   '<OnlineResource xlink:type="simple" xlink:href="https://example.invalid/survey"/>'
                   '<LogoURL width="16" height="16"><Format>image/png</Format>'
                   '<OnlineResource xlink:type="simple" xlink:href="https://example.invalid/logo.png"/>'
                   "</LogoURL></Attribution>")
    legend = ('<LegendURL width="20" height="20"><Format>image/png</Format>'
              '<OnlineResource xlink:type="simple" xlink:href="{{base}}?REQUEST=GetLegendGraphic"/></LegendURL>')
    lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        root,
        service,
        "<Capability>",
        request,
        exception,
        f"<Layer><Title>Fixture group</Title>{group_crs}{geographic}{group_bbox}"
        "<Style><Name>default</Name><Title>Default</Title></Style>"
        f"{time}{attribution}",
        f'<Layer queryable="0" opaque="1"><Name>fx:relief</Name><Title>Fixture relief</Title>'
        f"<Abstract>A synthetic shaded relief.</Abstract><{crs}>EPSG:2056</{crs}><{crs}>EPSG:31467</{crs}>"
        f"{geographic}{relief_bbox}<Style><Name>grey</Name><Title>Grey</Title>{legend}</Style>{elevation}"
        + ("<MinScaleDenominator>1000</MinScaleDenominator><MaxScaleDenominator>5000000</MaxScaleDenominator>"
           if v13 else "")
        + "</Layer>",
        f"<Layer><Name>fx:contours</Name><Title>Fixture contours</Title>{contours_time}"
        "<Attribution><Title>Contour Office</Title></Attribution></Layer>",
        "</Layer>",
        "</Capability>",
        end,
    ]
    return ("\n".join(lines) + "\n").encode()


def tile_matrix(identifier, scale, top_left, width, height):
    return (f"<TileMatrix><ows:Identifier>{identifier}</ows:Identifier>"
            f"<ScaleDenominator>{scale}</ScaleDenominator><TopLeftCorner>{top_left}</TopLeftCorner>"
            f"<TileWidth>256</TileWidth><TileHeight>256</TileHeight>"
            f"<MatrixWidth>{width}</MatrixWidth><MatrixHeight>{height}</MatrixHeight></TileMatrix>")


def wmts_capabilities():
    """One layer linked to four sets: GoogleMapsCompatible, WorldCRS84Quad
    (CRS84, corner lon/lat), an EPSG:2056 LV95 set (corner E N) and an
    EPSG:4326 set whose corner is written lat/lon ("90 -180")."""
    sets = {
        "GoogleMapsCompatible": ("urn:ogc:def:crs:EPSG::3857",
                                 "<WellKnownScaleSet>urn:ogc:def:wkss:OGC:1.0:GoogleMapsCompatible</WellKnownScaleSet>",
                                 [("0", "559082264.0287178", "-20037508.3427892 20037508.3427892", 1, 1),
                                  ("1", "279541132.0143589", "-20037508.3427892 20037508.3427892", 2, 2)]),
        "WorldCRS84Quad": ("urn:ogc:def:crs:OGC:1.3:CRS84",
                           "<WellKnownScaleSet>urn:ogc:def:wkss:OGC:1.0:GoogleCRS84Quad</WellKnownScaleSet>",
                           [("0", "279541132.0143589", "-180 90", 2, 1),
                            ("9", "545978.7734655447", "-180 90", 1024, 512),
                            ("10", "272989.38673277234", "-180 90", 2048, 1024)]),
        "lv95": ("urn:ogc:def:crs:EPSG::2056", "",
                 [("20", "357142.85714285716", "2420000 1350000", 38, 13),
                  ("24", "35714.28571428572", "2420000 1350000", 374, 125)]),
        "EPSG4326": ("urn:ogc:def:crs:EPSG::4326", "",
                     [("9", "545978.7734655447", "90 -180", 1024, 512)]),
    }
    links = "".join(
        f"<TileMatrixSetLink><TileMatrixSet>{name}</TileMatrixSet>"
        + ("<TileMatrixSetLimits><TileMatrixLimits><TileMatrix>9</TileMatrix><MinTileRow>122</MinTileRow>"
           "<MaxTileRow>122</MaxTileRow><MinTileCol>533</MinTileCol><MaxTileCol>533</MaxTileCol>"
           "</TileMatrixLimits></TileMatrixSetLimits>" if name == "WorldCRS84Quad" else "")
        + "</TileMatrixSetLink>"
        for name in sets)
    matrix_sets = "".join(
        f"<TileMatrixSet><ows:Identifier>{name}</ows:Identifier><ows:SupportedCRS>{crs}</ows:SupportedCRS>{wkss}"
        + "".join(tile_matrix(*m) for m in matrices) + "</TileMatrixSet>"
        for name, (crs, wkss, matrices) in sets.items())
    lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<Capabilities xmlns="http://www.opengis.net/wmts/1.0" xmlns:ows="http://www.opengis.net/ows/1.1" '
        f'{XLINK} version="1.0.0">',
        "<ows:ServiceIdentification><ows:Title>Fixture WMTS</ows:Title><ows:ServiceType>OGC WMTS</ows:ServiceType>"
        "<ows:ServiceTypeVersion>1.0.0</ows:ServiceTypeVersion><ows:Fees>none</ows:Fees>"
        "<ows:AccessConstraints>Internal use only; no stored copies</ows:AccessConstraints>"
        "</ows:ServiceIdentification>",
        '<ows:OperationsMetadata><ows:Operation name="GetTile"><ows:DCP><ows:HTTP>'
        '<ows:Get xlink:href="{{base}}/kvp?"><ows:Constraint name="GetEncoding"><ows:AllowedValues>'
        "<ows:Value>KVP</ows:Value></ows:AllowedValues></ows:Constraint></ows:Get>"
        "</ows:HTTP></ows:DCP></ows:Operation></ows:OperationsMetadata>",
        "<Contents>",
        "<Layer><ows:Title>Fixture relief tiles</ows:Title><ows:Identifier>fx:relief</ows:Identifier>"
        "<ows:WGS84BoundingBox><ows:LowerCorner>5.9 45.8</ows:LowerCorner>"
        "<ows:UpperCorner>10.5 47.9</ows:UpperCorner></ows:WGS84BoundingBox>"
        '<Style isDefault="true"><ows:Identifier>default</ows:Identifier></Style>'
        "<Format>image/png</Format><Format>image/jpeg</Format>"
        "<Dimension><ows:Identifier>Time</ows:Identifier><Default>2026-01-01</Default>"
        "<Value>2025-01-01</Value><Value>2026-01-01</Value></Dimension>"
        f"{links}"
        '<ResourceURL format="image/png" resourceType="tile" '
        'template="{{base}}/tile/{Style}/{Time}/{TileMatrixSet}/{TileMatrix}/{TileRow}/{TileCol}.png"/>'
        '<ResourceURL format="image/jpeg" resourceType="tile" '
        'template="{{base}}/tile/{Style}/{Time}/{TileMatrixSet}/{TileMatrix}/{TileRow}/{TileCol}.jpg"/>'
        "</Layer>",
        matrix_sets,
        "</Contents>",
        "</Capabilities>",
    ]
    return ("\n".join(lines) + "\n").encode()


def wms_exception():
    return ('<?xml version="1.0" encoding="UTF-8"?>\n<ServiceExceptionReport version="1.1.1">\n'
            '<ServiceException code="InvalidDimensionValue">TIME 1999-01-01 is not available</ServiceException>\n'
            "</ServiceExceptionReport>\n").encode()


def ows_exception():
    return ('<?xml version="1.0" encoding="UTF-8"?>\n'
            '<ows:ExceptionReport xmlns:ows="http://www.opengis.net/ows/1.1" version="1.1.0">\n'
            '<ows:Exception exceptionCode="TileOutOfRange" locator="TILEROW">\n'
            "<ows:ExceptionText>TILEROW is out of range</ows:ExceptionText>\n"
            "</ows:Exception>\n</ows:ExceptionReport>\n").encode()


def palette_png(rows, palette, width=256, height=256):
    """A 1-bit palette PNG (stored deflate) with a tRNS alpha per entry."""
    ihdr = struct.pack(">IIBBBBB", width, height, 1, 3, 0, 0, 0)
    plte = b"".join(bytes(c[:3]) for c in palette)
    trns = bytes(c[3] for c in palette)
    raw = b"".join(b"\0" + row for row in rows)
    return (b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", ihdr) + png_chunk(b"PLTE", plte)
            + png_chunk(b"tRNS", trns) + png_chunk(b"IDAT", stored_zlib(raw)) + png_chunk(b"IEND", b""))


def split_png():
    """Red left of x = 128, blue from it: the alignment test's edge."""
    row = b"\x00" * 16 + b"\xff" * 16
    return palette_png([row] * 256, [(255, 0, 0, 255), (0, 0, 255, 255)])


def quadrant_png():
    """Red where x < 96 and y < 160, blue elsewhere: the WMTS mosaic
    alignment test's edges, off-centre so a swapped or shifted crop shows."""
    red_row = b"\x00" * 12 + b"\xff" * 20
    blue_row = b"\xff" * 32
    return palette_png([red_row] * 160 + [blue_row] * 96, [(255, 0, 0, 255), (0, 0, 255, 255)])


def tile_png():
    return palette_png([b"\x00" * 32] * 256, [(0, 160, 0, 255)])


def imagery_outputs():
    return {
        "ogc-imagery/wms-1.1.1-capabilities.xml": wms_capabilities("1.1.1"),
        "ogc-imagery/wms-1.3.0-capabilities.xml": wms_capabilities("1.3.0"),
        "ogc-imagery/wmts-capabilities.xml": wmts_capabilities(),
        "ogc-imagery/wms-exception-1.1.1.xml": wms_exception(),
        "ogc-imagery/ows-exception.xml": ows_exception(),
        "ogc-imagery/split-256.png": split_png(),
        "ogc-imagery/quadrant-256.png": quadrant_png(),
        "ogc-imagery/tile-256.png": tile_png(),
    }


def read_palette_png(data):
    """(width, height, rows of RGBA tuples) of a palette PNG from palette_png."""
    i, chunks = 8, {}
    while i < len(data):
        length = struct.unpack(">I", data[i:i + 4])[0]
        kind = data[i + 4:i + 8]
        chunks.setdefault(kind, b"")
        chunks[kind] += data[i + 8:i + 8 + length]
        i += 12 + length
    width, height, depth, colour = struct.unpack(">IIBB", chunks[b"IHDR"][:10])
    if (depth, colour) != (1, 3):
        raise SpecMismatch("imagery PNGs are 1-bit palette images")
    plte, trns = chunks[b"PLTE"], chunks[b"tRNS"]
    palette = [tuple(plte[k:k + 3]) + (trns[k // 3],) for k in range(0, len(plte), 3)]
    raw = zlib.decompress(chunks[b"IDAT"])
    stride = 1 + (width + 7) // 8
    rows = []
    for y in range(height):
        line = raw[y * stride:(y + 1) * stride]
        if line[0] != 0:
            raise SpecMismatch("filter 0")
        rows.append([palette[(line[1 + x // 8] >> (7 - x % 8)) & 1] for x in range(width)])
    return width, height, rows


def check_imagery(name, data, spec):
    """The facts of an ogc-imagery/ file, re-read with the standard library."""
    import xml.etree.ElementTree as ET
    expected = spec["expected"]
    if name.endswith(".png"):
        width, height, rows = read_palette_png(data)
        require([width, height] == expected["size"], name, f"size {width}x{height}")
        split = expected["split_x"] or width
        # Rows from split_y on are all the right colour (no split_y: none).
        split_y = expected.get("split_y") or height
        for y, row in enumerate(rows):
            left = row[:split] if y < split_y else []
            right = row[split:] if y < split_y else row
            require(all(list(p) == expected["left_rgba"] for p in left), name, "left colour")
            require(all(list(p) == expected["right_rgba"] for p in right), name, "right colour")
        return
    root = ET.fromstring(data.replace(b"{{base}}", b"https://example.invalid/base"))
    local = lambda tag: tag.rsplit("}", 1)[-1]
    kids = lambda node, tag: [c for c in node if local(c.tag) == tag]
    text = lambda node, tag: (kids(node, tag) or [None])[0].text if kids(node, tag) else None
    if "exception_code" in expected:
        exception = [e for e in root.iter() if local(e.tag) in ("Exception", "ServiceException")][0]
        code = exception.get("exceptionCode") or exception.get("code")
        require(code == expected["exception_code"], name, "code")
        message = exception.text.strip() if local(exception.tag) == "ServiceException" else \
            [e.text for e in exception if local(e.tag) == "ExceptionText"][0]
        require(message == expected["exception_text"], name, "text")
        return
    require(root.get("version") == expected["version"], name, "version")
    if "named_layers" in expected:
        v13 = expected["version"] == "1.3.0"
        service = kids(root, "Service")[0]
        require(text(service, "AccessConstraints") == expected["access_constraints"], name, "AccessConstraints")
        require(text(service, "Fees") == expected["fees"], name, "Fees")
        size = [int(text(service, "MaxWidth")), int(text(service, "MaxHeight"))] if kids(service, "MaxWidth") else None
        require(size == expected["max_size"], name, "MaxWidth/MaxHeight")
        group = kids(kids(root, "Capability")[0], "Layer")[0]
        require(not kids(group, "Name"), name, "the group layer has no Name")
        layers = kids(group, "Layer")
        require([text(l, "Name") for l in layers] == expected["named_layers"], name, "named layers")
        relief, contours = layers
        crs_tag = "CRS" if v13 else "SRS"
        crs = [e.text for e in kids(group, crs_tag)] + [e.text for e in kids(relief, crs_tag)]
        require(crs == expected["relief_crs"], name, f"inherited CRS {crs}")
        styles = [text(s, "Name") for s in kids(group, "Style") + kids(relief, "Style")]
        require(styles == expected["relief_styles"], name, "inherited styles")

        def dimensions(*nodes):
            found = {}
            for node in nodes:
                for d in kids(node, "Dimension" if v13 else "Extent"):
                    if d.get("default") is not None:
                        found[d.get("name")] = d.get("default")
            return found
        require(dimensions(group, relief) == expected["relief_dimensions"], name, "relief dimensions")
        require(dimensions(group, contours) == expected["contours_dimensions"], name, "contours dimensions")
        require(text(kids(group, "Attribution")[0], "Title") == expected["relief_attribution"], name, "attribution")
        require(text(kids(contours, "Attribution")[0], "Title") == expected["contours_attribution"], name,
                "replaced attribution")
        for box in kids(relief, "BoundingBox"):
            code = box.get(crs_tag)
            values = [float(box.get(k)) for k in ("minx", "miny", "maxx", "maxy")]
            if v13 and code == "EPSG:31467":
                values = [values[1], values[0], values[3], values[2]]
            require(values == expected["bbox_xy"][code], name, f"{code} bounding box")
        if v13:
            g = kids(relief, "EX_GeographicBoundingBox")[0]
            geo = [float(text(g, k)) for k in ("westBoundLongitude", "southBoundLatitude",
                                                "eastBoundLongitude", "northBoundLatitude")]
        else:
            g = kids(relief, "LatLonBoundingBox")[0]
            geo = [float(g.get(k)) for k in ("minx", "miny", "maxx", "maxy")]
        require(geo == expected["geographic"], name, "geographic bounding box")
        return
    contents = kids(root, "Contents")[0]
    layer = kids(contents, "Layer")[0]
    require([text(l, "Identifier") for l in kids(contents, "Layer")] == expected["layers"], name, "layers")
    sets = {text(s, "Identifier"): s for s in kids(contents, "TileMatrixSet")}
    require({k: text(s, "SupportedCRS") for k, s in sets.items()} == expected["tile_matrix_sets"], name, "sets")
    linked = [text(l, "TileMatrixSet") for l in kids(layer, "TileMatrixSetLink")]
    require(linked == list(expected["tile_matrix_sets"]), name, "links")
    for key, corner in expected["top_left_as_written"].items():
        first = kids(sets[key], "TileMatrix")[0]
        require([float(v) for v in text(first, "TopLeftCorner").split()] == corner, name, f"{key} corner")
    dimension = kids(layer, "Dimension")[0]
    require(text(dimension, "Default") == expected["time"]["default"], name, "time default")
    require([v.text for v in kids(dimension, "Value")] == expected["time"]["values"], name, "time values")
    resource_urls = [[r.get("format"), r.get("template").replace("https://example.invalid/base", "{{base}}")]
                     for r in kids(layer, "ResourceURL") if r.get("resourceType") == "tile"]
    require(resource_urls == expected["resource_urls"], name, f"resource URLs {resource_urls}")
    ident = kids(root, "ServiceIdentification")[0]
    require(text(ident, "AccessConstraints") == expected["access_constraints"], name, "AccessConstraints")
    require(text(ident, "Fees") == expected["fees"], name, "Fees")


def outputs():
    """Every generated file, by pack-relative name."""
    files = {
        "vector/places-v1.geojson": places_v1(),
        "vector/places-v2.geojson": places_v2(),
        "vector/dateline.geojson": dateline(),
        "vector/mixed-crs/places-4326.csv": csv_4326(),
        "vector/mixed-crs/places-3857.csv": csv_3857(),
        "aoi/polygon.geojson": aoi_polygon(),
        "aoi/dateline.geojson": aoi_dateline(),
        "raster/dem-nodata.tif": dem_nodata(),
        "raster/dem-3857-ft.tif": dem_3857_ft(),
        "tiles/vector/0/0/0.mvt": mvt(),
        "vector/overture/part-0.parquet": overture_part0(),
        "vector/overture/part-1.parquet": overture_part1(),
    }
    for i in range(len(PAGES)):
        files[f"pages/page-{i + 1}.json"] = page(i)
    files.update({
        "ogc/wfs-capabilities.xml": wfs_capabilities(),
        "ogc/wfs-capabilities-1.1.0.xml": wfs_capabilities("1.1.0"),
        "ogc/wfs-describe.xsd": wfs_describe(),
        "ogc/wfs-hits.xml": wfs_hits(),
        "ogc/wfs-exception.xml": wfs_exception(),
        "ogc/landing.json": ogc_landing(),
        "ogc/conformance.json": ogc_conformance(),
        "ogc/collections.json": ogc_collections(),
        "ogc/queryables.json": ogc_queryables(),
    })
    for i in range(len(SERVICE_PLACES) // SERVICE_PAGE_SIZE):
        files[f"ogc/wfs-page-{i + 1}.json"] = wfs_page_json(i)
        files[f"ogc/wfs-page-{i + 1}.gml"] = wfs_page_gml(i)
    files.update({
        "tnm/products-1as-page-1.json": tnm_products_1as_page(1),
        "tnm/products-1as-page-2.json": tnm_products_1as_page(2),
        "tnm/products-mixed.json": tnm_products_mixed(),
        "tnm/products-missing.json": tnm_products_missing(),
        "tnm/products-coastal.json": tnm_products_coastal(),
        "tnm/products-empty.json": tnm_products_empty(),
        "tnm/products-error.json": tnm_products_error(),
        "raster/dem-4269-1as.tif": dem_4269_1as(),
    })
    for (z, x, y), height in TERRARIUM.items():
        files[f"tiles/terrarium/{z}/{x}/{y}.png"] = terrarium_png(height)
    files.update(stac_outputs())
    files.update(imagery_outputs())
    return dict(sorted(files.items()))


# --- Self-checks: generated bytes against the literal SPEC ------------------


class SpecMismatch(ValueError):
    pass


def require(condition, name, message):
    if not condition:
        raise SpecMismatch(f"{name}: {message}")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def coordinates(geometry):
    kind, coords = geometry["type"], geometry["coordinates"]
    if kind == "Point":
        return [coords]
    if kind in ("LineString", "MultiPoint"):
        return coords
    if kind in ("Polygon", "MultiLineString"):
        return [p for ring in coords for p in ring]
    if kind == "MultiPolygon":
        return [p for poly in coords for ring in poly for p in ring]
    raise SpecMismatch(f"unsupported geometry {kind}")


def extent_of(points):
    xs, ys = [p[0] for p in points], [p[1] for p in points]
    return [min(xs), min(ys), max(xs), max(ys)]


def id_facts(ids):
    present = [i for i in ids if i is not None]
    duplicates = sorted({i for i in present if present.count(i) > 1})
    return len(set(present)), duplicates, len(ids) - len(present)


def check_ids_and_extent(name, expected, ids, points):
    unique, duplicates, missing = id_facts(ids)
    require(len(ids) == expected["feature_count"], name, f"{len(ids)} features")
    require(unique == expected["unique_ids"], name, f"{unique} unique ids")
    require(duplicates == expected["duplicate_ids"], name, f"duplicates {duplicates}")
    require(missing == expected["missing_id_count"], name, f"{missing} missing ids")
    require(close(extent_of(points), expected["extent"]), name, f"extent {extent_of(points)}")


def close(a, b, tolerance=1e-9):
    return len(a) == len(b) and all(abs(x - y) <= tolerance * max(1.0, abs(y)) for x, y in zip(a, b))


def inside_ring(x, y, ring):
    inside = False
    for (x1, y1), (x2, y2) in zip(ring, ring[1:]):
        if (y1 > y) != (y2 > y) and x < x1 + (y - y1) * (x2 - x1) / (y2 - y1):
            inside = not inside
    return inside


def check_geojson(name, data, spec):
    expected = spec["expected"]
    collection = json.loads(data)
    features = collection["features"]
    points = [p for f in features for p in coordinates(f["geometry"])]
    if spec["kind"] == "aoi":
        require(len(features) == expected["feature_count"], name, "feature count")
        require(close(extent_of(points), expected["extent"]), name, f"extent {extent_of(points)}")
        return
    check_ids_and_extent(name, expected, [f.get("id") for f in features], points)
    if spec["kind"] == "page":
        require(collection["numberMatched"] == expected["number_matched"], name, "numberMatched")
        require(collection["numberReturned"] == len(features), name, "numberReturned")
        if name.startswith("pages/"):
            has_next = any(link["rel"] == "next" for link in collection["links"])
            is_last = name.endswith(f"page-{expected['pages']}.json")
            require(has_next != is_last, name, "only the last page lacks a next link")
            require(not has_next or NEXT_PLACEHOLDER.encode() in data, name, "next placeholder")


def check_clip(name, files, expected):
    aoi = json.loads(files[name])["features"][0]["geometry"]
    polygons = [aoi["coordinates"]] if aoi["type"] == "Polygon" else aoi["coordinates"]
    box = expected["extent"]
    for target, counts in expected["clip"].items():
        features = json.loads(files[target])["features"]
        polygon = bbox = 0
        for feature in features:
            pts = coordinates(feature["geometry"])
            if any(any(inside_ring(x, y, poly[0]) for poly in polygons) for x, y in pts):
                polygon += 1
            if any(box[0] <= x <= box[2] and box[1] <= y <= box[3] for x, y in pts):
                bbox += 1
        require({"polygon": polygon, "bbox": bbox} == counts, name, f"clip {target}: {polygon}/{bbox}")


def check_csv(name, data, spec):
    lines = data.decode().strip().split("\n")
    header = lines[0].split(",")
    rows = [dict(zip(header, line.split(","))) for line in lines[1:]]
    xk, yk = ("lon", "lat") if spec["axis_order"] == "lon_lat" else ("x", "y")
    points = [(float(r[xk]), float(r[yk])) for r in rows]
    check_ids_and_extent(name, spec["expected"], [r["id"] for r in rows], points)
    if spec["crs"] == "EPSG:3857":
        for (_, _, lon, lat, x, y) in MIXED_CRS:
            mx = math.radians(float(lon)) * 6378137.0
            my = math.log(math.tan(math.pi / 4 + math.radians(float(lat)) / 2)) * 6378137.0
            require(abs(mx - float(x)) < 0.006 and abs(my - float(y)) < 0.006, name, "mercator")


def check_tiff(name, data, spec):
    expected = spec["expected"]
    count = struct.unpack_from("<H", data, 8)[0]
    tags = {}
    for i in range(count):
        tag, kind, n, value = struct.unpack_from("<HHII", data, 10 + 12 * i)
        size = TYPE_SIZE[kind] * n
        raw = data[10 + 12 * i + 8:10 + 12 * i + 8 + size] if size <= 4 else data[value:value + size]
        tags[tag] = (kind, n, raw)
    width = struct.unpack_from("<H", tags[256][2])[0]
    height = struct.unpack_from("<H", tags[257][2])[0]
    offset = struct.unpack_from("<I", tags[273][2])[0]
    values = struct.unpack_from(f"<{width * height}f", data, offset)
    sx, sy, _ = struct.unpack("<3d", tags[33550][2])
    _, _, _, x0, y0, _ = struct.unpack("<6d", tags[33922][2])
    extent = [x0, y0 - height * sy, x0 + width * sx, y0]
    require(close(extent, expected["extent"]), name, f"extent {extent}")
    nodata = expected.get("nodata")
    if nodata is not None:
        require(tags[42113][2].rstrip(b"\0").decode() in (repr(nodata), repr(nodata).removesuffix(".0")),
                name, "GDAL_NODATA")
    else:
        require(42113 not in tags, name, "no GDAL_NODATA")
    valid = [v for v in values if nodata is None or v != nodata]
    require(len(values) - len(valid) == expected["nodata_count"], name, "nodata count")
    require([min(valid), max(valid)] == expected["value_range"], name, f"range {min(valid)}..{max(valid)}")
    unit = f'role="unittype">{expected["vertical_unit"]}</Item>'.encode()
    require(unit in tags[42112][2], name, "vertical unit")
    epsg = struct.unpack_from("<16H", tags[34735][2])[-1]
    require(f"EPSG:{epsg}" == spec["crs"], name, f"EPSG:{epsg}")


def check_png(name, data, spec):
    z, x, y = (int(part.removesuffix(".png")) for part in name.split("/")[2:])
    size = WORLD / 2 ** z
    left, top = -HALF + x * size, HALF - y * size
    require(close([left, top - size, left + size, top], spec["expected"]["extent"]), name, "tile bounds")
    require(data[37:41] == b"IDAT", name, "IDAT follows IHDR")
    length = struct.unpack(">I", data[33:37])[0]
    raw = zlib.decompress(data[41:41 + length])
    heights = set()
    for row in range(TILE_PX):
        line = raw[row * (1 + 3 * TILE_PX):(row + 1) * (1 + 3 * TILE_PX)]
        require(line[0] == 0, name, "filter 0")
        for px in range(TILE_PX):
            r, g, b = line[1 + 3 * px:4 + 3 * px]
            heights.add(r * 256 + g + b / 256 - 32768)
    require([min(heights), max(heights)] == spec["expected"]["value_range"], name, f"heights {heights}")


def read_varint(data, i):
    shift = value = 0
    while True:
        byte = data[i]
        i += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if not byte & 0x80:
            return value, i


def messages(data):
    i, out = 0, []
    while i < len(data):
        key, i = read_varint(data, i)
        number, wire = key >> 3, key & 7
        if wire == 0:
            value, i = read_varint(data, i)
        else:
            length, i = read_varint(data, i)
            value, i = data[i:i + length], i + length
        out.append((number, value))
    return out


def check_mvt(name, data, spec):
    (number, layer), = messages(data)
    require(number == 3, name, "one layer")
    fields = messages(layer)
    keys = [v.decode() for n, v in fields if n == 3]
    values = [messages(v)[0][1].decode() for n, v in fields if n == 4]
    ids, points = [], []
    for n, feature in fields:
        if n != 2:
            continue
        parts = dict(messages(feature))
        tags = list(_packed(parts[2]))
        props = {keys[tags[i]]: values[tags[i + 1]] for i in range(0, len(tags), 2)}
        ids.append(props["provider_id"])
        command, zx, zy = _packed(parts[4])
        require(command == 9, name, "MoveTo(1)")
        px, py = (zx >> 1) ^ -(zx & 1), (zy >> 1) ^ -(zy & 1)
        points.append((-HALF + px * WORLD / 4096, HALF - py * WORLD / 4096))
    check_ids_and_extent(name, spec["expected"], ids, points)


def _packed(data):
    i = 0
    while i < len(data):
        value, i = read_varint(data, i)
        yield value


def thrift_read(data, i=0):
    """Decode one Thrift compact struct at `i`: ({field id: value}, end)."""
    fields, last = {}, 0
    while True:
        byte = data[i]
        i += 1
        if byte == 0:
            return fields, i
        kind, delta = byte & 0x0F, byte >> 4
        if delta:
            fid = last + delta
        else:
            raw, i = read_varint(data, i)
            fid = (raw >> 1) ^ -(raw & 1)
        last = fid
        fields[fid], i = thrift_value(data, i, kind)


def thrift_value(data, i, kind):
    if kind in (T_TRUE, T_FALSE):
        return kind == T_TRUE, i
    if kind in (T_I16, T_I32, T_I64):
        raw, i = read_varint(data, i)
        return (raw >> 1) ^ -(raw & 1), i
    if kind == T_BINARY:
        n, i = read_varint(data, i)
        return bytes(data[i:i + n]), i + n
    if kind == T_STRUCT:
        return thrift_read(data, i)
    if kind == T_LIST:
        head = data[i]
        i += 1
        n, inner = head >> 4, head & 0x0F
        if n == 15:
            n, i = read_varint(data, i)
        items = []
        for _ in range(n):
            item, i = thrift_value(data, i, inner)
            items.append(item)
        return items, i
    raise SpecMismatch(f"thrift type {kind}")


def check_parquet(name, data, spec):
    expected = spec["expected"]
    require(data[:4] == b"PAR1" and data[-4:] == b"PAR1", name, "PAR1 magics")
    length = struct.unpack("<I", data[-8:-4])[0]
    require(length == expected["footer_bytes"], name, f"footer {length} bytes")
    footer, end = thrift_read(data, len(data) - 8 - length)
    require(end == len(data) - 8, name, "the footer ends at its length")
    require(footer[3] == expected["feature_count"], name, "num_rows")
    kv = {k[1].decode(): k[2].decode() for k in footer[5]}
    require(json.loads(kv["geo"]) == expected["geo"], name, "geo metadata")
    leaves = [".".join(p.decode() for p in c[3][3]) for c in footer[4][0][1]]
    require(leaves == OVERTURE_COLUMNS, name, f"leaves {leaves}")
    ids, points = [], []
    groups = footer[4]
    require(len(groups) == len(expected["row_groups"]), name, "row group count")
    for group, want in zip(groups, expected["row_groups"]):
        stats = {}
        values = {}
        for chunk in group[1]:
            meta = chunk[3]
            path = ".".join(p.decode() for p in meta[3])
            stats[path] = (meta[12][6], meta[12][5])
            page, start = thrift_read(data, meta[9])
            values[path] = data[start:start + page[3]]
        require(group[5] == want["offset"] and group[6] == want["bytes"] and group[3] == want["rows"],
                name, f"row group at {group[5]}+{group[6]} of {group[3]} rows")
        w, s_, e, n = want["bbox"]
        packed = [struct.pack("<f", v) for v in (w, e, s_, n)]
        require(stats["bbox.xmin"][0] == packed[0] and stats["bbox.xmax"][1] == packed[1]
                and stats["bbox.ymin"][0] == packed[2] and stats["bbox.ymax"][1] == packed[3],
                name, "bbox statistics bytes")
        raw = values["id"]
        at = 0
        while at < len(raw):
            k = struct.unpack_from("<I", raw, at)[0]
            ids.append(raw[at + 4:at + 4 + k].decode())
            at += 4 + k
        raw = values["geometry"]
        for at in range(0, len(raw), 25):
            require(struct.unpack_from("<I", raw, at)[0] == 21, name, "21-byte WKB points")
            points.append(struct.unpack_from("<dd", raw, at + 9))
    check_ids_and_extent(name, expected, ids, points)


def check_service(name, data, spec):
    """The facts of an ogc/ document, re-read with the standard library."""
    import xml.etree.ElementTree as ET
    expected = spec["expected"]
    if name.startswith("tnm/"):
        doc = json.loads(data)
        require(sorted(doc) == ["errors", "items", "messages", "total"], name, "TNM keys")
        require(doc["total"] == expected["total"], name, "total")
        require([i["sourceId"] for i in doc["items"]] == expected["items"], name, "sourceIds")
        require(len(doc["errors"]) == expected.get("errors", 0), name, "errors")
        if "message" in expected:
            require(doc["messages"] == [expected["message"]], name, "message")
        for source_id, field in expected.get("missing", {}).items():
            item = [i for i in doc["items"] if i["sourceId"] == source_id][0]
            require(field not in item, name, f"{source_id} lacks {field}")
        for item in doc["items"]:
            require(item["downloadURL"].startswith(BASE_PLACEHOLDER), name, "{{base}} URL")
        return
    if name.endswith(".json"):
        doc = json.loads(data)
        if "title" in expected:
            require(doc["title"] == expected["title"], name, "title")
        if "conforms" in expected:
            got = sorted(c.rsplit("/", 1)[-1] for c in doc["conformsTo"])
            require(got == sorted(expected["conforms"]), name, f"conformance {got}")
        if "collections" in expected:
            require([c["id"] for c in doc["collections"]] == expected["collections"], name, "collections")
            require(doc["collections"][0]["extent"]["spatial"]["bbox"][0] == expected["extent"], name, "extent")
        if "columns" in expected:
            got = {k: v["type"] for k, v in doc["properties"].items() if "type" in v}
            require(got == expected["columns"], name, f"queryables {got}")
        return
    root = ET.fromstring(data)
    local = lambda tag: tag.rsplit("}", 1)[-1]
    if "version" in expected:
        require(root.get("version") == expected["version"], name, "version")
        names = [e.text for e in root.iter() if local(e.tag) == "Name"]
        require(names == expected["feature_types"], name, f"feature types {names}")
    if "default_crs" in expected:
        crs = [e.text for e in root.iter() if local(e.tag) == "DefaultCRS"]
        require(crs == [expected["default_crs"]], name, "DefaultCRS")
        formats = [e.text for e in root.iter() if local(e.tag) == "Value"]
        require(formats == expected["output_formats"], name, f"formats {formats}")
        lower = [float(v) for e in root.iter() if local(e.tag) == "LowerCorner" for v in e.text.split()]
        upper = [float(v) for e in root.iter() if local(e.tag) == "UpperCorner" for v in e.text.split()]
        require(close(lower + upper, expected["extent"]), name, "WGS84BoundingBox")
        defaults = {c.get("name"): [v.text for v in c if local(v.tag) == "DefaultValue"][0]
                    for c in root.iter() if local(c.tag) == "Constraint"}
        require((defaults["ImplementsResultPaging"] == "TRUE") == expected["paging"], name, "paging")
        require(int(defaults["CountDefault"]) == expected["count_default"], name, "CountDefault")
    if "columns" in expected:
        elements = {e.get("name"): e.get("type") for e in root.iter() if local(e.tag) == "element"}
        require(elements.get("geom") == expected["geometry"], name, "geometry")
        got = {k: v for k, v in elements.items() if k not in ("geom", "places")}
        require(got == expected["columns"], name, f"columns {got}")
    if "number_matched" in expected:
        require(int(root.get("numberMatched")) == expected["number_matched"], name, "numberMatched")
        members = [e for e in root if local(e.tag) == "member"]
        require(len(members) == expected["feature_count"], name, "members")
    if "exception_code" in expected:
        exception = [e for e in root.iter() if local(e.tag) == "Exception"][0]
        require(exception.get("exceptionCode") == expected["exception_code"], name, "exceptionCode")
        text = [e.text for e in exception if local(e.tag) == "ExceptionText"][0]
        require(text == expected["exception_text"], name, "ExceptionText")


def check_stac(name, data, spec):
    """The facts of a stac/ document or band, re-read with the standard
    library (#347)."""
    expected = spec["expected"]
    if name.endswith(".tif"):
        count = struct.unpack_from("<H", data, 8)[0]
        tags = {}
        for i in range(count):
            tag, kind, n, value = struct.unpack_from("<HHII", data, 10 + 12 * i)
            size = TYPE_SIZE[kind] * n
            raw = data[10 + 12 * i + 8:10 + 12 * i + 8 + size] if size <= 4 else data[value:value + size]
            tags[tag] = (kind, n, raw)
        width = struct.unpack_from("<H", tags[256][2])[0]
        height = struct.unpack_from("<H", tags[257][2])[0]
        require(struct.unpack_from("<H", tags[258][2])[0] == 16, name, "16 bits")
        require(struct.unpack_from("<H", tags[339][2])[0] == 1, name, "unsigned")
        offset = struct.unpack_from("<I", tags[273][2])[0]
        values = struct.unpack_from(f"<{width * height}H", data, offset)
        sx, sy, _ = struct.unpack("<3d", tags[33550][2])
        _, _, _, x0, y0, _ = struct.unpack("<6d", tags[33922][2])
        extent = [x0, y0 - height * sy, x0 + width * sx, y0]
        require(close(extent, expected["extent"]), name, f"extent {extent}")
        require(tags[42113][2].rstrip(b"\0").decode() == "0", name, "GDAL_NODATA 0")
        valid = [v for v in values if v != 0]
        require(len(values) - len(valid) == expected["nodata_count"], name, "nodata count")
        require([min(valid), max(valid)] == expected["value_range"], name, f"range {min(valid)}..{max(valid)}")
        meta = tags[42112][2].decode()
        if "scale" in expected:
            require(f'role="scale">{expected["scale"]!r}<' in meta, name, "scale")
            require(f'role="offset">{expected["offset"]!r}<' in meta, name, "offset")
        epsg = struct.unpack_from("<16H", tags[34735][2])[-1]
        require(f"EPSG:{epsg}" == spec["crs"], name, f"EPSG:{epsg}")
        return
    doc = json.loads(data)
    if "stac_version" in expected:
        require(doc["stac_version"] == expected["stac_version"], name, "stac_version")
    if "conforms" in expected:
        got = [c.rsplit("/", 1)[-1] for c in doc["conformsTo"]]
        require(got == expected["conforms"], name, f"conformance {got}")
    if "collection" in expected:
        require(doc["id"] == expected["collection"], name, "collection id")
    if "item_assets" in expected:
        require(sorted(doc["item_assets"]) == expected["item_assets"], name, "item_assets")
    if "licence_link" in expected:
        hrefs = [l["href"] for l in doc["links"] if l["rel"] == "license"]
        require(hrefs == [expected["licence_link"]], name, "licence link")
    if "items" in expected:
        require([f["id"] for f in doc["features"]] == expected["items"], name, "items")
        require(doc["numberMatched"] == expected["number_matched"], name, "numberMatched")
    if "next" in expected:
        nexts = [l["href"] for l in doc["links"] if l["rel"] == "next"]
        require(nexts == ([expected["next"]] if expected["next"] else []), name, "next")
    if "next_methods" in expected:
        methods = [l.get("method", "GET") for l in doc["links"] if l["rel"] == "next"]
        require(methods == expected["next_methods"], name, f"next methods {methods}")
    if "children" in expected:
        require([l["href"] for l in doc["links"] if l["rel"] == "child"] == expected["children"], name, "children")
    if "item_links" in expected:
        require([l["href"] for l in doc["links"] if l["rel"] == "item"] == expected["item_links"], name, "item links")
    if "item" in expected:
        require(doc["id"] == expected["item"], name, "item id")
        require(doc["properties"]["proj:epsg"] == expected["epsg"], name, "proj:epsg")
        require(doc["properties"]["eo:cloud_cover"] == expected["cloud"], name, "eo:cloud_cover")
        require(sorted(doc["assets"]) == sorted(expected["assets"]), name, f"assets {sorted(doc['assets'])}")
        for key, asset in doc["assets"].items():
            if key == "scl":
                continue
            common = asset["eo:bands"][0]["common_name"]
            require(common == key, name, f"{key} is {common}")
        query = expected.get("signed_query")
        for asset in doc["assets"].values():
            if query:
                require(asset["href"].endswith("?" + query), name, "signed href")
            else:
                require("?" not in asset["href"], name, "unsigned href")


def check_gml_page(name, data, spec):
    import xml.etree.ElementTree as ET
    expected = spec["expected"]
    root = ET.fromstring(data)
    local = lambda tag: tag.rsplit("}", 1)[-1]
    gml_id = "{http://www.opengis.net/gml/3.2}id"
    features = [m[0] for m in root if local(m.tag) == "member"]
    ids = [f.get(gml_id) for f in features]
    # pos is "lat lon" (the urn's axis order); the extent is lon/lat.
    points = []
    for f in features:
        lat, lon = (float(v) for v in [e for e in f.iter() if local(e.tag) == "pos"][0].text.split())
        points.append([lon, lat])
    check_ids_and_extent(name, expected, ids, points)
    require(int(root.get("numberMatched")) == expected["number_matched"], name, "numberMatched")
    require(int(root.get("numberReturned")) == len(features), name, "numberReturned")


def verify(files, check_hashes=True):
    """Raise SpecMismatch unless every output matches its SPEC entry."""
    require(sorted(files) == sorted(SPEC), "pack", "outputs and SPEC name the same files")
    for name, data in files.items():
        spec = SPEC[name]
        if name.startswith("stac/"):
            check_stac(name, data, spec)
        elif name.startswith("ogc-imagery/"):
            check_imagery(name, data, spec)
        elif spec["kind"] == "service":
            check_service(name, data, spec)
        elif name.endswith(".gml"):
            check_gml_page(name, data, spec)
        elif name.endswith((".geojson", ".json")):
            check_geojson(name, data, spec)
        elif name.endswith(".csv"):
            check_csv(name, data, spec)
        elif name.endswith(".tif"):
            check_tiff(name, data, spec)
        elif name.endswith(".png"):
            check_png(name, data, spec)
        elif name.endswith(".mvt"):
            check_mvt(name, data, spec)
        elif name.endswith(".parquet"):
            check_parquet(name, data, spec)
        if "clip" in spec["expected"]:
            check_clip(name, files, spec["expected"])
        if check_hashes:
            require(spec["expected"]["snapshot_id"] == "sha256:" + sha256(data), name,
                    "bytes differ from the SPEC snapshot_id; review the change and update SPEC deliberately")
    total = sum(len(d) for d in files.values())
    require(total < SIZE_CAP, "pack", f"{total} bytes exceeds {SIZE_CAP}")


def manifest(files):
    entries = {}
    for name, data in files.items():
        spec = SPEC[name]
        entries[name] = {
            "bytes": len(data),
            "sha256": sha256(data),
            "kind": spec["kind"],
            "crs": spec["crs"],
            "axis_order": spec["axis_order"],
            "expected": spec["expected"],
        }
    document = {
        "pack": "catalog-fixture-pack",
        "pack_version": 1,
        "generator": GENERATOR,
        "licence": LICENCE,
        "outputs": entries,
    }
    return (json.dumps(document, sort_keys=True, indent=2) + "\n").encode()


def generate(check_hashes=True):
    """Every file of the pack (outputs plus manifest.json), verified."""
    files = outputs()
    verify(files, check_hashes)
    return {**files, "manifest.json": manifest(files)}


def check(directory):
    """Differences between `directory` and freshly generated bytes."""
    problems = []
    expected = generate()
    for name, data in expected.items():
        path = directory / name
        if not path.is_file():
            problems.append(f"missing {name}")
        elif path.read_bytes() != data:
            problems.append(f"differs {name}")
    allowed = set(expected) | HAND_WRITTEN
    for path in sorted(directory.rglob("*")):
        if path.is_file() and path.relative_to(directory).as_posix() not in allowed:
            problems.append(f"unexpected {path.relative_to(directory).as_posix()}")
    for name in HAND_WRITTEN:
        if not (directory / name).is_file():
            problems.append(f"missing {name}")
    return problems


def write(directory):
    for name, data in generate().items():
        path = directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="compare with the pack directory")
    mode.add_argument("--write", action="store_true", help="write the pack directory")
    mode.add_argument("--print-hashes", action="store_true",
                      help="print each output's sha256 without checking SPEC hashes")
    parser.add_argument("--out", type=Path, default=PACK_DIR, help="pack directory")
    args = parser.parse_args(argv)
    try:
        if args.print_hashes:
            for name, data in outputs().items():
                print(f"sha256:{sha256(data)}  {name}")
            return 0
        if args.write:
            write(args.out)
            print(f"wrote {len(SPEC)} fixtures and manifest.json to {args.out}")
            return 0
        problems = check(args.out)
    except SpecMismatch as error:
        print(f"catalog fixtures: {error}", file=sys.stderr)
        return 1
    for problem in problems:
        print(f"catalog fixtures: {problem}", file=sys.stderr)
    if not problems:
        print(f"catalog fixtures: {len(SPEC)} outputs match {args.out}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
