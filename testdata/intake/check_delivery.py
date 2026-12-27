"""Read the documented sites delivery with standard-library readers."""

import csv
import json
import sqlite3
import struct
import sys
from pathlib import Path


def point(blob):
    """Read one 2D GeoPackage point, including its WKB byte order."""
    assert blob[:2] == b"GP" and blob[2] == 0 and blob[3] & 0x30 == 0
    endian = "<" if blob[3] & 1 else ">"
    assert struct.unpack_from(endian + "i", blob, 4)[0] == 4326
    start = 8 + [0, 32, 48, 48, 64][(blob[3] >> 1) & 7]
    kind, x, y = struct.unpack_from(("<" if blob[start] else ">") + "Idd", blob, start + 1)
    assert kind == 1
    return [x, y]


def check(directory):
    rows = [("001", "North", 3), ("002", "São João", None)]
    coords = [[-110, 43], [-111, 44]]
    uri = (directory / "delivery.gpkg").resolve().as_uri() + "?mode=ro&immutable=1"
    with sqlite3.connect(uri, uri=True) as db:
        assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
        assert sorted(db.execute("SELECT table_name, data_type FROM gpkg_contents")) == [
            ("notes", "attributes"), ("sites", "features")
        ]
        assert db.execute(
            "SELECT geometry_type_name, srs_id, z, m FROM gpkg_geometry_columns"
        ).fetchall() == [("POINT", 4326, 0, 0)]
        assert [col[1:3] for col in db.execute("PRAGMA table_info(sites)")][2:] == [
            ("identifier", "TEXT"), ("name", "TEXT"), ("value", "INTEGER")
        ]
        assert db.execute("SELECT identifier, name, value FROM sites ORDER BY fid").fetchall() == rows
        assert db.execute("SELECT identifier, name, value FROM notes ORDER BY fid").fetchall() == [
            ("001", "North", "3"), ("002", "São João", None)
        ]
        assert [point(g) for g, in db.execute("SELECT geom FROM sites ORDER BY fid")] == coords
    geo = json.loads((directory / "sites.geojson").read_text(encoding="utf-8"))
    assert geo["type"] == "FeatureCollection" and len(geo["features"]) == len(rows)
    for feature, row, xy in zip(geo["features"], rows, coords):
        assert feature["geometry"] == {"type": "Point", "coordinates": xy}
        assert feature["properties"] == dict(zip(["identifier", "name", "value"], row))
    with (directory / "sites.csv").open(encoding="utf-8", newline="") as f:
        assert list(csv.reader(f)) == [
            ["identifier", "name", "value", "x", "y"],
            ["001", "North", "3", "-110.0", "43.0"],
            ["002", "São João", r"\N", "-111.0", "44.0"],
        ]
    print("Verified both tables, mapped fields, types, nulls and XY in GeoPackage, GeoJSON and CSV.")


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("Run python3 testdata/intake/check_delivery.py OUTPUT_DIRECTORY")
    check(Path(sys.argv[1]))
