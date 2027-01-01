#!/usr/bin/env python3
"""Regenerate the synthetic Overture seam fixture (pyarrow 27.0.0).

Every row is invented. Two polygon parts share one crossing feature. The
north-east candidate is inside the selected envelope but outside the
triangle. Padding on an unrequested column catches whole-group downloads.
The JSON envelope keeps test-only bytes out of the production catalog.
"""
import base64
import hashlib
import json
from pathlib import Path
import struct

import pyarrow as pa
import pyarrow.parquet as pq

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "testdata/overture-district.json"
META = ROOT / "engine/crates/carto-catalog/assets/overture-district-pins.json"


def shape(kind, x, y):
    vertices = [(x, y), (x + .001, y), (x + .001, y + .001), (x, y + .001), (x, y)]
    if kind == "Point":
        return struct.pack("<BIdd", 1, 1, x, y), [x, y, x, y]
    if kind == "LineString":
        return struct.pack("<BIIdddd", 1, 2, 2, x, y, x + .001, y + .001), [x, y, x + .001, y + .001]
    return (struct.pack("<BIII", 1, 3, 1, 5) + b"".join(struct.pack("<dd", *v) for v in vertices),
            [x, y, x + .001, y + .001])


def write(kind, rows):
    records, boxes = [], []
    for key, x, y, height in rows:
        wkb, bounds = shape(kind, x, y)
        boxes.append(bounds)
        records.append({"id": key, "geometry": wkb, "bbox": dict(zip(["xmin", "ymin", "xmax", "ymax"], bounds)),
                        "names": {"primary": "Local " + key, "unused": "not selected"},
                        "taxonomy": {"primary": "test"}, "confidence": .75, "height": height,
                        "num_floors": 3, "min_height": 0., "class": "yes", "subtype": "local",
                        "building_id": "parent", "country": "DE", "admin_level": 4, "division_id": "parent",
                        "is_land": True, "surface": "test", "is_intermittent": False, "version": 1,
                        "street": "Test", "number": "1", "postcode": "00000", "postal_city": "Test",
                        "sources": "not selected " * 512})
    bbox = [(min if i < 2 else max)(box[i] for box in boxes) for i in range(4)]
    geo = {"version": "1.1.0", "primary_column": "geometry", "columns": {"geometry": {
        "encoding": "WKB", "geometry_types": [kind], "bbox": bbox}}}
    table = pa.Table.from_pylist(records)
    for name in ["num_floors", "version", "admin_level"]:
        table = table.set_column(table.schema.get_field_index(name), name, table[name].cast(pa.int32()))
    table = table.replace_schema_metadata({b"geo": json.dumps(geo).encode()})
    stream = pa.BufferOutputStream()
    pq.write_table(table, stream, compression="zstd", row_group_size=2, use_dictionary=True,
                   write_statistics=[k for k in table.column_names if k != "sources"] +
                   ["bbox.xmin", "bbox.xmax", "bbox.ymin", "bbox.ymax"])
    body = stream.getvalue().to_pybytes()
    return base64.b64encode(body).decode(), {
        "etag": '"' + hashlib.sha256(body).hexdigest()[:16] + '"', "bytes": len(body),
        "bbox": dict(zip(["west", "south", "east", "north"], bbox))}


def main():
    assert pa.__version__ == "27.0.0"
    seam = ("crossing", 13.3945, 52.5145, 12.)
    left = ("left", 13.391, 52.511, 15.)
    right = ("right", 13.396, 52.511, 30.)
    outside = ("outside", 13.398, 52.518, 60.)
    parts, pins = {}, {}
    for name, kind, rows in [("west", "Polygon", [left, seam, outside]),
                             ("east", "Polygon", [seam, right]),
                             ("points", "Point", [left, outside]),
                             ("lines", "LineString", [left, outside])]:
        parts[name], pins[name] = write(kind, rows)
    data = {"parts": parts,
            "district": {"type": "FeatureCollection", "features": [{"type": "Feature",
                "properties": {"name": "District"}, "geometry": {"type": "Polygon", "coordinates": [[
                    [13.39, 52.51], [13.40, 52.51], [13.39, 52.52], [13.39, 52.51]]]}}]},
            "request": {"dataset_id": "overture.buildings",
                        "area": {"kind": "typed_bounds", "bounds": {"west": 13.39, "south": 52.51,
                                                                   "east": 13.40, "north": 52.52}},
                        "service_options": {"overture": {"fields": ["height"], "split": True}}},
            "invalid_field": "height/not-a-field"}
    OUT.write_text(json.dumps(data, indent=2) + "\n")
    META.write_text(json.dumps(pins, indent=2) + "\n")


if __name__ == "__main__":
    main()
