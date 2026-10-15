#!/usr/bin/env python3
"""Actual #331 executable IPC regressions. Explicit mocks, never qualification.

Requires built --carto/--runner paths; missing prerequisites fail, never skip.
"""
import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import selectors
import signal
import sqlite3
import subprocess
import tempfile
import time
import unittest


class Runner:
    def __init__(self, directory, configuration, fixture):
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
        self.send({"protocol": 1, "type": "start", "task_id": "executable-test",
                   "package": str(fixture), "out_dir": str(self.output),
                   "limits": {"wall_seconds": 10, "tool_calls": 6}})

    def send(self, message):
        self.process.stdin.write((json.dumps(message) + "\n").encode())
        self.process.stdin.flush()

    def wait(self, kind, timeout=15):
        deadline = time.monotonic() + timeout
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
                raise AssertionError(f"runner exited before {kind}")
            self.buffer += chunk
            if len(self.buffer) > 1 << 20:
                raise AssertionError("runner exceeded IPC line limit")
        raise AssertionError(f"runner did not emit {kind}")

    def prompt(self):
        self.send({"protocol": 1, "type": "turn", "index": 0,
                   "turn": {"turn": "prompt", "text": "Reproject the document."}})

    def close(self):
        try:
            os.killpg(self.process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        self.process.wait(timeout=5)
        self.selector.close()
        self.process.stdin.close()
        self.process.stdout.close()
        self.errors.close()


def admitted_projection_plan(output, run_id, crs="EPSG:4326"):
    """Inspect only this owned process/run's durable admission, never model prose."""
    for database in (output / "Conversations").glob("*.sqlite"):
        try:
            with closing(sqlite3.connect(f"file:{database}?mode=ro", uri=True, timeout=0.1)) as connection:
                rows = connection.execute("SELECT payload_json FROM events WHERE run_id = ? AND kind = 'tool.result' AND payload_json IS NOT NULL", (run_id.lower(),)).fetchall()
                effects = connection.execute("SELECT COUNT(*) FROM effects WHERE run_id = ? AND capability_id = 'projection.crs.set'", (run_id.lower(),)).fetchone()[0]
            if effects != 0:
                return False
            for (raw,) in rows:
                bounded = json.loads(raw)
                if not isinstance(bounded, dict) or bounded.get("truncated"):
                    continue
                payload = json.loads(bounded["json"])
                if not isinstance(payload, dict) or payload.get("goal_epoch") != 0:
                    continue
                plan = payload.get("model_authored_goal_plan", {})
                if isinstance(plan, dict) and plan.get("version") == 1 and any(
                    step.get("kind") == "effect" and step.get("operation_id") == "projection.crs.set"
                    and step.get("arguments") == {"crs": crs} for step in plan.get("steps", [])
                ):
                    return True
        except (sqlite3.Error, KeyError, ValueError, TypeError):
            continue
    return False


def mock(crs="EPSG:4326", delay=0):
    configuration = json.loads((OPTIONS.root / "evals/smoke/headless-reproject.mock.json").read_text())
    steps = configuration["script"][2][0]["arguments"]["goal_plan"]["steps"]
    steps[1]["arguments"]["crs"] = crs
    steps[2]["result_checks"][0]["equals"] = crs
    configuration["script"][3][0]["arguments"]["crs"] = crs
    configuration["script"][5][0]["arguments"]["summary"] = f"The verified CRS is {crs}."
    if delay:
        # The third actual outer generation follows plan admission and enters
        # this effect turn. SDK text can coalesce until after the delay, so the
        # tests select that exact generation plus fresh durable zero-effect facts.
        configuration["script"][3] = [{"delay_ms": delay}] + configuration["script"][3]
    return configuration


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

    def runner(self, configuration):
        directory = Path(tempfile.mkdtemp(dir=self.directory))
        runner = Runner(directory, configuration, self.fixture)
        self.addCleanup(runner.close)
        return runner

    def test_stop_before_delayed_tool_preserves_actual_document(self):
        runner = self.runner(mock(delay=5000))
        runner.wait("ready")
        runner.prompt()
        starts_by_run = {}
        while True:
            entered = runner.wait("event")
            if entered["event"] == "generation_started":
                run_id = entered["run_id"]
                starts_by_run[run_id] = starts_by_run.get(run_id, 0) + 1
                if starts_by_run[run_id] == 3:
                    break
        self.assertTrue(admitted_projection_plan(runner.output, entered["run_id"]),
                        "Stop must select the third actual generation with an admitted plan and zero effects")
        self.assertEqual(entered["revision"], 0)
        runner.send({"protocol": 1, "type": "stop"})
        done = runner.wait("done")
        self.assertEqual(runner.process.wait(timeout=5), 0)
        self.assertEqual(done["outcome"], "refused")
        self.assertEqual(done["saved_revision"], 0)
        self.assertFalse(done["has_in_flight_effect"] or done["unknown_effect"])
        self.assertEqual(done["verified_tool_records"], 1)
        records = [json.loads(line) for line in (runner.output / "verified-tools.jsonl").read_text().splitlines()]
        self.assertEqual([record["operation_id"] for record in records], ["projection.crs.get"])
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
        first = self.runner(mock("EPSG:4326"))
        second = self.runner(mock("EPSG:8857"))
        for runner in (first, second):
            runner.wait("ready")
            runner.prompt()
        for runner in (first, second):
            runner.wait("turn_ready")
            runner.send({"protocol": 1, "type": "finish"})
        for runner, crs in ((first, "EPSG:4326"), (second, "EPSG:8857")):
            done = runner.wait("done")
            self.assertEqual(runner.process.wait(timeout=5), 0)
            self.assertEqual(done["outcome"], "completed")
            self.assertEqual(done["provider_kind"], "mock")
            self.assertEqual(done["verified_tool_records"], 3)
            records = [json.loads(line) for line in (runner.output / "verified-tools.jsonl").read_text().splitlines()]
            self.assertEqual([record["operation_id"] for record in records],
                             ["projection.crs.get", "projection.crs.set", "projection.crs.get"])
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
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline:
                    events = output / "events.jsonl"
                    entered = None
                    if events.exists():
                        starts_by_run = {}
                        for line in events.read_text().splitlines():
                            try:
                                event = json.loads(line)
                            except ValueError:
                                continue
                            if event.get("type") == "event" and event.get("event") == "generation_started":
                                run_id = event["run_id"]
                                starts_by_run[run_id] = starts_by_run.get(run_id, 0) + 1
                                if starts_by_run[run_id] == 3:
                                    entered = event
                    if entered is not None:
                        self.assertTrue(admitted_projection_plan(output, entered["run_id"]),
                                        "SIGTERM must select the third actual generation with an admitted plan and zero effects")
                        self.assertEqual(entered["revision"], 0)
                        break
                    self.assertIsNone(process.poll(), "CLI exited before the actual admitted delay turn")
                    time.sleep(0.01)
                else:
                    self.fail("CLI never recorded the actual admitted effect delay entry")
                process.send_signal(signal.SIGTERM)
                self.assertEqual(process.wait(timeout=5), 1)
                result = json.loads((output / "result.json").read_text())
                self.assertFalse(result["passed"])
                self.assertEqual(result["qualification"], "unqualified")
                partial = json.loads((output / "partial.json").read_text())
                self.assertEqual(partial["outcome"], "refused")
                self.assertEqual(partial["saved_revision"], 0)
                self.assertFalse(partial["has_in_flight_effect"] or partial["unknown_effect"])
                self.assertEqual(partial["verified_tool_records"], 1)
                project = json.loads((output / "final.bcarto/project.json").read_text())
                self.assertEqual(project["crs"], {"kind": "epsg", "code": 3857})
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
