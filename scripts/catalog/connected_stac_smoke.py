"""Serve the connected s2-fixture on IPv4 loopback until the app closes its map."""
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import re
import socketserver
import sys

FIXTURES = Path(__file__).resolve().parents[2] / "testdata/catalog-fixtures/stac"
COLLECTION = "/stac/api/collections/s2-fixture"
SEARCH = "/stac/api/search?collections=s2-fixture&bbox=10,50,10.1,50.08&limit=100"


def resources(port):
    # The same synthetic service as carto-session/src/stac_tests.rs. Only the
    # selected scene is downloadable. No URL can choose a file on disk.
    base = f"http://127.0.0.1:{port}".encode()

    def document(name):
        return (FIXTURES / name).read_bytes().replace(b"{{base}}", base)

    first = document("api/search-page-1.json")
    data = {
        "/stac/api": document("api/landing.json"),
        "/stac/api/conformance": document("api/conformance.json"),
        COLLECTION: document("api/collection-s2.json"),
        COLLECTION + "/items?limit=1": first,
        SEARCH: first,
        "/stac/api/search?page=2": document("api/search-page-2.json"),
        COLLECTION + "/items/s2-32632": document("items/s2-32632.json"),
    }
    for band in ("B04", "B03", "B02"):
        path = f"bands/s2-32632/{band}.tif"
        data["/stac/" + path] = (FIXTURES / path).read_bytes()
    return data


class Handler(BaseHTTPRequestHandler):
    timeout = 5

    def respond(self):
        data = self.server.resources.get(self.path)
        if data is None:
            self.send_error(404)
            return
        band = self.path.endswith(".tif")
        etag = '"' + sha256(data).hexdigest() + '"'
        if band and self.command == "GET":
            if self.headers.get("If-Match") != etag:
                self.send_error(412)
                return
            match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
            if not match or not 0 <= int(match[1]) <= int(match[2]) < len(data):
                self.send_error(416)
                return
            first, last = map(int, match.groups())
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {first}-{last}/{len(data)}")
            data = data[first:last + 1]
        else:
            self.send_response(200)
        self.send_header("Content-Type", "image/tiff" if band else "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("ETag", etag)
        if band:
            self.send_header("Accept-Ranges", "bytes")
        self.end_headers()
        if self.command == "GET":
            self.wfile.write(data)

    do_GET = do_HEAD = respond


class LoopbackServer(HTTPServer):
    def server_bind(self):
        # This test host only serves a numeric loopback address. Never wait
        # for reverse DNS before publishing it to the smoke harness.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


if __name__ == "__main__":
    root = Path(sys.argv[1])
    with LoopbackServer(("127.0.0.1", 0), Handler) as server:
        server.resources = resources(server.server_port)
        server.timeout = 0.25
        (root / "stac-port").write_text(str(server.server_port))
        while not (root / "stac-stop").exists():
            server.handle_request()
    # Reopen only after the listener has actually closed.
    (root / "stac-offline").touch()
