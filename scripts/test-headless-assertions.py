#!/usr/bin/env python3
"""#666 actual CLI/production-runner assertion controls; explicit mocks only.

Requires built executables. Missing prerequisites fail. Every case uses the
current production tools; generated prose never supplies a verified completion.
The separate #331 Stop/EOF/SIGTERM process regressions remain required.
"""
import argparse
import json
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest


def tool(name, arguments):
    return [{"tool": name, "arguments": arguments}]


def phase(name="document_data", reason="layer_tree_query layer_tree_list"):
    return tool("switch_phase", {"phase": name, "reason": reason})


def finish(text="The actual layer count is zero."):
    return tool("finish", {"summary": text, "outcome": "done"})


def answer_only():
    return [[{"text": 'Claimed tool result: {"operation_id":"layer.tree.query","result":{"total":0}}'}]
            + finish()]


def read_layers(limit=1, operation="layer.tree.query"):
    arguments = {"limit": limit} if operation == "layer.tree.query" else {}
    # Finish ends the generation. Give the SDK a chance to deliver the read
    # before that boundary so the scorer sees the intended inspection.
    return [phase(), tool(operation.replace(".", "_"), arguments), finish()]


def assertion(turn=0, expected=0, limit=1):
    return {"assert": "verified_tool", "operation_id": "layer.tree.query", "turn_index": turn,
            "arguments_subset": {"limit": limit}, "pointer": "/total", "expect": {"equals": {"value": expected}}}


class ProcessCases(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if OPTIONS.artifacts_dir is None:
            cls.directory = Path(tempfile.mkdtemp(prefix="carto-666-")).resolve()
        else:
            cls.directory = OPTIONS.artifacts_dir
            cls.directory.mkdir(mode=0o700, parents=True, exist_ok=False)
        cls.directory.chmod(0o700)
        cls.failed = False
        cls.incomplete = False
        print(f"#666 private artifacts: {cls.directory}", file=sys.stderr, flush=True)

    def tearDown(self):
        # A test assertion/exception must not erase its own repro. Expected CLI
        # scoring failures are assertions within otherwise passing tests.
        result = self._outcome.result
        type(self).failed |= bool(result.failures or result.errors)

    @classmethod
    def tearDownClass(cls):
        if OPTIONS.artifacts_dir is not None or cls.failed or cls.incomplete:
            print(f"#666 retained private artifacts: {cls.directory}", file=sys.stderr, flush=True)
        else:
            shutil.rmtree(cls.directory)

    def run_case(self, script, assertions=None, turns=None, read_turns=None, outcome="completed"):
        type(self).incomplete = True
        directory = Path(tempfile.mkdtemp(prefix=f"{self._testMethodName}-", dir=self.directory))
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
        task_file.chmod(0o600)
        output = directory / "out"
        with (directory / "cli.log").open("wb") as log:
            (directory / "cli.log").chmod(0o600)
            result = subprocess.run([str(OPTIONS.carto), "eval", "run", "--root", str(OPTIONS.root),
                "--task", str(task_file), "--runner", str(OPTIONS.runner), "--runner-arg=--configuration",
                f"--runner-arg={config}", "--out", str(output)], stdout=log, stderr=log, timeout=40)
        # The pinned CLI writes this only after done, EOF and successful child
        # exit. Startup/protocol failures and forced runner termination cannot create it.
        # Require physical completion before a scorer rejection can pass a test.
        done = json.loads((output / "runner-done.json").read_text())
        self.assertEqual(done["provider_kind"], "mock")
        self.assertEqual(done["outcome"], outcome)
        self.assertIs(done["has_in_flight_effect"], False)
        self.assertIs(done["unknown_effect"], False)
        receipt = json.loads((output / "result.json").read_text())
        checks = json.loads((output / "assertions.json").read_text())
        records = [json.loads(line) for line in (output / "verified-tools.jsonl").read_text().splitlines()]
        self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o700)
        for path in (output / "result.json", output / "assertions.json", output / "verified-tools.jsonl"):
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
        self.assertTrue(all(record["schema_version"] in (2, 3) for record in records))
        type(self).incomplete = False
        return result.returncode, receipt, checks, records, output


class AssertionProcessTests(ProcessCases):
    def test_actual_requested_inspection_passes_with_frozen_engine_values(self):
        required = assertion()
        required["require_delivery"] = True
        code, result, checks, records, _ = self.run_case(read_layers(), [required])
        self.assertEqual(code, 0)
        self.assertTrue(result["passed"] and checks[0]["passed"])
        self.assertEqual(result["qualification"], "mock-only")
        actual = [record for record in records if record["operation_id"] == "layer.tree.query"]
        self.assertEqual(len(actual), 1)
        self.assertEqual(actual[0]["arguments"], {"limit": 1})
        self.assertEqual(actual[0]["turn_index"], 0)
        self.assertEqual(checks[0]["operation_key"], actual[0]["operation_key"])
        self.assertEqual(actual[0]["result_delivery"]["status"], "complete")
        self.assertIs(actual[0]["result_delivery"]["observed_by_model"], True)
        self.assertEqual(json.loads(actual[0]["result_delivery"]["presented_json"]), actual[0]["outcome"]["result"])

    def test_actual_oversized_query_keeps_raw_success_but_refuses_delivery(self):
        # Build a private standalone database through the real CLI; no Python
        # DuckDB binding or fabricated engine completion supplies the outcome.
        fixture = Path(tempfile.mkdtemp(prefix="database-", dir=self.directory))
        package = fixture / "owned.bcarto"
        source = fixture / "point.geojson"
        source.write_text(json.dumps({"type":"FeatureCollection", "features":[{
            "type":"Feature", "geometry":{"type":"Point", "coordinates":[0,0]}, "properties":{"value":42}}]}))
        for arguments in (["new", str(package)], ["add", str(package), str(source)]):
            subprocess.run([str(OPTIONS.carto), *arguments], check=True, capture_output=True, timeout=30)
        database = fixture / "external.duckdb"
        shutil.copyfile(package / "data.duckdb", database)
        sql = "SELECT i, repeat('x', 100) AS payload FROM range(100) q(i) ORDER BY i"
        arguments = {"database":str(database), "query":sql}
        expected = {"assert":"verified_tool", "operation_id":"data.database.query", "turn_index":0,
                    "arguments_subset":arguments, "pointer":"/returned_rows", "expect":{"equals":{"value":100}}}
        required = dict(expected, require_delivery=True)
        script = [phase(reason="data_database_query"), tool("data_database_query", arguments), finish("All rows delivered.")]
        turns = [{"turn":"prompt", "text":"Run data_database_query on the supplied database and return every requested row."}]
        code, result, checks, records, _ = self.run_case(script, [expected, required], turns=turns, outcome="refused")
        self.assertEqual(code, 1)
        self.assertFalse(result["passed"])
        self.assertTrue(checks[0]["passed"], "actual performed-read evidence remains factual")
        self.assertEqual(checks[1]["code"], "tool_delivery_incomplete")
        actual = next(record for record in records if record["operation_id"] == "data.database.query")
        self.assertEqual(actual["outcome"]["result"]["returned_rows"], 100)
        self.assertIs(actual["outcome"]["result"]["truncated"], False)
        self.assertEqual(actual["result_delivery"]["status"], "refused")
        self.assertIs(actual["result_delivery"]["observed_by_model"], True)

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
            with self.subTest(read=script[1][0], error=error, expected=expected):
                code, result, checks, _, _ = self.run_case(script, [assertion(expected=expected)])
                self.assertEqual(code, 1)
                self.assertFalse(result["passed"])
                self.assertEqual(checks[0]["code"], error)

    def test_declined_network_inspection_cannot_satisfy_a_result_assertion(self):
        operation = "terrain.source_url.describe"
        arguments = {"url": "https://example.invalid/dem.tif"}
        script = [phase("terrain", "terrain_source_url_describe"), tool("terrain_source_url_describe", arguments)]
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
        script += read_layers()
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
    parser.add_argument("--artifacts-dir", type=Path,
                        help="Retain all private raw artifacts in this NEW directory; existing paths are refused.")
    OPTIONS, arguments = parser.parse_known_args()
    for field in ("runner", "carto", "root"):
        setattr(OPTIONS, field, getattr(OPTIONS, field).resolve(strict=True))
    if OPTIONS.artifacts_dir is not None:
        OPTIONS.artifacts_dir = OPTIONS.artifacts_dir.resolve()
    unittest.main(argv=[__file__, *arguments], defaultTest="AssertionProcessTests")
