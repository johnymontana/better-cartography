"""Exercise the actual startup failure path without Xcode or a network."""

import runpy
import socket
import socketserver
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


class CatalogSmokeStartup(unittest.TestCase):
    def test_failed_census_fetch_never_starts_listeners(self):
        script = (Path(__file__).resolve().parents[1] / "mac-ui-smoke.sh").read_text()
        start = script.index("xcodegen generate --spec project-smoke.yml")
        setup = script[start:script.index("fixture_pid=$!", start)]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "app").mkdir()
            (root / "testdata").mkdir()
            fetch = root / "testdata/fetch.sh"
            fetch.write_text("#!/bin/sh\nexit 23\n")
            fetch.chmod(0o700)
            command = """set -euo pipefail
root=$1
xcodegen() { :; }
python3() { touch "$root/started"; }
""" + setup
            result = subprocess.run(["bash", "-c", command, "smoke", directory],
                                    cwd=root / "app", capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 23)
            self.assertFalse((root / "started").exists())
            self.assertFalse(any(root.glob("*.log")))

    def test_reports_exit_and_known_failure_but_never_raw_log(self):
        script = (Path(__file__).resolve().parents[1] / "mac-ui-smoke.sh").read_text()
        wait = script[script.index("fixture_pid=$!"):script.index('result="$root/Smoke.xcresult"')]
        with tempfile.TemporaryDirectory() as directory:
            command = '''set -euo pipefail
root=$1
evidence=$1
(
  echo "fixture-start: publish port"
  echo "PermissionError: private-path-and-secret"
  exit 17
) >"$root/fixture.log" 2>&1 &
''' + wait
            result = subprocess.run(["bash", "-c", command, "smoke", directory],
                                    capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertIn("exit 17, phase: publish port, error: PermissionError", result.stderr)
            self.assertNotIn("private-path-and-secret", result.stderr + result.stdout)
            self.assertEqual((Path(directory) / "smoke.log").read_text(), result.stderr)

    def test_servers_publish_numeric_addresses_without_dns(self):
        scripts = Path(__file__).resolve().parents[1]
        for name in ("catalog-fixture-serve.py", "catalog/add_source_fixture.py", "catalog/connected_stac_smoke.py"):
            server = runpy.run_path(str(scripts / name))["LoopbackServer"]
            with self.subTest(name=name), patch.object(socket, "getfqdn", side_effect=AssertionError), \
                    patch.object(socketserver.TCPServer, "server_bind"):
                fixture = object.__new__(server)
                fixture.server_address = ("127.0.0.1", 43210)
                fixture.server_bind()
                self.assertEqual((fixture.server_name, fixture.server_port), fixture.server_address)

    def test_connected_imagery_failure_stops_and_reaps_the_pack_server(self):
        script = (Path(__file__).resolve().parents[1] / "mac-ui-smoke.sh").read_text()
        wait = script[script.index("fixture_pid=$!"):script.index('result="$root/Smoke.xcresult"')]
        with tempfile.TemporaryDirectory() as directory:
            command = """set -euo pipefail
root=$1
evidence=$1
(exit 21) &
stac_pid=$!
sleep 20 &
""" + wait
            result = subprocess.run(["bash", "-c", command, "smoke", directory],
                                    capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertIn("Connected STAC fixture exited before launch (status 21)", result.stderr)

    def test_add_source_failure_stops_and_reaps_the_pack_server(self):
        script = (Path(__file__).resolve().parents[1] / "mac-ui-smoke.sh").read_text()
        wait = script[script.index("fixture_pid=$!"):script.index('result="$root/Smoke.xcresult"')]
        with tempfile.TemporaryDirectory() as directory:
            command = """set -euo pipefail
root=$1
evidence=$1
(exit 21) &
source_server_pid=$!
sleep 20 &
""" + wait
            result = subprocess.run(["bash", "-c", command, "smoke", directory],
                                    capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertIn("Add Source fixture exited before launch (status 21)", result.stderr)
