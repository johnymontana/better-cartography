"""The native workflow reader consumes exactly the first stdout line."""
from contextlib import redirect_stderr, redirect_stdout
import hashlib
from io import BytesIO, StringIO
import json
from pathlib import Path
import runpy
import struct
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch


class CatalogFixtureAddress(unittest.TestCase):
    def test_workflow_can_read_first_address_with_or_without_port_file(self):
        path = Path(__file__).resolve().parents[1] / "catalog-fixture-serve.py"
        main = runpy.run_path(str(path))["main"]
        with tempfile.TemporaryDirectory() as temp:
            for i, flags in enumerate((None, [], ["--water"], ["--gbopen"], ["--refresh"], ["--swiss"])):
                port = Path(temp) / f"fixture-port-{i}"
                args = [] if flags is None else [*flags, "--port-file", str(port)]
                stdout, stderr = StringIO(), StringIO()
                server = Mock(server_port=45678)
                with (self.subTest(args=args),
                      patch.dict(main.__globals__, {"LoopbackServer": Mock(return_value=server)}),
                      patch.object(sys, "argv", [str(path), "--port", "0", *args]),
                      redirect_stdout(stdout), redirect_stderr(stderr)):
                    main()
                    self.assertEqual(stdout.getvalue().splitlines(), ["http://127.0.0.1:45678"])
                    self.assertNotIn("fixture-start:", stdout.getvalue())
                    self.assertIn("fixture-start: bind loopback", stderr.getvalue())
                    if args:
                        self.assertEqual(port.read_text().strip(), "45678")
                    server.serve_forever.assert_called_once_with()

    def test_swiss_pages_pin_the_two_synthetic_seam_windows(self):
        path = Path(__file__).resolve().parents[1] / "catalog-fixture-serve.py"
        fixture = runpy.run_path(str(path))
        data = fixture["swiss_fixture"]()
        kind = fixture["handler"](180, None, swiss=data)
        request = kind.__new__(kind)
        request.send_error = Mock()
        search = "/api/stac/v1/search"
        request.path = search + "?collections=ch.swisstopo.swissalti3d&bbox=7.6579,45.9765,7.6581,45.9767&limit=100"
        first = json.loads(request.resolve())
        request.path = search + first["links"][0]["href"]
        second = json.loads(request.resolve())
        self.assertEqual(len(first["features"]) + len(second["features"]), first["numberMatched"])
        self.assertEqual(second["links"], [])
        for page, east, col, height in [(first, 2616, 499, 4470.1973), (second, 2617, 0, 4469.394)]:
            key = f"swissalti3d_2024_{east}-1091"
            row = next(i for i in page["features"] if i["id"] == key)
            for spacing in ("0.5", "2"):
                asset = row["assets"][f"{key}_{spacing}_2056_5728.tif"]
                request.path = asset["href"].removeprefix("https://data.geo.admin.ch")
                if spacing == "0.5":
                    self.assertIsNone(request.resolve())
                    request.send_error.assert_called_with(404)
                    continue
                tile = request.resolve()
                self.assertEqual(asset["file:checksum"], "1220" + hashlib.sha256(tile).hexdigest())
                offset = len(tile) - 500 * 500 * 4 + 4 * (152 * 500 + col)
                self.assertAlmostEqual(struct.unpack_from("<f", tile, offset)[0], height, delta=0.001)
        for query in ("", "?cursor=3", "?collections=other", "?bbox=-1,-1,1,1"):
            request.path = search + query
            request.send_error.reset_mock()
            self.assertIsNone(request.resolve())
            request.send_error.assert_called_once_with(404)

    def test_gbopen_only_serves_the_exact_anonymous_smoke_file(self):
        path = Path(__file__).resolve().parents[1] / "catalog-fixture-serve.py"
        handler = runpy.run_path(str(path))["handler"]
        route = "/gbopen/multipart.geojson"
        for enabled, suffix, headers in ((False, "", {}), (True, "?bbox=0", {}),
                                         (True, "", {"Authorization": "test"})):
            kind = handler(180, None, gbopen=enabled)
            request = kind.__new__(kind)
            request.path, request.headers = route + suffix, headers
            request.send_error = Mock()
            self.assertIsNone(request.resolve())
            request.send_error.assert_called_once_with(404)

        request.path, request.headers = route, {}
        request.send_response = Mock()
        request.send_header = Mock()
        request.end_headers = Mock()
        request.do_HEAD()
        request.send_header.assert_any_call("Content-Length", "418")
        digest = "432c4928717940d15d2e705ff1b1c9dbbeadbca3957f9eb6024443a064383715"
        etag = f'"{digest[:16]}"'
        request.send_header.assert_any_call("ETag", etag)
        request.wfile = BytesIO()
        request.headers = {"Range": "bytes=0-417", "If-Match": etag}
        with patch("time.sleep"):
            request.do_GET()
        request.send_response.assert_called_with(206)
        request.send_header.assert_any_call("Content-Range", "bytes 0-417/418")
        self.assertEqual(hashlib.sha256(request.wfile.getvalue()).hexdigest(), digest)

    def test_refresh_places_is_opt_in_and_keeps_the_original_pin(self):
        path = Path(__file__).resolve().parents[1] / "catalog-fixture-serve.py"
        handler = runpy.run_path(str(path))["handler"]
        original = "/vector/places-v1.geojson"
        revision = "/refresh" + original
        for enabled in (False, True):
            kind = handler(180, None, refresh=enabled)
            request = kind.__new__(kind)
            request.send_error = Mock()
            request.path = original
            first = request.resolve()
            self.assertEqual(len(first), 1230)
            self.assertEqual(hashlib.sha256(first).hexdigest(),
                             "7125621074155f409f89ee25497e119d31516300a8a7fefee0d1a37bb4c695d8")
            request.path = revision
            body = request.resolve()
            if not enabled:
                self.assertIsNone(body)
                request.send_error.assert_called_once_with(404)
                continue
            self.assertEqual(len(body), 1235)
            self.assertEqual(hashlib.sha256(body).hexdigest(),
                             "df654143314cacc3bb2bcc2e85d7cdc7e70fe9cc01bba42bbc866624e0f58588")
            expected = json.loads(first)
            place = next(f for f in expected["features"] if f.get("id") == "D")
            place["properties"].update(name="Dunmore Hill", population=92)
            self.assertEqual(json.loads(body), expected)
            request.path = original
            self.assertEqual(request.resolve(), first)

    def test_water_and_census_share_a_keepalive_connection(self):
        path = Path(__file__).resolve().parents[1] / "catalog-fixture-serve.py"
        handler = runpy.run_path(str(path))["handler"]
        water = {"/observations?station=1": b'{"features":[]}'}
        census = {"/county.zip": b"PK-test"}
        kind = handler(180, None, census=census, water=water)
        request = kind.__new__(kind)
        request.headers = {}
        request.send_response = Mock()
        request.send_header = Mock()
        request.end_headers = Mock()
        for source, mime in ((water, "application/geo+json"), (census, "application/zip"),
                             (water, "application/geo+json")):
            request.path, expected = next(iter(source.items()))
            request.wfile = BytesIO()
            request.send_header.reset_mock()
            with patch("time.sleep"):
                request.do_GET()
            self.assertEqual(request.wfile.getvalue(), expected)
            request.send_header.assert_any_call("Content-Type", mime)

    def test_worldcover_ranges_are_pinned_to_one_anonymous_tile(self):
        server = runpy.run_path(str(Path(__file__).resolve().parents[1] / "catalog-fixture-serve.py"))
        path = server["WORLD_COVER"]
        kind = server["handler"](180, None)
        request = kind.__new__(kind)
        request.path = path
        request.wfile = BytesIO()
        request.headers = {}
        request.send_error = Mock()
        request.send_response = Mock()
        headers = {}
        request.send_header = headers.__setitem__
        request.end_headers = Mock()
        request.do_HEAD()
        request.send_response.assert_called_once_with(200)
        tile = server["worldcover_fixture"]()
        self.assertLess(len(tile), 50000)
        self.assertEqual(headers["Content-Type"], "image/tiff")
        self.assertEqual(headers["Content-Length"], str(len(tile)))
        self.assertEqual(request.wfile.getvalue(), b"")
        etag = headers["ETag"]
        request.headers = {"If-Match": etag, "Range": "bytes=8-408"}
        with patch("time.sleep"):
            request.do_GET()
        request.send_response.assert_called_with(206)
        self.assertEqual(headers["Content-Range"], f"bytes 8-408/{len(tile)}")
        self.assertEqual(request.wfile.getvalue(), tile[8:409])
        for suffix, sent, status in (("", {"If-Match": '"stale"'}, 412),
                                     ("", {"Authorization": "Bearer fake"}, 404), ("?q=1", {}, 404)):
            with self.subTest(status=status, suffix=suffix):
                request.path, request.headers = path + suffix, sent
                request.send_error.reset_mock()
                request.do_GET()
                request.send_error.assert_called_once_with(status)
                self.assertEqual(request.wfile.getvalue(), tile[8:409])
