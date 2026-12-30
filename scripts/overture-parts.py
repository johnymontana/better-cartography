#!/usr/bin/env python3
"""Pin Overture's GeoParquet parts into the bundled descriptors (#340).

For each Overture descriptor in engine/crates/carto-catalog/assets/
descriptors.json whose `source_location` is
`s3://overturemaps-us-west-2/release/<release>/theme=<t>/type=<y>/`, list
the pinned STAC collection and cross-check each part boundary against
the GeoParquet footer. List the release's parts with anonymous S3 ListObjectsV2 over HTTPS (XML,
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
import math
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
MAX_METADATA = 16 * 1024 * 1024
MAX_PARTS = 2048
USER_AGENT = "better-cartography-overture-parts/1"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise SystemExit("S3 redirected the request. Review the destination before pinning.")


def get(url, byte_range=None):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    if byte_range:
        request.add_header("Range", byte_range)
    with urllib.request.build_opener(NoRedirect).open(request, timeout=TIMEOUT) as response:
        if response.geturl() != url or response.status != (206 if byte_range else 200):
            raise SystemExit(f"unexpected redirect or HTTP status {response.status}")
        limit = 8 if byte_range == "bytes=-8" else MAX_METADATA
        body = response.read(limit + 1)
        if len(body) > limit:
            raise SystemExit(f"response exceeds the {limit}-byte metadata budget")
        return body, response.headers


def list_keys(prefix):
    """Every object under `prefix` (paged ListObjectsV2), in key order."""
    objects, tokens, token = set(), set(), None
    while True:
        query = {"list-type": "2", "prefix": prefix}
        if token:
            query["continuation-token"] = token
        body, _ = get(f"{BASE}/?{urllib.parse.urlencode(query)}")
        root = ET.fromstring(body)
        for item in root.iter(f"{S3_NS}Contents"):
            key = item.find(f"{S3_NS}Key").text
            if key.endswith(".parquet"):
                if (not key.startswith(prefix) or not re.fullmatch(r"part-[a-z0-9.-]+[.]parquet", key[len(prefix):])
                        or key in objects or len(objects) >= MAX_PARTS):
                    raise SystemExit("invalid, repeated or excess part key")
                objects.add(key)
        truncated = root.findtext(f"{S3_NS}IsTruncated")
        if truncated == "false":
            return sorted(objects)
        if truncated != "true":
            raise SystemExit("S3 did not confirm whether the listing is complete")
        token = root.findtext(f"{S3_NS}NextContinuationToken")
        if not token or token in tokens or len(tokens) >= 8:
            raise SystemExit("missing, repeated or excess continuation token")
        tokens.add(token)


def geo_bbox(footer):
    """Read the exact geo value, independent of the order of its JSON fields."""
    # Parquet uses Thrift Compact. The KeyValue pair has two consecutive
    # binary fields, the key 'geo' and its unsigned-varint-length JSON value.
    marker = b"\x18\x03geo\x18"
    if footer.count(marker) != 1:
        raise SystemExit("missing or ambiguous GeoParquet geo metadata")
    pos = footer.index(marker) + len(marker)
    length = 0
    for shift in range(0, 35, 7):
        if pos >= len(footer):
            raise SystemExit("truncated GeoParquet metadata")
        byte = footer[pos]
        pos += 1
        length |= (byte & 127) << shift
        if byte < 128:
            break
    else:
        raise SystemExit("invalid GeoParquet metadata length")
    if pos + length > len(footer):
        raise SystemExit("truncated GeoParquet metadata")
    try:
        geo = json.loads(footer[pos:pos + length])
        column = geo["columns"]["geometry"]
        if geo["primary_column"] != "geometry" or column["encoding"] != "WKB" or "crs" in column:
            raise SystemExit("expected a WKB geometry column in default CRS84")
        west, south, east, north = column["bbox"]
        # Preserve outward rounding at the dateline on the gated Land Cover grid.
        if (not all(math.isfinite(x) for x in column["bbox"])
                or not -180.001 <= west <= east <= 180.001 or not -90 <= south <= north <= 90):
            raise SystemExit("invalid GeoParquet bounds")
        return {"west": west, "south": south, "east": east, "north": north}
    except (ValueError, KeyError, TypeError) as error:
        raise SystemExit("invalid GeoParquet metadata") from error


def part(key):
    url = f"{BASE}/{key}"
    tail, headers = get(url, "bytes=-8")
    if len(tail) != 8 or tail[4:] != b"PAR1":
        raise SystemExit(f"{url}: not a Parquet file")
    content_range = headers.get("Content-Range", "")
    span = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", content_range)
    if not span or not re.fullmatch(r'"[a-f0-9]+(?:-\d+)?"', headers.get("ETag", "")):
        raise SystemExit("missing or malformed trailer range or ETag")
    first, last, length = map(int, span.groups())
    footer_len = struct.unpack("<I", tail[:4])[0]
    if ((first, last) != (length - 8, length - 1)
            or not 0 < footer_len <= min(MAX_METADATA, length - 12)):
        raise SystemExit("invalid trailer offsets")
    region = f"{length - 8 - footer_len}-{length - 9}"
    footer, check = get(url, f"bytes={region}")
    if (len(footer) != footer_len or check.get("Content-Range") != f"bytes {region}/{length}"
            or check.get("ETag") != headers["ETag"]):
        raise SystemExit("changed part or incorrect footer range")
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
    expected = f"{head}release/{descriptor['release']['id']}/"
    if not location.startswith(expected) or not location.endswith("/"):
        raise SystemExit(f"{descriptor['id']}: unexpected source_location {location}")
    return location[len(head):]


def check_collection(descriptor, parts):
    """Cross-check every STAC extent in order against the pinned S3 release."""
    prefix = prefix_of(descriptor)
    if not re.fullmatch(r"release/[0-9.-]+/theme=[a-z_]+/type=[a-z_]+/", prefix):
        raise SystemExit("invalid release, theme or type")
    _, release, theme, kind, _ = prefix.split("/")
    root = f"https://stac.overturemaps.org/{release}/{theme[6:]}/{kind[5:]}/"
    collection = json.loads(get(root + "collection.json")[0])
    if collection.get("type") != "Collection" or collection.get("id") != kind[5:]:
        raise SystemExit("unexpected Overture STAC collection")
    links = [link["href"] for link in collection["links"] if link["rel"] == "item"]
    # The first extent is the collection. A single-item collection supplies
    # just its own extent. The rest are ordered exactly like the item links.
    extents = collection["extent"]["spatial"]["bbox"]
    if len(parts) != 1:
        extents = extents[1:]
    if len(parts) != len(links) or len(parts) != len(extents):
        raise SystemExit("STAC and AWS disagree on the number of parts")
    for n, (asset, url, extent) in enumerate(zip(parts, links, extents)):
        if (url != f"{root}{n:05}/{n:05}.json"
                or not asset["location"].startswith(f"{BASE}/{prefix}part-{n:05}-")):
            raise SystemExit("unexpected STAC or AWS part identity")
        box = asset["bbox"]
        bounds = [box[k] for k in ("west", "south", "east", "north")]
        if kind == "type=land_cover":
            # That grid rounds outwards beyond the dateline in four
            # footers. STAC clamps to the dateline. Preserve the footer.
            bounds[0], bounds[2] = max(-180, bounds[0]), min(180, bounds[2])
        if bounds != extent:
            raise SystemExit("STAC extent differs from the verified GeoParquet extent")


def pinned(bundle, only=None):
    """Fresh parts per Overture descriptor id."""
    out = {}
    for d in bundle["descriptors"]:
        if d["provider_id"] != "overture" or (only and d["id"] not in only):
            continue
        keys = list_keys(prefix_of(d))
        if not keys:
            raise SystemExit(f"{d['id']}: no parts under {prefix_of(d)}: release retired?")
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            out[d["id"]] = list(pool.map(part, keys))
        check_collection(d, out[d["id"]])
        print(f"{d['id']}: {len(keys)} parts, {sum(p['bytes'] for p in out[d['id']])} bytes",
              file=sys.stderr)
    if only and set(only) != set(out):
        raise SystemExit("unknown Overture dataset")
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
