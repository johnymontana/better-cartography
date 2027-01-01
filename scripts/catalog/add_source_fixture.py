"""Serve the committed OGC fixtures on a random loopback port for Mac smoke."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import re
import socketserver
import sys
from urllib.parse import parse_qs, urlsplit

FIXTURES = Path(__file__).resolve().parents[2] / "testdata/catalog-fixtures/ogc"
CKAN = "/data/api/3/action/package_search"
PLACES = CKAN + "?q=Tetons+places&rows=12&start=0"


def places(request, log, headers):
    # Only record the exact synthetic query and optional whole-degree bounds.
    # Never retain arbitrary query parameters, headers or precise locations.
    area = re.fullmatch(re.escape(PLACES) + r"&ext_bbox=(?:-?[0-9]{1,3}%2C){3}-?[0-9]{1,3}", request)
    valid = (request == PLACES or area is not None) and not any(
        name in headers for name in ("Authorization", "Proxy-Authorization", "Cookie")
    )
    with log.open("a", encoding="utf-8") as stream:
        stream.write((request if valid else "rejected") + "\n")
    if not valid:
        return None
    record = {
        "id": "tetons-places-area" if area else "tetons-places-all",
        "title": "Tetons places in view" if area else "Tetons places",
        "organization": {"title": "Loopback fixture"},
        "metadata_modified": "2026-12-28",
        "license_title": "Synthetic CC0",
        "resources": [{"id": "places", "format": "GeoJSON",
                       "url": "https://files.example.invalid/places.geojson"}],
    }
    return {"success": True, "result": {"count": 1, "results": [record]}}


def documents(base):
    def fixture(name):
        return json.loads((FIXTURES / name).read_text().replace("{{base}}", base))

    result = {
        "/ogc": fixture("landing.json"),
        "/ogc/conformance": fixture("conformance.json"),
        "/ogc/collections/stations-31/queryables": fixture("queryables.json"),
        "/ogc/collections/stations-31/items?limit=1": {
            "type": "FeatureCollection",
            "numberMatched": 1,
            "features": [
                {"id": 31, "type": "Feature", "properties": {"name": "Station 31"},
                 "geometry": {"type": "Point", "coordinates": [10.01, 50.02]}}
            ],
        },
    }
    for start in [0, 20]:
        path = "/ogc/collections" + ("?offset=20" if start else "")
        result[path] = {
            "collections": [
                {"id": f"stations-{i}", "title": f"River stations · District {i}"}
                for i in range(start + 1, start + 21)
            ],
            "links": [] if start else [{"rel": "next", "href": "?offset=20"}],
        }
    arcgis = FIXTURES.parents[1] / "catalog-arcgis/replay.json"
    for path, response in json.loads(arcgis.read_text()).items():
        result["/trails/MapServer/0" + path] = response
    # The exact dated trail fixture used by carto-session's outdoor tests.
    # Serve only its four inspection requests and the one approved envelope.
    trail = json.loads((FIXTURES.parents[1] / "catalog-outdoors/usfs.json").read_text())
    layer = "/outdoors/MapServer/0"
    fields = ",".join(field["name"] for field in trail["metadata"]["fields"])
    ids = [f["id"] for f in trail["page"]["features"]]
    area = "&geometry=10,50,10.1,50.08&geometryType=esriGeometryEnvelope&inSR=4326&spatialRel=esriSpatialRelIntersects"
    count = layer + "/query?f=json&where=1%3D1&returnCountOnly=true"
    output = f"&outFields={fields}&returnGeometry=true&outSR=4326&returnZ=false&returnM=false"
    result[layer + "?f=json"] = trail["metadata"]
    result[count] = result[count + area] = {"count": len(ids)}
    result[layer + "/query?f=json&where=1%3D0&returnIdsOnly=true"] = {"objectIdFieldName": "objectid", "objectIds": []}
    result[layer + "/query?f=geojson&where=1%3D0" + output] = {"type": "FeatureCollection", "features": []}
    result[layer + "/query?f=json&where=1%3D1&returnIdsOnly=true" + area] = {"objectIdFieldName": "objectid", "objectIds": ids}
    result[layer + "/query?f=geojson&objectIds=" + ",".join(map(str, ids)) + output] = trail["page"]
    return result


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        parsed = urlsplit(self.path)
        query = parse_qs(parsed.query)
        if parsed.path == CKAN:
            record = places(self.path, self.server.directory_log, self.headers)
            if record is None:
                self.send_error(400)
                return
            data = json.dumps(record).encode()
            content_type = "application/json"
        elif self.path in self.server.documents:
            data = json.dumps(self.server.documents[self.path]).encode()
            content_type = "application/json"
        elif parsed.path == "/routes" and query == {
            "SERVICE": ["WMS"], "REQUEST": ["GetCapabilities"], "VERSION": ["1.3.0"]
        }:
            data = (FIXTURES.parents[1] / "map-service-layers.xml").read_bytes()
            content_type = "application/xml"
        elif parsed.path == "/routes" and query == {
            "SERVICE": ["WMS"], "REQUEST": ["GetMap"], "VERSION": ["1.3.0"],
            "LAYERS": ["route-200"], "STYLES": ["grey"], "CRS": ["EPSG:4326"],
            "BBOX": ["50,10,50.25,10.25"], "WIDTH": ["256"], "HEIGHT": ["256"],
            "FORMAT": ["image/png"], "TRANSPARENT": ["TRUE"], "EXCEPTIONS": ["XML"],
            "TIME": ["2025-01-01"],
        }:
            data = (FIXTURES.parent / "ogc-imagery/tile-256.png").read_bytes()
            content_type = "image/png"
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class LoopbackServer(HTTPServer):
    def server_bind(self):
        # This test host only serves a numeric loopback address. Never wait
        # for reverse DNS before publishing it to the smoke harness.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


if __name__ == "__main__":
    with LoopbackServer(("127.0.0.1", 0), Handler) as server:
        address = f"http://127.0.0.1:{server.server_port}/ogc"
        server.documents = documents(address)
        server.directory_log = Path(sys.argv[1]).with_name("directory-requests")
        server.directory_log.write_text("", encoding="utf-8")
        Path(sys.argv[1]).write_text(address)
        server.serve_forever()
