"""The native workflow reader consumes exactly the first stdout line."""
from contextlib import redirect_stderr, redirect_stdout
from io import BytesIO, StringIO
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch


class CatalogFixtureAddress(unittest.TestCase):
    def test_workflow_can_read_first_address_with_or_without_port_file(self):
        path = Path(__file__).resolve().parents[1] / "catalog-fixture-serve.py"
        main = runpy.run_path(str(path))["main"]
        with tempfile.TemporaryDirectory() as temp:
            for i, flags in enumerate((None, [], ["--water"])):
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
