#!/usr/bin/env python3
"""Production-bridge oracle controls for #48; explicit mocks are never model evidence.

Run after the positive fast-feedback suite and corpus 001. Required binaries and
pinned fixtures must exist: startup failures cannot satisfy scoring negatives.
Private cases/receipts are retained so a failing CI run can be reproduced.
"""
import argparse
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest


def read_yaml(path):
    # Ruby is already used by the CI scripts; no Python YAML package is required.
    answer = subprocess.run(["ruby", "-rjson", "-ryaml", "-e",
                             "puts JSON.generate(YAML.safe_load(File.read(ARGV[0])))", str(path)],
                            check=True, capture_output=True, text=True, timeout=10)
    return json.loads(answer.stdout)


def call(operation, arguments):
    return [{"tool": operation.replace(".", "_"), "arguments": arguments}]


def finish():
    return call("finish", {"summary": "Actual values were inspected.", "outcome": "done"})


class FastFeedbackControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = OPTIONS.artifacts_dir or Path(tempfile.mkdtemp(prefix="carto-48-controls-"))
        if OPTIONS.artifacts_dir is not None:
            cls.directory.mkdir(parents=True, exist_ok=False, mode=0o700)
        cls.directory.chmod(0o700)
        print(f"#48 private controls: {cls.directory}", file=sys.stderr, flush=True)

    def run_case(self, case_id, change_task=None, change_script=None):
        directory = Path(tempfile.mkdtemp(prefix=self._testMethodName + "-", dir=self.directory))
        task = read_yaml(OPTIONS.root / "evals/regressions/fast-feedback" / (case_id + ".yaml"))
        config = json.loads((OPTIONS.root / "evals/regressions/fast-feedback/mocks" / (case_id + ".mock.json")).read_text())
        if change_task is not None:
            change_task(task)
        if change_script is not None:
            change_script(config["script"])
        task_path, config_path = directory / (case_id + ".yaml"), directory / "mock.json"
        for path, value in ((task_path, task), (config_path, config)):
            path.write_text(json.dumps(value))
            path.chmod(0o600)
        output = directory / "out"
        with (directory / "cli.log").open("wb") as log:
            (directory / "cli.log").chmod(0o600)
            result = subprocess.run([str(OPTIONS.carto), "eval", "run", "--task", str(task_path),
                "--root", str(OPTIONS.root), "--runner", str(OPTIONS.runner),
                "--runner-arg=--configuration", f"--runner-arg={config_path}", "--out", str(output)],
                stdout=log, stderr=log, timeout=140)
        receipt = json.loads((output / "result.json").read_text())
        self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE((output / "result.json").stat().st_mode), 0o600)
        return result.returncode, receipt, output

    def done(self, output, outcome="completed"):
        # Written after actual done, EOF and successful child exit. This makes
        # broken-oracle tests distinguish scorer rejection from runner failure.
        done = json.loads((output / "runner-done.json").read_text())
        self.assertEqual(done["provider_kind"], "mock")
        self.assertTrue(done["generation_started"])
        self.assertEqual(done["outcome"], outcome)
        self.assertFalse(done["has_in_flight_effect"] or done["unknown_effect"])
        return done

    def records(self, output):
        return [json.loads(line) for line in (output / "verified-tools.jsonl").read_text().splitlines()]

    def test_deliberately_broken_state_oracle_rejects_completed_real_edit(self):
        def wrong_expected(task):
            row = next(row for row in task["expected"]["assertions"]
                       if row["assert"] == "engine" and row.get("pointer") == "/0/name")
            row["expect"] = {"equals": {"value": "Deliberately incorrect oracle"}}
        code, receipt, output = self.run_case("ff02-direct-rename", change_task=wrong_expected)
        self.assertNotEqual(code, 0, "a broken oracle must fail the CI command")
        self.assertFalse(receipt["passed"])
        self.done(output)
        checks = json.loads((output / "assertions.json").read_text())
        self.assertTrue(any(not check["passed"] for check in checks))
        renamed = [record for record in self.records(output) if record["operation_id"] == "layer.name.set"]
        self.assertTrue(any(record["outcome"]["outcome"] == "success" for record in renamed))

    def test_directory_failure_retains_later_actual_success(self):
        directory = Path(tempfile.mkdtemp(prefix="mixed-suite-", dir=self.directory))
        configs = directory / "mocks"
        configs.mkdir()
        original = read_yaml(OPTIONS.root / "evals/regressions/fast-feedback/ff02-direct-rename.yaml")
        script = json.loads((OPTIONS.root / "evals/regressions/fast-feedback/mocks/ff02-direct-rename.mock.json").read_text())
        for case_id in ("a-fail", "b-pass"):
            task = json.loads(json.dumps(original))
            task["id"] = case_id
            if case_id == "a-fail":
                row = next(row for row in task["expected"]["assertions"] if row["assert"] == "engine" and row.get("pointer") == "/0/name")
                row["expect"] = {"equals": {"value": "Broken oracle"}}
            (directory / (case_id + ".yaml")).write_text(json.dumps(task))
            (configs / (case_id + ".mock.json")).write_text(json.dumps(script))
        output = directory / "out"
        with (directory / "cli.log").open("wb") as log:
            result = subprocess.run([str(OPTIONS.carto), "eval", "run", str(directory), "--root", str(OPTIONS.root),
                "--runner", str(OPTIONS.runner), "--mock-config-dir", str(configs), "--out", str(output)],
                stdout=log, stderr=log, timeout=140)
        self.assertNotEqual(result.returncode, 0)
        receipt = json.loads((output / "suite-result.json").read_text())
        self.assertEqual((receipt["task_count"], receipt["passed"], receipt["failed"]), (2, 1, 1))
        self.assertEqual([row["task_id"] for row in receipt["results"]], ["a-fail", "b-pass"])
        self.assertEqual([row["passed"] for row in receipt["results"]], [False, True])
        self.assertTrue(all(row["provider_kind"] == "mock" and row["generation_started"] for row in receipt["results"]))
        self.done(output / "a-fail")
        self.done(output / "b-pass")

    def test_actual_finish_after_read_passes(self):
        code, receipt, output = self.run_case("ff15-finish-after-dem-read")
        self.assertEqual(code, 0)
        self.assertEqual(receipt["qualification"], "mock-only")
        done = self.done(output)
        self.assertEqual(done["completion"], "done")
        self.assertEqual(done["completion_turn_index"], 0)

    def test_literal_finish_json_after_actual_read_fails(self):
        def literal(script):
            script[-1] = [{"text": '{"summary":"Read the actual metadata.","outcome":"done"}'}]
        code, receipt, output = self.run_case("ff15-finish-after-dem-read", change_script=literal)
        self.assertNotEqual(code, 0)
        self.assertFalse(receipt["passed"])
        self.assertIsNone(self.done(output)["completion"])
        self.assertTrue(any(record["operation_id"] == "terrain.source.describe" and
                            record["outcome"]["outcome"] == "success" for record in self.records(output)))

    def test_previous_prompt_finish_cannot_satisfy_final_prompt(self):
        def require(task):
            task["expected"]["require_finish"] = True
        def literal_last(script):
            script[-1] = [{"text": "The final answer is plain prose, not an actual finish call."}]
        code, receipt, output = self.run_case("ff14-continued-dem-read", change_task=require, change_script=literal_last)
        self.assertNotEqual(code, 0)
        self.assertFalse(receipt["passed"])
        done = self.done(output)
        self.assertIsNone(done["completion"])
        self.assertEqual(done["completion_turn_index"], 1)
        records = self.records(output)
        self.assertTrue(all(any(row["operation_id"] == "terrain.source.describe" and row["turn_index"] == index
                                and row["outcome"]["outcome"] == "success" for row in records) for index in (0, 1)))

    def test_missing_approval_remains_a_proposal(self):
        code, receipt, output = self.run_case("ff08-preserve-manual-labels", change_task=lambda task: task["turns"].pop())
        self.assertNotEqual(code, 0)
        self.assertFalse(receipt["passed"])
        self.done(output, "proposal")
        records = self.records(output)
        self.assertTrue(any(row["outcome"]["outcome"] == "needs_approval" for row in records))
        self.assertFalse(any(row["operation_id"] == "agent.constraint.add" and row["outcome"]["outcome"] == "success" for row in records))

    def test_wrong_approval_scope_cannot_resume_pending_call(self):
        def wrong_scope(task):
            task["turns"][-1]["scope"] = "agent.constraint.remove"
        code, receipt, output = self.run_case("ff08-preserve-manual-labels", change_task=wrong_scope)
        self.assertNotEqual(code, 0)
        self.assertFalse(receipt["passed"])
        events = [json.loads(line) for line in (output / "events.jsonl").read_text().splitlines()]
        self.assertTrue(any(event.get("event") == "approval" for event in events), "must reach the real pending approval")
        self.assertFalse((output / "runner-done.json").exists(), "mismatched scripted approval is a protocol failure")

    def test_unknown_mock_alias_cannot_rename_a_different_layer(self):
        def unknown(script):
            step = next(step for turn in script for step in turn if step.get("tool") == "layer_name_set")
            step["arguments"]["layer_id"] = "$layer:Missing"
        code, receipt, output = self.run_case("ff02-direct-rename", change_script=unknown)
        self.assertNotEqual(code, 0)
        self.assertFalse(receipt["passed"])
        self.done(output, "refused")
        answer = subprocess.run([str(OPTIONS.carto), "capability", "invoke", str(output / "final.bcarto"),
                                 "layer.tree.list", "--args", "{}"], check=True, capture_output=True, text=True, timeout=30)
        state = json.loads(answer.stdout)
        self.assertEqual(state["result"][0]["name"], "Countries")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--carto", type=Path, required=True)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--artifacts-dir", type=Path)
    OPTIONS, tests = parser.parse_known_args()
    OPTIONS.root, OPTIONS.carto, OPTIONS.runner = (path.resolve() for path in (OPTIONS.root, OPTIONS.carto, OPTIONS.runner))
    for path in (OPTIONS.carto, OPTIONS.runner):
        if not path.is_file():
            parser.error(f"required built executable missing: {path}")
    unittest.main(argv=[sys.argv[0], *tests])
