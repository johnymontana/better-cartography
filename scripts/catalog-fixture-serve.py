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
import hashlib
import hmac
import http.server
import re
import socketserver
import sys
import time
from pathlib import Path

PACK = Path(__file__).resolve().parent.parent / "testdata" / "catalog-fixtures"


KEYED = "/keyed/"
OVERTURE = re.compile(r"/release/[0-9.-]+/theme=places/type=place/(part-\d+\.parquet)")


CENSUS_ROUTES = {
    "/cb_2025_us_county_20m.zip": (907162, "745a193ddcb63337befa83a55c031c0fdd0c16a66fd12b56e2f274829624bb65"),
    "/cb_2024_us_county_20m.zip": (900230, "c9a54fd95422436b8822e0b070a45a9bc3de08eb13f943cdba66e7a9c2a135ff"),
}


def handler(rate: int, key, census=None):
    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def resolve(self):
            route = self.path.split("?", 1)[0]
            self.census = census is not None and route in census
            if self.census:
                return census[route]
            if route.startswith(KEYED):
                sent = self.headers.get("Authorization", "")
                if key is None or not hmac.compare_digest(sent.encode(), f"Bearer {key}".encode()):
                    self.send_response(401)
                    self.send_header("WWW-Authenticate", 'Bearer realm="fixture"')
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return None
                route = "/" + route[len(KEYED):]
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
            self.send_header("Content-Type", "application/zip" if self.census else "application/geo+json")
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
            # The Stop/Resume smoke needs a slow fixture. The 907 KB
            # Census ZIP can be returned at normal loopback speed.
            step = len(body) if self.census else max(1, rate // 10)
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
    parser.add_argument("--census", action="store_true", help="also serve the pinned 2024 and 2025 county ZIPs")
    args = parser.parse_args()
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
        ("127.0.0.1", args.port), handler(args.rate, args.require_key, census))
    if args.port_file:
        print("fixture-start: publish port", file=sys.stderr, flush=True)
        with args.port_file.open("x", encoding="ascii") as out:
            print(server.server_port, file=out)
    keyed = "; /keyed/ needs the key" if args.require_key else "; /keyed/ refused (no --require-key)"
    print(f"serving {PACK} on http://127.0.0.1:{server.server_port} at {args.rate} B/s{keyed}")
    server.serve_forever()


if __name__ == "__main__":
    main()
