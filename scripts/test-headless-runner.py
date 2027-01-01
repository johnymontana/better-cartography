#!/usr/bin/env python3
"""Actual #331 executable IPC regressions. Explicit mocks, never qualification.

Requires built --carto/--runner paths; missing prerequisites fail, never skip.
"""
import argparse
import json
import os
from pathlib import Path
import selectors
import signal
import subprocess
import tempfile
import time
import unittest


class Runner:
    def __init__(self, directory, configuration, fixture, *, wall_seconds=10):
        self.wall_seconds = wall_seconds
        self.output = directory / "out"
        self.output.mkdir(mode=0o700)
        config = directory / "configuration.json"
        config.write_text(json.dumps(configuration))
        config.chmod(0o600)
        self.errors = (directory / "stderr.log").open("wb")
        self.process = subprocess.Popen(
            [str(OPTIONS.runner), "--configuration", str(config)],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.errors,
            start_new_session=True,
        )
        self.buffer = b""
        self.messages = []
        self.selector = selectors.DefaultSelector()
        self.selector.register(self.process.stdout, selectors.EVENT_READ)
        self.started = time.monotonic()
        self.send({"protocol": 1, "type": "start", "task_id": "executable-test",
                   "package": str(fixture), "out_dir": str(self.output),
                   "limits": {"wall_seconds": wall_seconds, "tool_calls": 4}})

    def send(self, message):
        self.process.stdin.write((json.dumps(message) + "\n").encode())
        self.process.stdin.flush()

    def wait(self, kind, *, timeout=None):
        deadline = time.monotonic() + (self.wall_seconds + 5 if timeout is None else timeout)
        while time.monotonic() < deadline:
            while b"\n" in self.buffer:
                line, self.buffer = self.buffer.split(b"\n", 1)
                message = json.loads(line)
                self.messages.append(message)
                if message["type"] == kind:
                    return message
            if not self.selector.select(max(0, deadline - time.monotonic())):
                break
            chunk = os.read(self.process.stdout.fileno(), 65536)
            if not chunk:
                elapsed = time.monotonic() - self.started
                raise AssertionError(f"runner closed output before {kind} after {elapsed:.1f}s "
                                     f"(wall budget {self.wall_seconds}s, exit {self.process.poll()})")
            self.buffer += chunk
            if len(self.buffer) > 1 << 20:
                raise AssertionError("runner exceeded IPC line limit")
        raise AssertionError(f"runner did not emit {kind}")

    def prompt(self, crs="EPSG:4326"):
        # The mock requests a direct edit. Without a target the first turn
        # offers the projection-selection playbook instead of a CRS change.
        self.send({"protocol": 1, "type": "turn", "index": 0,
                   "turn": {"turn": "prompt", "text": f"Reproject the document to {crs}."}})

    def close(self):
        try:
            if self.process.poll() is None:
                try:
                    os.killpg(self.process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                except PermissionError:
                    # macOS can deny a signal to an exiting process group.
                    if self.process.poll() is None:
                        self.process.kill()
            self.process.wait(timeout=5)
        finally:
            self.selector.close()
            self.process.stdin.close()
            self.process.stdout.close()
            self.errors.close()


def mock(crs="EPSG:4326", delay=0):
    steps = []
    if delay:
        steps.append({"delay_ms": delay})
    steps.append({"tool": "projection_crs_set", "arguments": {"crs": crs}})
    return {"schema_version": 1, "provider": "mock", "capability_scope": "full",
            "script": [steps, [{"text": "Continue from the verified edit."}]]}


def generation_started(events):
    # The CLI writes the JSON and its newline separately. Only a complete
    # event is a start signal. The final Done record also has a boolean
    # generation_started field, including when no generation took place.
    try:
        records = events.read_bytes().split(b"\n")[:-1]
    except FileNotFoundError:
        return False
    for record in records:
        message = json.loads(record)
        if message.get("type") == "event" and message.get("event") == "generation_started":
            return True
    return False


class EventLogTests(unittest.TestCase):
    def test_only_a_complete_generation_event_can_trigger_termination(self):
        with tempfile.TemporaryDirectory() as directory:
            events = Path(directory) / "events.jsonl"
            self.assertFalse(generation_started(events))
            for started in (False, True):
                events.write_text(json.dumps({"type": "done", "generation_started": started}) + "\n")
                self.assertFalse(generation_started(events))
            start = b'{"type":"ready"}\n{"type":"event","event":"generation_started"}'
            events.write_bytes(start)
            self.assertFalse(generation_started(events))
            events.write_bytes(start + b"\n")
            self.assertTrue(generation_started(events))


class ExecutableTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory(prefix="carto-331-")
        cls.directory = Path(cls.scratch.name).resolve()
        subprocess.run([str(OPTIONS.carto), "eval", "fixture", "empty", "--root",
                        str(OPTIONS.root), "--out", str(cls.directory / "fixtures")],
                       check=True, timeout=30, stdout=subprocess.DEVNULL)
        cls.fixture = cls.directory / "fixtures" / "empty.bcarto"

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def runner(self, configuration, *, wall_seconds=10):
        directory = Path(tempfile.mkdtemp(dir=self.directory))
        runner = Runner(directory, configuration, self.fixture, wall_seconds=wall_seconds)
        self.addCleanup(runner.close)
        return runner

    def test_stop_before_delayed_tool_preserves_actual_document(self):
        # Opening the package and building the full catalog can take over 10 s
        # alongside XCTest. Allow the same start budget as the two-process case.
        runner = self.runner(mock(delay=5000), wall_seconds=30)
        runner.wait("ready")
        runner.prompt()
        while runner.wait("event")["event"] != "generation_started":
            pass
        runner.send({"protocol": 1, "type": "stop"})
        # Keep the original 10 s + 5 s IPC deadline after Stop.
        done = runner.wait("done", timeout=15)
        self.assertEqual(runner.process.wait(timeout=5), 0)
        self.assertEqual(done["outcome"], "refused")
        self.assertEqual(done["saved_revision"], 0)
        self.assertFalse(done["has_in_flight_effect"] or done["unknown_effect"])
        self.assertEqual(done["verified_tool_records"], 0)
        project = json.loads((runner.output / "final.bcarto/project.json").read_text())
        self.assertEqual(project["crs"], {"kind":"epsg","code":3857})

    def test_malformed_ipc_never_publishes_a_success_package(self):
        runner = self.runner(mock())
        runner.wait("ready")
        runner.process.stdin.write(b"not-json\n")
        runner.process.stdin.flush()
        self.assertNotEqual(runner.process.wait(timeout=5), 0)
        self.assertFalse((runner.output / "final.bcarto").exists())

    def test_eof_requires_explicit_finish(self):
        runner = self.runner(mock())
        runner.wait("ready")
        runner.process.stdin.close()
        self.assertNotEqual(runner.process.wait(timeout=5), 0)
        self.assertFalse((runner.output / "final.bcarto").exists())

    def test_two_actual_processes_keep_their_document_jobs_separate(self):
        def isolated(crs):
            # The wall clock starts before opening the package. Both processes
            # run concurrently with XCTest. Match HeadlessRuntimeTests, including
            # the explicit finish nudge after the single verified CRS change.
            configuration = mock(crs)
            configuration["script"].append([{"tool": "finish", "arguments": {
                "outcome": "done", "summary": f"Reprojected the document to {crs}."}}])
            return self.runner(configuration, wall_seconds=30)

        jobs = [(isolated(crs), crs) for crs in ("EPSG:4326", "EPSG:8857")]
        for runner, crs in jobs:
            runner.wait("ready")
            runner.prompt(crs)
        for runner, _ in jobs:
            runner.wait("turn_ready")
            runner.send({"protocol": 1, "type": "finish"})
        for runner, crs in jobs:
            done = runner.wait("done")
            self.assertEqual(runner.process.wait(timeout=5), 0)
            self.assertEqual(done["outcome"], "completed")
            self.assertEqual(done["provider_kind"], "mock")
            self.assertEqual(done["verified_tool_records"], 1)
            project = json.loads((runner.output / "final.bcarto/project.json").read_text())
            self.assertEqual(project["crs"], {"kind":"epsg","code":int(crs.split(":")[1])})

    def test_missing_verified_models_never_claim_actual_inference(self):
        absent = Path(tempfile.mkdtemp(dir=self.directory))
        runner = self.runner({"schema_version": 1, "provider": "local",
            "profile_id": "qwen3-4b-pair", "models_directory": str(absent)})
        self.assertTrue(runner.wait("ready")["prerequisite_unavailable"])
        runner.prompt()
        runner.wait("turn_ready")
        runner.send({"protocol": 1, "type": "finish"})
        done = runner.wait("done")
        self.assertEqual(runner.process.wait(timeout=5), 0)
        self.assertEqual(done["outcome"], "unavailable")
        self.assertFalse(done["generation_started"])
        self.assertEqual(done["metadata"]["actual_models"], [])
        self.assertFalse(done["metadata"]["sixteen_gb_reference_qualified"])
        self.assertEqual(list(absent.iterdir()), [])

    def test_cli_termination_stops_the_child_and_retains_unqualified_partial_evidence(self):
        directory = Path(tempfile.mkdtemp(dir=self.directory))
        config = directory / "configuration.json"
        config.write_text(json.dumps(mock(delay=5000)))
        output = directory / "out"
        with (directory / "cli-stderr.log").open("wb") as errors:
            process = subprocess.Popen([str(OPTIONS.carto), "eval", "run", "--root", str(OPTIONS.root),
                "--task", str(OPTIONS.root / "evals/smoke/headless-reproject.yaml"),
                "--runner", str(OPTIONS.runner), "--runner-arg=--configuration",
                f"--runner-arg={config}", "--out", str(output)],
                stdout=subprocess.DEVNULL,stderr=errors)
            try:
                # Like Runner.wait, allow the task's 30 s plus 5 s for IPC.
                # The CLI also prepares the fixture before its task clock
                # starts. The exit deadline after SIGTERM stays at 5 s.
                deadline = time.monotonic() + 35
                events = output / "events.jsonl"
                while time.monotonic() < deadline:
                    if generation_started(events):
                        break
                    self.assertIsNone(process.poll(), "CLI exited before the actual generation started")
                    time.sleep(0.01)
                else:
                    self.fail("CLI never recorded actual generation start")
                process.send_signal(signal.SIGTERM)
                self.assertEqual(process.wait(timeout=5), 1)
                result = json.loads((output / "result.json").read_text())
                self.assertFalse(result["passed"])
                self.assertEqual(result["qualification"], "unqualified")
                partial = json.loads((output / "partial.json").read_text())
                self.assertEqual(partial["outcome"], "refused")
                self.assertEqual(partial["saved_revision"], 0)
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runner", required=True, type=Path)
    parser.add_argument("--carto", required=True, type=Path)
    parser.add_argument("--root", required=True, type=Path)
    OPTIONS, unittest_arguments = parser.parse_known_args()
    for field in ("runner", "carto", "root"):
        setattr(OPTIONS, field, getattr(OPTIONS, field).resolve(strict=True))
    unittest.main(argv=[__file__, *unittest_arguments])
