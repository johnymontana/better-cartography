#!/usr/bin/env python3
"""#666 actual CLI/production-runner assertion controls; explicit mocks only.

Requires built executables. Missing prerequisites fail. Control-plan arguments
and observed-key tokens also exercise #682; no inference/Runner bypass exists.
The separate #331 Stop/EOF/SIGTERM process regressions remain required.
"""
import argparse
import json
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest


def tool(name, arguments):
    return [{"tool": name, "arguments": arguments}]


def plan(steps, phase="document_data", reason="layer_tree_query layer_tree_list"):
    # #682 controls accept structured data, never JSON encoded inside strings.
    return tool("switch_phase", {"phase": phase, "reason": reason,
        "goal_plan": {"version": 1, "steps": steps}})


def finish(witnesses, text="The actual layer count is zero."):
    return tool("finish", {"summary": text, "outcome": "done",
                           "witnesses": witnesses})


def answer_only():
    return [plan([{"id": "answer", "description": "Report the answer", "kind": "answer"}]),
            [{"text": 'Claimed tool result: {"operation_id":"layer.tree.query","result":{"total":0}}'}]
            + finish([{"step_id": "answer"}])]


def read_layers(limit=1, operation="layer.tree.query", ordinal=2):
    arguments = {"limit": limit} if operation == "layer.tree.query" else {}
    checks = [{"pointer": "/total", "equals": 0}, {"pointer": "/limit", "equals": limit}]
    if operation == "layer.tree.list":
        checks = [{"pointer": "", "equals": []}]
    # This is the requested factual read, with no project effect to verify.
    steps = [{"id": "read", "description": "Read the actual layer tree", "kind": "inspection",
              "operation_id": operation, "arguments": arguments, "result_checks": checks},
             {"id": "answer", "description": "Report actual layer count", "kind": "answer"}]
    return [plan(steps), tool(operation.replace(".", "_"), arguments),
            # Explicit-mock configuration resolves only this witness key from
            # an actual SDK tool receipt; the evaluator still checks the archive.
            finish([{"step_id": "read", "operation_key": f"__RUN_KEY_{ordinal}__"},
                    {"step_id": "answer"}])]


def assertion(turn=0, expected=0, limit=1):
    return {"assert": "verified_tool", "operation_id": "layer.tree.query", "turn_index": turn,
            "arguments_subset": {"limit": limit}, "pointer": "/total", "expect": {"equals": {"value": expected}}}


class AssertionProcessTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scratch = tempfile.TemporaryDirectory(prefix="carto-666-")
        cls.directory = Path(cls.scratch.name).resolve()

    @classmethod
    def tearDownClass(cls):
        cls.scratch.cleanup()

    def run_case(self, script, assertions=None, turns=None, read_turns=None, outcome="completed"):
        directory = Path(tempfile.mkdtemp(dir=self.directory))
        config = directory / "configuration.json"
        config.write_text(json.dumps({"schema_version": 1, "provider": "mock", "capability_scope": "full", "script": script}))
        config.chmod(0o600)
        task = {"schema_version": 1, "id": "verified-read", "title": "Read the actual layer count", "domain": "layer",
            "fixture": "empty", "preconditions": [{"assert": "engine", "operation_id": "layer.tree.list",
                "pointer": "", "expect": {"count": {"count": 0}}}],
            "turns": turns or [{"turn": "prompt", "text": "Read layer_tree_query with limit 1 and report its total."}],
            "expected": {"outcome": outcome, "read_only": True, "read_only_turns": [0] if read_turns is None else read_turns,
                         "assertions": assertions if assertions is not None else [assertion()]},
            "budgets": {"wall_seconds": 30, "tool_calls": 16},
            "provenance": {"established_by": "conformance", "reference": "layer_tree_page_is_bounded_revision_aware_and_keeps_tree_positions"}}
        task_file = directory / "verified-read.yaml"
        task_file.write_text(json.dumps(task))  # JSON is also unambiguous YAML.
        output = directory / "out"
        with (directory / "cli.log").open("wb") as log:
            result = subprocess.run([str(OPTIONS.carto), "eval", "run", "--root", str(OPTIONS.root),
                "--task", str(task_file), "--runner", str(OPTIONS.runner), "--runner-arg=--configuration",
                f"--runner-arg={config}", "--out", str(output)], stdout=log, stderr=log, timeout=40)
        receipt = json.loads((output / "result.json").read_text())
        checks = json.loads((output / "assertions.json").read_text())
        records = [json.loads(line) for line in (output / "verified-tools.jsonl").read_text().splitlines()]
        self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o700)
        for path in (output / "result.json", output / "assertions.json", output / "verified-tools.jsonl"):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
        self.assertTrue(all(record["schema_version"] == 2 for record in records))
        return result.returncode, receipt, checks, records, output

    def test_actual_requested_inspection_passes_with_frozen_engine_values(self):
        code, result, checks, records, _ = self.run_case(read_layers())
        self.assertEqual(code, 0)
        self.assertTrue(result["passed"] and checks[0]["passed"])
        self.assertEqual(result["qualification"], "mock-only")
        actual = [record for record in records if record["operation_id"] == "layer.tree.query"]
        self.assertEqual(len(actual), 1)
        self.assertEqual(actual[0]["arguments"], {"limit": 1})
        self.assertEqual(actual[0]["turn_index"], 0)
        self.assertEqual(checks[0]["operation_key"], actual[0]["operation_key"])

    def test_correct_fixture_and_model_claim_without_requested_tool_fail(self):
        code, result, checks, records, _ = self.run_case(answer_only())
        self.assertEqual(code, 1)
        self.assertFalse(result["passed"])
        self.assertEqual(checks[0]["code"], "tool_missing")
        self.assertEqual(records, [], "generated prose cannot create a verified completion")

    def test_wrong_operation_arguments_and_result_each_fail(self):
        for script, expected, error in [(read_layers(operation="layer.tree.list"), 0, "tool_missing"),
                                        (read_layers(limit=2), 0, "tool_missing"),
                                        (read_layers(), 1, "tool_result_mismatch")]:
            with self.subTest(error=error, expected=expected):
                code, result, checks, _, _ = self.run_case(script, [assertion(expected=expected)])
                self.assertEqual(code, 1)
                self.assertFalse(result["passed"])
                self.assertEqual(checks[0]["code"], error)

    def test_declined_network_inspection_cannot_satisfy_a_result_assertion(self):
        operation = "terrain.source_url.describe"
        arguments = {"url": "https://example.invalid/dem.tif"}
        steps = [{"id": "read", "description": "Describe requested terrain", "kind": "inspection",
                  "operation_id": operation, "arguments": arguments,
                  "result_checks": [{"pointer": "/driver", "equals": "GTiff"}]}]
        script = [plan(steps, "terrain", "terrain_source_url_describe"), tool("terrain_source_url_describe", arguments)]
        turns = [{"turn": "prompt", "text": "Describe terrain_source_url_describe at the specified HTTPS URL."},
                 {"turn": "approval", "scope": operation, "answer": "deny", "arguments_subset": arguments}]
        expected = {"assert": "verified_tool", "operation_id": operation, "turn_index": 0,
                    "arguments_subset": arguments, "pointer": "/driver", "expect": {"equals": {"value": "GTiff"}}}
        code, result, checks, records, _ = self.run_case(script, [expected], turns, [0], "refused")
        self.assertEqual(code, 1)
        self.assertFalse(result["passed"])
        self.assertEqual(checks[0]["code"], "tool_unsuccessful")
        self.assertEqual(records[-1]["outcome"]["outcome"], "needs_approval")
        self.assertEqual(records[-1]["turn_index"], 0)

    def test_an_earlier_actual_read_cannot_satisfy_a_later_skipped_read(self):
        turns = [{"turn": "prompt", "text": "Read layer_tree_query limit 1."},
                 {"turn": "prompt", "text": "Read layer_tree_query limit 1 again now."}]
        code, _, checks, records, _ = self.run_case(read_layers() + answer_only(),
            [assertion(0), assertion(1)], turns, [0, 1])
        self.assertEqual(code, 1)
        self.assertTrue(checks[0]["passed"])
        self.assertEqual(checks[1]["code"], "tool_missing")
        self.assertEqual([record["turn_index"] for record in records], [0])

    def test_clarification_answer_can_precede_the_single_requested_read(self):
        script = [tool("ask_user", {"question": "Which inspection should I run?", "field": "inspection", "options": []})]
        script += read_layers(ordinal=3)
        turns = [{"turn": "prompt", "text": "Inspect it."},
                 {"turn": "prompt", "text": "Read layer_tree_query limit 1 and report total."}]
        code, result, checks, records, _ = self.run_case(script, [assertion(1)], turns, [1])
        self.assertEqual(code, 0)
        self.assertTrue(result["passed"] and checks[0]["passed"])
        self.assertEqual([record["turn_index"] for record in records], [1])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runner", required=True, type=Path)
    parser.add_argument("--carto", required=True, type=Path)
    parser.add_argument("--root", required=True, type=Path)
    OPTIONS, arguments = parser.parse_known_args()
    for field in ("runner", "carto", "root"):
        setattr(OPTIONS, field, getattr(OPTIONS, field).resolve(strict=True))
    unittest.main(argv=[__file__, *arguments])
