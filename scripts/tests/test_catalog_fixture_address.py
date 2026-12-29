"""The native workflow reader consumes exactly the first stdout line."""
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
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
            port = Path(temp) / "fixture-port"
            for args in ([], ["--port-file", str(port)]):
                stdout, stderr = StringIO(), StringIO()
                server = Mock(server_port=45678)
                with (self.subTest(args=args),
                      patch.dict(main.__globals__, {"LoopbackServer": Mock(return_value=server)}),
                      patch.object(sys, "argv", [str(path), "--port", "0", *args]),
                      redirect_stdout(stdout), redirect_stderr(stderr)):
                    main()
                    first = stdout.getvalue().splitlines()[0]
                    self.assertIn("http://127.0.0.1:45678", first.split())
                    self.assertNotIn("fixture-start:", stdout.getvalue())
                    self.assertIn("fixture-start: bind loopback", stderr.getvalue())
                    if args:
                        self.assertEqual(port.read_text().strip(), "45678")
                    server.serve_forever.assert_called_once_with()
