#!/usr/bin/env python3
"""Pin Overture's GeoParquet parts into the bundled descriptors (#340).

For each Overture descriptor in engine/crates/carto-catalog/assets/
descriptors.json whose `source_location` is
`s3://overturemaps-us-west-2/release/<release>/theme=<t>/type=<y>/`, list
the release's parts with anonymous S3 ListObjectsV2 over HTTPS (XML,
paged), then for each part read its size, ETag and Last-Modified and the
GeoParquet `geo` bbox from its footer (an 8-byte trailer range GET, then
the footer range). The parts go into the part index beside the bundle,
engine/crates/carto-catalog/assets/overture-parts.json, keyed by
descriptor id, as

    {"location": "https://overturemaps-us-west-2.s3.us-west-2.amazonaws.com/<key>",
     "bytes": N, "sha256": null, "etag": "\\"…-N\\"", "last_modified": "…",
     "bbox": {"west": …, "south": …, "east": …, "north": …}}

so the app's resolve_release knows every part and its extent offline and
asks S3 only about the parts whose bbox meets the area. The index is kept
out of descriptors.json because the descriptor is what
catalog.dataset.describe returns, and the assistant presents at most
8192 bytes of a result; the catalog attaches the index as each
descriptor's never-serialized `part_index` and shows only its summary. `sha256` stays
null: S3 ETags of multipart objects are not content digests, and nothing
downloads a whole part. The bbox is the part's own `geo` metadata, never
computed here.

Standard library only. Network; never run by tests.

    python3 scripts/overture-parts.py --check   # the committed parts are what S3 lists now
    python3 scripts/overture-parts.py --write   # rewrite the part index (review the diff)
"""
import argparse
import concurrent.futures
import json
import re
import struct
import sys
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BUNDLE = ROOT / "engine/crates/carto-catalog/assets/descriptors.json"
INDEX = ROOT / "engine/crates/carto-catalog/assets/overture-parts.json"
BUCKET = "overturemaps-us-west-2"
BASE = f"https://{BUCKET}.s3.us-west-2.amazonaws.com"
S3_NS = "{http://s3.amazonaws.com/doc/2006-03-01/}"
TIMEOUT = 60
USER_AGENT = "better-cartography-overture-parts/1"


def get(url, byte_range=None):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    if byte_range:
        request.add_header("Range", byte_range)
    with urllib.request.urlopen(request, timeout=TIMEOUT) as response:
        return response.read(), response.headers


def list_keys(prefix):
    """Every object under `prefix` (paged ListObjectsV2), in key order."""
    objects, token = [], None
    while True:
        query = {"list-type": "2", "prefix": prefix}
        if token:
            query["continuation-token"] = token
        body, _ = get(f"{BASE}/?{urllib.parse.urlencode(query)}")
        root = ET.fromstring(body)
        for item in root.iter(f"{S3_NS}Contents"):
            key = item.find(f"{S3_NS}Key").text
            if key.endswith(".parquet"):
                objects.append(key)
        if root.findtext(f"{S3_NS}IsTruncated") != "true":
            return sorted(objects)
        token = root.findtext(f"{S3_NS}NextContinuationToken")


def geo_bbox(footer):
    """The `geo` metadata's primary-column bbox, read from the footer bytes:
    the key-value pair's value is the JSON object after the `geo` key."""
    at = footer.rfind(b'{"version"')
    while at >= 0:
        try:
            geo, _ = json.JSONDecoder().raw_decode(footer[at:].decode("utf-8", "replace"))
            column = geo["columns"][geo["primary_column"]]
            if column.get("encoding") != "WKB":
                raise SystemExit(f"unexpected geometry encoding {column.get('encoding')}")
            west, south, east, north = column["bbox"][:4]
            return {"west": west, "south": south, "east": east, "north": north}
        except (ValueError, KeyError):
            at = footer.rfind(b'{"version"', 0, at)
    raise SystemExit("no GeoParquet geo metadata in the footer")


def part(key):
    url = f"{BASE}/{key}"
    tail, headers = get(url, "bytes=-8")
    if tail[4:] != b"PAR1":
        raise SystemExit(f"{url}: not a Parquet file")
    length = int(re.search(r"/(\d+)$", headers["Content-Range"]).group(1))
    footer_len = struct.unpack("<I", tail[:4])[0]
    footer, _ = get(url, f"bytes={length - 8 - footer_len}-{length - 9}")
    return {
        "location": url,
        "bytes": length,
        "sha256": None,
        "etag": headers["ETag"],
        "last_modified": headers["Last-Modified"],
        "bbox": geo_bbox(footer),
    }


def prefix_of(descriptor):
    location = descriptor["source_location"]
    head = f"s3://{BUCKET}/"
    if not location.startswith(head) or not location.endswith("/"):
        raise SystemExit(f"{descriptor['id']}: unexpected source_location {location}")
    return location[len(head):]


def pinned(bundle, only=None):
    """Fresh parts per Overture descriptor id."""
    out = {}
    for d in bundle["descriptors"]:
        if d["provider_id"] != "overture" or (only and d["id"] not in only):
            continue
        keys = list_keys(prefix_of(d))
        if not keys:
            raise SystemExit(f"{d['id']}: no parts under {prefix_of(d)}: release retired?")
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            out[d["id"]] = list(pool.map(part, keys))
        print(f"{d['id']}: {len(keys)} parts, {sum(p['bytes'] for p in out[d['id']])} bytes",
              file=sys.stderr)
    return out


def dump(bundle):
    return json.dumps(bundle, indent=2, ensure_ascii=False) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    parser.add_argument("--dataset", action="append", help="only this descriptor id")
    args = parser.parse_args(argv)
    bundle = json.loads(BUNDLE.read_text())
    text = INDEX.read_text()
    index = json.loads(text)
    if dump(index) != text:
        raise SystemExit(f"{INDEX} is not in the canonical layout")
    releases = {d["release"]["id"] for d in bundle["descriptors"] if d["provider_id"] == "overture"}
    if releases != {index["release"]}:
        raise SystemExit(f"{INDEX} is for release {index['release']}, the descriptors for {releases}")
    fresh = pinned(bundle, args.dataset)
    problems = []
    for d in bundle["descriptors"]:
        if d["id"] not in fresh:
            continue
        committed_parts = index["parts"].get(d["id"], [])
        if args.write:
            index["parts"][d["id"]] = fresh[d["id"]]
        elif committed_parts != fresh[d["id"]]:
            committed = {a["location"] for a in committed_parts}
            live = {a["location"] for a in fresh[d["id"]]}
            problems.append(f"{d['id']}: committed parts differ from S3 "
                            f"({len(committed - live)} gone, {len(live - committed)} new, "
                            f"{len(committed & live)} listed in both)")
    if args.write:
        INDEX.write_text(dump(index))
        print(f"wrote {sum(len(v) for v in fresh.values())} parts into {INDEX}")
        return 0
    for problem in problems:
        print(f"overture parts: {problem}", file=sys.stderr)
    if not problems:
        print(f"overture parts: {', '.join(fresh)} match S3")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
