"""Check both branches of CI's App step with small stand-ins for the prebuilt tools."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest


STUB = r'''#!/usr/bin/env python3
import json, os, pathlib, sys, time
root = pathlib.Path(os.environ["RUNNER_TEMP"])
name = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
lane = "swift" if name in ("xcodebuild", "make") else "eval"
with (root / (lane + ".log")).open("a") as f:
    print(json.dumps([name, args]), file=f)
print("\033[31m\r::error::fixture\n##[error]fixture")
if name == "make":
    assert args == ["-C", str(root.resolve()), "resource-test"]
elif name == "xcodebuild":
    assert args[-1] == "test-without-building"
    pathlib.Path(args[args.index("-resultBundlePath")+1]).mkdir()
else:
    for i, arg in enumerate(args):
        if arg in ("--out", "--artifacts-dir"):
            pathlib.Path(args[i+1]).mkdir()
        if arg in ("--runner", "--carto", "--binary"):
            assert pathlib.Path(args[i+1]).is_file()
# Give the two lanes different shutdown times. The runner must wait for
# the slower one even after the faster process has already exited.
if os.environ.get("BLOCK") and lane == "eval":
    import signal
    def finish(_sig, _frame):
        time.sleep(.6)
        sys.exit(0)
    signal.signal(signal.SIGTERM, finish)
(root / lane).write_text(str(os.getpid()))
if os.environ.get("BLOCK"):
    time.sleep(60)
if os.environ.get("SERIAL"):
    assert lane == "swift" or (root / "swift-done").exists()
else:
    peer = root / ("eval" if lane == "swift" else "swift")
    until = time.monotonic() + 5
    while not peer.exists():
        assert time.monotonic() < until
        time.sleep(.01)
(root / (lane + "-done")).touch()
if name in os.environ.get("FAIL", "").split(","):
    sys.exit(17)
'''


class AppChecks(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="app checks ")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.env = {**os.environ, "RUNNER_TEMP": directory.name, "PATH": directory.name + ":" + os.environ["PATH"],
                    "CARTO_LOCAL_CI_SERIAL": "", "CARTO_APP_CHECKS_SERIAL": "", "CARTO_LOCAL_CI_BASE_SHA": ""}
        for path in ["xcodebuild", "make", "engine/target/debug/carto", "engine/target/release/carto",
                     "app/build/Build/Products/Debug/carto-agent-runner", "scripts/test-headless-runner.py",
                     "scripts/test-headless-assertions.py", "scripts/test-fast-feedback.py",
                     "scripts/test-m5-evals.py", "scripts/skill_catalog.py", "scripts/test-skill-evals.py",
                     "scripts/test-integrity.py", "scripts/agent-offline/launch.py"]:
            target = self.root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(STUB)
            target.chmod(0o755)
        self.script = shutil.copy2(Path(__file__).parents[1] / "ci-app-checks.py", self.root / "scripts")

    def run_checks(self, profile="debug", **env):
        return subprocess.run([sys.executable, self.script, profile], env={**self.env, **env},
                              cwd=self.root, capture_output=True, text=True, timeout=20)

    def test_both_lanes_overlap_with_all_controls_and_fresh_results(self):
        stale = self.root / "app-tests.xcresult/Data"
        stale.mkdir(parents=True)
        result = self.run_checks()
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertFalse(stale.exists())
        self.assertNotIn("\x1b", result.stdout)
        self.assertNotIn("##[", result.stdout)
        self.assertFalse(any(line.startswith("::") for line in result.stdout.splitlines()))
        swift = [json.loads(line) for line in (self.root / "swift.log").read_text().splitlines()]
        self.assertEqual([name for name, _ in swift], ["xcodebuild", "make"])
        commands = [json.loads(line) for line in (self.root / "eval.log").read_text().splitlines()]
        self.assertEqual([name for name, _ in commands], [
            "skill_catalog.py", "carto", "test-headless-runner.py", "test-headless-assertions.py", "carto", "carto",
            "test-fast-feedback.py", "test-m5-evals.py", "test-skill-evals.py", "carto", "test-integrity.py", "launch.py"])
        # The driver resolves its own directory. macOS aliases /var to /private/var.
        self.assertEqual(commands[0][1], ["--products", str(self.root.resolve() / "app/build/Build/Products/Debug")])
        self.assertIn("--execute", commands[-1][1])
        self.assertIn("--mock-config-dir", commands[-1][1])
        (self.root / "swift-done").unlink()
        result = self.run_checks("release", CARTO_LOCAL_CI_SERIAL="1", CARTO_LOCAL_CI_BASE_SHA="base", SERIAL="1")
        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
        self.assertEqual(len(list(self.root.glob("app-evals-*"))), 2)

    def test_either_lane_or_both_can_fail(self):
        for failed in ("xcodebuild", "make", "skill_catalog.py", "test-headless-runner.py", "test-m5-evals.py", "test-skill-evals.py", "xcodebuild,launch.py"):
            with self.subTest(failed=failed):
                result = self.run_checks(FAIL=failed)
                self.assertEqual(result.returncode, 1, result.stderr + result.stdout)
                self.assertIn("Swift tests passed=" + str("xcodebuild" not in failed and failed != "make"), result.stdout)
                self.assertIn("evals passed=" + str(failed in ("xcodebuild", "make")), result.stdout)

    def test_cancellation_stops_both_lanes(self):
        with subprocess.Popen([sys.executable, self.script, "debug"], cwd=self.root,
                              env={**self.env, "BLOCK": "1"}, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                paths = [self.root / name for name in ("swift", "eval")]
                until = time.monotonic() + 5
                while not all(p.exists() and p.read_text() for p in paths):
                    self.assertLess(time.monotonic(), until)
                    time.sleep(.02)
            finally:
                process.terminate()
                process.communicate(timeout=10)
            self.assertNotEqual(process.returncode, 0)
            for path in paths:
                with self.assertRaises(ProcessLookupError):
                    os.kill(int(path.read_text()), 0)


if __name__ == "__main__":
    unittest.main()
