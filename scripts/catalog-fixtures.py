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


def tiff(width, height, values, scale, tiepoint, geokeys, unit, nodata=None):
    """A little-endian, uncompressed, single-strip Float32 GeoTIFF."""
    pixels = b"".join(struct.pack("<f", v) for v in values)
    assert len(pixels) == width * height * 4
    metadata = ('<GDALMetadata>\n  <Item name="UNITTYPE" sample="0" role="unittype">'
                f"{unit}</Item>\n</GDALMetadata>\n").encode() + b"\0"
    entries = [
        (256, SHORT, [width]),
        (257, SHORT, [height]),
        (258, SHORT, [32]),
        (259, SHORT, [1]),
        (262, SHORT, [1]),
        (273, LONG, None),  # StripOffsets, filled below
        (277, SHORT, [1]),
        (278, SHORT, [height]),
        (279, LONG, [len(pixels)]),
        (284, SHORT, [1]),
        (339, SHORT, [3]),
        (33550, DOUBLE, scale),
        (33922, DOUBLE, tiepoint),
        (34735, SHORT, geokeys),
        (42112, ASCII, metadata),
    ]
    if nodata is not None:
        entries.append((42113, ASCII, (repr(nodata).removesuffix(".0")).encode() + b"\0"))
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
    }
    for i in range(len(PAGES)):
        files[f"pages/page-{i + 1}.json"] = page(i)
    for (z, x, y), height in TERRARIUM.items():
        files[f"tiles/terrarium/{z}/{x}/{y}.png"] = terrarium_png(height)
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


def verify(files, check_hashes=True):
    """Raise SpecMismatch unless every output matches its SPEC entry."""
    require(sorted(files) == sorted(SPEC), "pack", "outputs and SPEC name the same files")
    for name, data in files.items():
        spec = SPEC[name]
        if name.endswith((".geojson", ".json")):
            check_geojson(name, data, spec)
        elif name.endswith(".csv"):
            check_csv(name, data, spec)
        elif name.endswith(".tif"):
            check_tiff(name, data, spec)
        elif name.endswith(".png"):
            check_png(name, data, spec)
        elif name.endswith(".mvt"):
            check_mvt(name, data, spec)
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
