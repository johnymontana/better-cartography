"""Exercise the actual startup failure path without Xcode or a network."""

import json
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

    def run_transfer(self, fault="", stop=None, full=None):
        script = (Path(__file__).resolve().parents[1] / "mac-ui-smoke.sh").read_text()
        # Run both real result gates. Omit unrelated SVG and PNG checks.
        launch = (script[script.index('result="$root/Smoke.xcresult"'):script.index("# Terrain tiles")]
                  + script[script.index("summary = json.loads("):script.index("def require_capture")]
                  + script[script.rindex("\nPY\n"):])
        command = r'''set -euo pipefail
root=$1
evidence=$root/evidence
fault=$2
status=0
uuidgen() { echo "smoke-id"; }
xcodebuild() {
  local phase
  phase=$(cat "$root/transfer-phase")
  [[ ! -e "$root/$phase.args" ]] || return 20
  printf '%s\n' "$@" > "$root/$phase.args"
  if [[ $phase == stop ]]; then
    [[ $fault != stop-build ]] || return 21
    mkdir "$root/Stop.xcresult"
    [[ $fault != missing ]] || return 0
    printf '{}' > "$root/transfer-paused.json"
    if [[ $fault == empty ]]; then : > "$root/transfer-paused.json"; fi
    if [[ $fault == early ]]; then printf ok > "$root/transfer-resumed"; fi
  else
    [[ $fault != no-bundle ]] || return 0
    mkdir "$root/Smoke.xcresult"
    [[ $fault != resume-build ]] || return 22
    [[ $fault != absent ]] || return 0
    if [[ $fault == wrong ]]; then printf no; else printf ok; fi > "$root/transfer-resumed"
  fi
}
xcrun() {
  [[ "$1 $2 $3 $4 $5" == "xcresulttool get test-results summary --path" ]] || return 23
  [[ $fault != stop-tool && ! ($fault == resume-tool && $6 == */Smoke.xcresult) ]] || return 24
  cat "${6%.xcresult}.json"
}
python3() {
  if [[ $1 == ../scripts/catalog/replay.py ]]; then
    [[ $fault != report ]] || return 25
  else
    command python3 "$@"
  fi
}
''' + launch
        with tempfile.TemporaryDirectory(prefix="smoke launch ") as directory:
            root = Path(directory)
            (root / "evidence").mkdir()
            for name, count, overrides in [("Stop", 1, stop), ("Smoke", 49, full)]:
                data = dict(result="Passed", totalTestCount=count, expectedFailures=0,
                            passedTests=count, failedTests=0, skippedTests=0)
                data.update(overrides or {})
                (root / f"{name}.json").write_text(json.dumps(data))
            run = subprocess.run(["bash", "-c", command, "smoke", directory, fault],
                                 capture_output=True, text=True, timeout=5)
            calls = {p.stem: p.read_text().splitlines() for p in root.glob("*.args")}
            log = root / "evidence/smoke.log"
            return run, calls, log.read_text() if log.exists() else "", directory

    def test_transfer_relaunches_same_build_and_runs_unfiltered_suite(self):
        run, calls, log, root = self.run_transfer()
        self.assertEqual(run.returncode, 0, run.stderr)
        settings = calls["stop"][4:]
        self.assertIn(f"CARTO_SMOKE_ROOT={root}", settings)
        self.assertIn("CARTO_SMOKE_ID=smoke-id", settings)
        self.assertFalse(any("only-testing" in arg or "skip-testing" in arg for arg in settings))
        self.assertEqual(calls["stop"][:4], [
            "test", "-only-testing:MacSmokeTests/CatalogTransferSmoke/testStopReopenResumeAndPrepareOffline",
            "-resultBundlePath", f"{root}/Stop.xcresult"])
        self.assertEqual(calls["resume"], ["test-without-building", "-resultBundlePath",
                                           f"{root}/Smoke.xcresult", *settings])
        self.assertIn("two app launches", log)

    def test_relaunch_requires_one_stop_and_a_fresh_handoff(self):
        for fault in ["stop-build", "stop-tool", "missing", "empty", "early",
                      {"passedTests": 0}, {"passedTests": 2}, {"failedTests": 1},
                      {"expectedFailures": 1}, {"totalTestCount": 2},
                      {"skippedTests": 1}, {"result": "Failed"}]:
            with self.subTest(fault=fault):
                args = {"stop": fault} if isinstance(fault, dict) else {"fault": fault}
                run, calls, log, _ = self.run_transfer(**args)
                self.assertNotEqual(run.returncode, 0)
                self.assertEqual(set(calls), {"stop"})
                self.assertNotIn("two app launches", log)

    def test_relaunch_requires_completed_resume_and_full_results(self):
        for fault in ["resume-build", "resume-tool", "no-bundle", "absent", "wrong", "report",
                      {"passedTests": 48}, {"skippedTests": 1}]:
            with self.subTest(fault=fault):
                args = {"full": fault} if isinstance(fault, dict) else {"fault": fault}
                run, calls, log, _ = self.run_transfer(**args)
                self.assertNotEqual(run.returncode, 0)
                self.assertEqual(set(calls), {"stop", "resume"})
                self.assertNotIn("two app launches", log)
