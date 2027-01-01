#!/usr/bin/env python3
"""Build the compact Buildings cost guide from verified footers (#1149).

Optional maintainer command, requires pyarrow. Reads only the already
reviewed release at the embedded AWS host. A cost guide contains no rows.
Each record stores an opaque ETag for identity, the metadata size, group
count and compressed chunk totals in fields order. Recheck this index on
any Buildings release update. Missing estimates never authorize transfer.
"""
import argparse
import json
import runpy
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

PARTS = runpy.run_path(str(Path(__file__).with_name("overture-parts.py")))
OUTPUT = PARTS["INDEX"].with_name("overture-building-costs.json")
FIELDS = ["id", "geometry", "bbox.xmin", "bbox.xmax", "bbox.ymin", "bbox.ymax",
          "names.primary", "class", "num_floors", "height"]


def record(asset, body):
    import pyarrow as pa
    import pyarrow.parquet as pq
    file = pq.ParquetFile(pa.BufferReader(body))
    names = [c.path for c in file.schema]
    totals = [sum(file.metadata.row_group(i).column(names.index(field)).total_compressed_size
                  for i in range(file.metadata.num_row_groups)) for field in FIELDS]
    return [asset["etag"], len(body), file.metadata.num_row_groups, totals]


def read(asset):
    url = asset["location"]
    if not url.startswith(PARTS["BASE"] + "/release/") or "?" in url:
        raise SystemExit("unreviewed origin")
    size = asset["bytes"]

    def span(start, stop):
        region = f"{start}-{stop - 1}"
        data, headers = PARTS["get"](url, f"bytes={region}")
        if (len(data) != stop - start or headers.get("ETag") != asset["etag"]
                or headers.get("Content-Range") != f"bytes {region}/{size}"):
            raise SystemExit("changed part")
        return data

    tail = span(size - 8, size)
    length = int.from_bytes(tail[:4], "little")
    if tail[4:] != b"PAR1" or length > min(size - 12, PARTS["MAX_METADATA"]):
        raise SystemExit("invalid trailer")
    footer = span(size - 8 - length, size - 8)
    if PARTS["geo_bbox"](footer) != asset["bbox"]:
        raise SystemExit("changed coverage")
    return record(asset, b"PAR1" + footer + tail)


def output(release, rows):
    return (f'{{"release":{json.dumps(release)},"fields":{json.dumps(FIELDS)},"parts":[\n'
            + ",\n".join(json.dumps(row) for row in rows) + "\n]}\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--write", action="store_true", help="rewrite the committed cost guide")
    args = parser.parse_args()
    index = json.loads(PARTS["INDEX"].read_text())
    with ThreadPoolExecutor(3) as pool:
        data = output(index["release"], pool.map(read, index["parts"]["overture.buildings"]))
    if args.write:
        OUTPUT.write_text(data)
    elif OUTPUT.read_text() != data:
        raise SystemExit("Overture Buildings cost guide needs review")


if __name__ == "__main__":
    main()
