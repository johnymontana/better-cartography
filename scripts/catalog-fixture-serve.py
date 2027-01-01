#!/usr/bin/env python3
"""Serve the catalog fixture pack on loopback, slowly, for native QA of #336.

The app's debug launch argument `--catalog-fixture-url` points the fixture
provider (`fixture.places`) at this server. It answers HEAD and GET with
Content-Length, a strong ETag and byte ranges (206), so the acquisition job
takes its normal path, and it sends each body at `--rate` bytes per second
so the toolbar pill and the job card can be seen and cancelled mid-download.
Standard library only; it binds 127.0.0.1 and serves only the pack.

Overture's release keys (#340),
`/release/<release>/theme=places/type=place/part-<n>.parquet`, serve the
pack's `vector/overture/part-<n>.parquet`, so `carto catalog add
--overture-base-url` runs on loopback too.

With `--require-key TOKEN` (#338) the keyed dataset `fixture.places_keyed`
(the same file under `/keyed/`) answers 401 unless the request carries
`Authorization: Bearer TOKEN`; the token is never printed or logged.

Usage (from the repository root):

    python3 scripts/catalog-fixture-serve.py [--port 8765] [--rate 100] [--require-key TOKEN]
"""
import argparse
import base64
import functools
import hashlib
import hmac
import http.server
import json
import re
import runpy
import socketserver
import sys
import time
from pathlib import Path

PACK = Path(__file__).resolve().parent.parent / "testdata" / "catalog-fixtures"


SURVEY = PACK.parent / "terrain" / "usgs-project"
PRODUCTS = "/api/v1/products"
PROJECTS = "/StagedProducts/Elevation/1m/Projects/"
SEAMLESS = PACK.parent / "terrain" / "usgs-seamless"
S1M_PATH = "/StagedProducts/Elevation/S1M/"
S1M_INDEX = "/s1m/index"


WORLD_COVER = "/v200/2021/map/ESA_WorldCover_10m_2021_v200_N39W108_Map.tif"


@functools.lru_cache(maxsize=1)
def worldcover_fixture():
    """Generate one sparse synthetic tile on the first loopback request only."""
    return runpy.run_path(str(Path(__file__).with_name("catalog-fixtures.py")))["worldcover_smoke_tile"]()


def seamless_fixture(route, port):
    """Serve the two Florida seam windows, current grid index and source polygons."""
    if route in (PRODUCTS, S1M_INDEX):
        name = "products.json" if route == PRODUCTS else "index.json"
        return (SEAMLESS / name).read_text(encoding="utf-8").replace(
            "{{base}}", f"http://127.0.0.1:{port}").encode()
    for tile in ("n0450e1510", "n0450e1520"):
        stem = f"{S1M_PATH}n04e15/{tile}/S1M_{tile}_20260821"
        if route == stem + ".tif":
            return (SEAMLESS / f"{tile}.tif").read_bytes().ljust(1048576, b"\0")
        if route == stem + ".gpkg":
            return (SEAMLESS / f"{tile}.gpkg").read_bytes()
    return None


def survey_fixture(route, port):
    """Only the fixed two-survey Boulder replay is available, in reverse order."""
    listing = json.loads((SURVEY / "products.json").read_text(encoding="utf-8"))
    items = listing["items"][1::-1]
    if route == PRODUCTS:
        return json.dumps({"total": 2, "errors": [], "items": items}).replace(
            "{{base}}", f"http://127.0.0.1:{port}").encode()
    for item in items:
        tile = item["downloadURL"].removeprefix("{{base}}")
        metadata = tile.replace("/TIFF/", "/metadata/").replace(".tif", ".xml")
        if route == metadata:
            return (SURVEY / metadata.rsplit("/", 1)[-1]).read_bytes()
        if route == tile and item["sourceId"] == "69c20ed7b66b01d6ebf33c9a":
            return (SURVEY / "x47y443.tif").read_bytes().ljust(item["sizeInBytes"], b"\0")
    return None


KEYED = "/keyed/"
OVERTURE = re.compile(r"/release/[0-9.-]+/theme=places/type=place/(part-\d+\.parquet)")


CENSUS_ROUTES = {
    "/cb_2025_us_county_20m.zip": (907162, "745a193ddcb63337befa83a55c031c0fdd0c16a66fd12b56e2f274829624bb65"),
    "/cb_2024_us_county_20m.zip": (900230, "c9a54fd95422436b8822e0b070a45a9bc3de08eb13f943cdba66e7a9c2a135ff"),
}


def swiss_fixture():
    """Two pages of the pinned Matterhorn index with synthetic 2 m seam tiles."""
    tiff = runpy.run_path(str(Path(__file__).with_name("catalog-fixtures.py")))["tiff"]
    items = json.loads((PACK.parents[1] / "engine/crates/carto-catalog/assets/swissalti3d-alps.json")
                       .read_text(encoding="utf-8"))
    responses = {}
    for east in (2616, 2617):
        item_id = f"swissalti3d_2024_{east}-1091"
        item = next(i for i in items if i["id"] == item_id)
        asset = item["assets"][f"{item_id}_2_2056_5728.tif"]
        # Same synthetic LV95 samples as the Rust acquisition replay. Only the
        # two surveyed heights at the tile seam come from production.
        west = east == 2616
        heights = [4400.0 if west else 4410.0] * (500 * 500)
        heights[152 * 500 + (499 if west else 0)] = 4470.1973 if west else 4469.394
        tile = tiff(500, 500, heights, [2, 2, 0], [0, 0, 0, east * 1000, 1092000, 0],
                    [1, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, 2056],
                    "m", nodata=-9999)
        asset["file:checksum"] = "1220" + hashlib.sha256(tile).hexdigest()
        responses[asset["href"].removeprefix("https://data.geo.admin.ch")] = tile
    root = "/api/stac/v1"
    collection = "ch.swisstopo.swissalti3d"
    pages = {
        "/": {"stac_version": "1.0.0", "conformsTo": ["https://api.stacspec.org/v1.0.0/item-search"]},
        "/collections/" + collection: {"stac_version": "1.0.0", "id": collection, "license": "proprietary"},
        "/search": {"features": items[:3], "numberMatched": len(items),
                    "links": [{"rel": "next", "href": "?cursor=2"}]},
        "/search?cursor=2": {"features": items[3:], "links": []},
    }
    responses.update({root + path: json.dumps(page).encode() for path, page in pages.items()})
    return responses


def handler(rate: int, key, census=None, water=None, refresh=False, swiss=None, gbopen=False):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def resolve(self):
            # One HTTP/1.1 connection may alternate archives and JSON pages.
            self.archive = self.survey = False
            self.water = water is not None and self.path in water
            if self.path.split("?", 1)[0] == WORLD_COVER:
                if self.path != WORLD_COVER or "Authorization" in self.headers:
                    self.send_error(404)
                    return None
                self.survey = True
                return worldcover_fixture()
            if self.water:
                return water[self.path]
            route = self.path.split("?", 1)[0]
            if swiss and route in swiss:
                self.survey = True
                if route == "/api/stac/v1/search" and self.path != route + "?cursor=2":
                    if not re.fullmatch(r"/api/stac/v1/search\?collections=ch\.swisstopo\.swissalti3d"
                                        r"&bbox=7\.65\d+,45\.97\d+,7\.65\d+,45\.97\d+&limit=100", self.path):
                        self.send_error(404)
                        return None
                    return swiss[route]
                if self.path not in swiss:
                    self.send_error(404)
                    return None
                return swiss[self.path]
            if route == "/gbopen/multipart.geojson":
                # The reviewed file is public and clipped locally. Reject
                # any credentials or location parameters sent by mistake.
                if not gbopen or self.path != route or "Authorization" in self.headers:
                    self.send_error(404)
                    return None
                return (PACK.parent / "boundary-examples/multipart.geojson").read_bytes()
            if refresh and route == "/refresh/vector/places-v1.geojson":
                # The original delivery, including Prepare Offline, always
                # reads v1. Only the smoke refresh reads the competing edit.
                return (PACK / "vector/places-v1.geojson").read_bytes().replace(
                    b'"name":"Dunmore","population":80',
                    b'"name":"Dunmore Hill","population":92')
            self.archive = route == "/rivers-na.zip" or (census is not None and route in census)
            if self.archive:
                if route != "/rivers-na.zip":
                    return census[route]
                hydro = json.loads((PACK.parent / "hydrosheds/fixtures.json").read_text())
                return base64.b64decode(hydro["rivers-na"]["zip"], validate=True)
            seamless = (route == S1M_INDEX or route.startswith(S1M_PATH)
                        or (route == PRODUCTS and "S1M" in self.path))
            self.survey = seamless or route == PRODUCTS or route.startswith(PROJECTS)
            if self.survey:
                reply = seamless_fixture if seamless else survey_fixture
                body = reply(route, self.server.server_port)
                if body is None:
                    self.send_error(404)
                return body
            if route.startswith(KEYED):
                sent = self.headers.get("Authorization", "")
                if key is None or not hmac.compare_digest(sent.encode(), f"Bearer {key}".encode()):
                    self.send_response(401)
                    self.send_header("WWW-Authenticate", 'Bearer realm="fixture"')
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return None
                route = "/" + route[len(KEYED):]
            district = re.fullmatch(r"/district-v1/(west|east|points|lines)\.parquet", route)
            if district:
                data = json.loads((PACK.parent / "overture-district.json").read_text())
                return base64.b64decode(data["parts"][district.group(1)], validate=True)
            overture = OVERTURE.fullmatch(route)
            if overture:
                route = "/vector/overture/" + overture.group(1)
            path = (PACK / route.lstrip("/")).resolve()
            if PACK not in path.parents or not path.is_file():
                self.send_error(404)
                return None
            return path.read_bytes()

        def headers_for(self, body: bytes, status: int, start: int, end: int):
            etag = '"' + hashlib.sha256(body).hexdigest()[:16] + '"'
            if_match = self.headers.get("If-Match")
            if if_match and if_match != etag:
                self.send_error(412)
                return False
            self.send_response(status)
            mime = "application/vnd.apache.parquet" if self.path.endswith(".parquet") else "application/geo+json"
            if self.path == WORLD_COVER:
                mime = "image/tiff"
            elif self.archive:
                mime = "application/zip"
            if swiss and self.path.split("?", 1)[0] in swiss:
                mime = "image/tiff" if self.path.endswith(".tif") else "application/json"
            self.send_header("Content-Type", mime)
            self.send_header("ETag", etag)
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(end - start))
            if status == 206:
                self.send_header("Content-Range", f"bytes {start}-{end - 1}/{len(body)}")
            self.end_headers()
            return True

        def span(self, body: bytes):
            match = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
            if not match:
                return 200, 0, len(body)
            start = int(match.group(1))
            end = int(match.group(2)) + 1 if match.group(2) else len(body)
            return 206, start, min(end, len(body))

        def do_HEAD(self):
            body = self.resolve()
            if body is not None:
                self.headers_for(body, 200, 0, len(body))

        def do_GET(self):
            body = self.resolve()
            if body is None:
                return
            status, start, end = self.span(body)
            if not self.headers_for(body, status, start, end):
                return
            # Throttle the transfer Stop fixture independently of the larger replays.
            replay = self.water or self.archive or self.survey or self.path.startswith("/district-v1/")
            step = 262144 if replay else max(1, rate // 10)
            try:
                for offset in range(start, end, step):
                    self.wfile.write(body[offset:min(offset + step, end)])
                    self.wfile.flush()
                    time.sleep(0.1)
            except (BrokenPipeError, ConnectionResetError):
                pass  # the job was cancelled

    return Handler


class LoopbackServer(http.server.ThreadingHTTPServer):
    def server_bind(self):
        # HTTPServer.server_bind calls socket.getfqdn() before publishing
        # the port. Offline QA does not need or want a reverse DNS lookup.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--port-file", type=Path, help="write the assigned loopback port to a new file")
    parser.add_argument("--rate", type=int, default=100, help="bytes per second")
    parser.add_argument("--require-key", metavar="TOKEN",
                        help="serve /keyed/ only with Authorization: Bearer TOKEN")
    parser.add_argument("--water", action="store_true", help="serve exact synthetic USGS and USFWS page requests")
    parser.add_argument("--gbopen", action="store_true", help="serve one synthetic USA ADM1 GeoJSON")
    parser.add_argument("--refresh", action="store_true", help="also serve the pinned Places revision for refresh review")
    parser.add_argument("--swiss", action="store_true", help="serve the two synthetic Matterhorn windows")
    parser.add_argument("--census", action="store_true", help="also serve the pinned 2024 and 2025 county ZIPs")
    args = parser.parse_args()
    water = {}
    if args.water:
        data = json.loads((PACK.parent / "water" / "pages.json").read_text(encoding="utf-8"))
        water = {url: json.dumps(page).encode() for url, page in data.items()}
    census = None
    if args.census:
        print("fixture-start: verify census", file=sys.stderr, flush=True)
        census = {}
        for route, (size, sha) in CENSUS_ROUTES.items():
            path = PACK.parent / "downloads" / "census" / route[1:]
            if path.is_symlink() or not path.is_file() or path.stat().st_size != size:
                parser.error("run testdata/fetch.sh --census to verify the ZIPs")
            census[route] = path.read_bytes()
            if hashlib.sha256(census[route]).hexdigest() != sha:
                parser.error("unexpected Census ZIP contents")
    print("fixture-start: bind loopback", file=sys.stderr, flush=True)
    server = LoopbackServer(
        ("127.0.0.1", args.port),
        handler(args.rate, args.require_key, census=census, water=water, refresh=args.refresh, gbopen=args.gbopen,
                swiss=swiss_fixture() if args.swiss else None))
    if args.port_file:
        print("fixture-start: publish port", file=sys.stderr, flush=True)
        with args.port_file.open("x", encoding="ascii") as out:
            print(server.server_port, file=out)
    keyed = "; /keyed/ needs the key" if args.require_key else "; /keyed/ refused (no --require-key)"
    print(f"serving {PACK} at {args.rate} B/s{keyed}", file=sys.stderr)
    print(f"http://127.0.0.1:{server.server_port}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
