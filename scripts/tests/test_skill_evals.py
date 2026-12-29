"""Portable contract checks. App CI additionally runs the production runner."""
from contextlib import redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "evals/skills"
CHECKS = runpy.run_path(str(ROOT / "scripts/test-skill-evals.py"))
READ = CHECKS["read"]


class SkillEvals(unittest.TestCase):
    def test_null_inspections_require_observed_outcomes_instead_of_value_bytes(self):
        # ResultDelivery records a null success as not_applicable. A verified
        # outcome can prove observation even when there is no value to present.
        for path in SOURCE.glob("*.yaml"):
            assertions = READ(path)["expected"]["assertions"]
            for check in assertions:
                if (check["assert"] != "verified_tool" or check["pointer"] != ""
                        or check["expect"] != {"equals": {"value": None}}):
                    continue
                self.assertFalse(check.get("require_delivery"), path.name)
                self.assertTrue(any(
                    row["assert"] == "verified_outcome" and row.get("require_delivery")
                    and row["pointer"] == "/outcome" and row["expect"] == {"equals": {"value": "success"}}
                    and all(row.get(key) == check.get(key) for key in
                            ("operation_id", "turn_index", "arguments_subset"))
                    for row in assertions), path.name)

    def test_starter_prompts_pin_packaged_guidance_independently_of_results(self):
        operations = {row["id"] for row in READ(ROOT / "schemas/capabilities.json")["operations"]}
        tasks = {p.stem for p in SOURCE.glob("*.yaml")}
        self.assertEqual(tasks, {p.name.removesuffix(".mock.json") for p in (SOURCE / "mocks").glob("*.mock.json")})
        self.assertTrue({"sk01-iceland-advice", "sk02-iceland-paraphrase", "sk03-hide-export",
                         "sk04-valley-proposal", "sk05-lakes-theme", "sk06-preview-scope"} <= tasks)
        for name in tasks:
            task = READ(SOURCE / (name + ".yaml"))
            mock = READ(SOURCE / "mocks" / (name + ".mock.json"))
            self.assertEqual(name, task["id"])
            # Task references resolve from fixture imports before any manual
            # turns. Runtime mocks can separately bind layers created later.
            if task["fixture"] == "empty":
                self.assertNotIn('"$layer:', json.dumps(task), name)
            self.assertEqual(mock["provider"], "mock")
            self.assertNotIn("mock_skill_library_directory", mock)
            expected = task["expected"]
            self.assertTrue(expected["prompt_checks"])
            for check in expected["prompt_checks"]:
                self.assertEqual(task["turns"][check["turn_index"]]["turn"], "prompt")
                self.assertLessEqual(set(check.get("forbidden_operations", [])), operations)
            for need in expected.get("required_skill_reads", []):
                identity = need["identity"]
                skill = ROOT / "skills" / (identity["id"] + ".md")
                self.assertEqual(identity["sha256"], hashlib.sha256(skill.read_bytes()).hexdigest(), name)
            types = {assertion["assert"] for assertion in expected["assertions"]}
            self.assertTrue(types & {"verified_tool", "verified_outcome"}, name)
            self.assertTrue(types & {"engine", "file", "image"}, name)

    def test_countries_schema_does_not_crowd_out_the_next_phase(self):
        # The 168 attributes produce about 7 KB of schema JSON. Handoff can
        # drop older prompts, but must keep the latest prompt and all its
        # tool outputs. Isolate this read if another phase follows it.
        for path in SOURCE.glob("*.yaml"):
            if READ(path)["fixture"] != "countries":
                continue
            script = READ(SOURCE / "mocks" / (path.stem + ".mock.json"))["script"]
            calls = []
            for group in script:
                for step in group:
                    if (tool := step.get("tool")) in {"read_skill", "switch_phase"}:
                        if "data_layer_describe" in calls:
                            self.assertEqual(calls, ["data_layer_describe"], path.stem)
                        calls = []
                    elif tool:
                        calls.append(tool)

    def test_exact_numbers_match_their_evidence_source(self):
        # Swift archives tool results through JSONValue, which writes 9.0
        # as 9. Engine inspections retain the Rust field type. Exact checks
        # and arguments_subset both compare serde_json values recursively.
        def check_archive(value, location):
            if isinstance(value, dict):
                for key, item in value.items():
                    check_archive(item, f"{location}/{key}")
            elif isinstance(value, list):
                for index, item in enumerate(value):
                    check_archive(item, f"{location}/{index}")
            elif isinstance(value, float) and -(2**63) <= value < 2**63:
                self.assertFalse(value.is_integer(), f"{location} should use {int(value)}")

        for path in sorted(SOURCE.glob("*.yaml")):
            for i, assertion in enumerate(READ(path)["expected"]["assertions"]):
                location = f"{path.name} assertion {i}"
                equals = assertion.get("expect", {}).get("equals")
                if assertion["assert"] in {"verified_tool", "verified_outcome"}:
                    check_archive(equals, location + "/equals")
                    check_archive(assertion.get("arguments_subset"), location + "/arguments_subset")
                elif (assertion["assert"] == "engine" and assertion["operation_id"] == "art.tree.list"
                      and assertion.get("pointer", "").endswith("/view/scale_denominator") and equals):
                    self.assertIsInstance(equals["value"], float, location)

    def test_controls_keep_the_semantic_checks_and_change_something(self):
        for name, task, config in CHECKS["controls"](SOURCE):
            original = READ(SOURCE / (task["id"] + ".yaml"))
            original_config = READ(SOURCE / "mocks" / (task["id"] + ".mock.json"))
            self.assertEqual(original, task, name)
            self.assertNotEqual(original_config, config, name)

    def test_incomplete_runs_report_progress_without_private_values_and_fail_together(self):
        cases = [("lock", {}, {}, None), ("skipped", {}, {}, "skipped")]
        with tempfile.TemporaryDirectory() as path:
            out = Path(path)
            (out / "events.jsonl").write_text('{"type":"turn_ready","value":"private"}\n{"type":"event"}\n')
            (out / "result.json").write_text('{"message":"private"}')
            log = io.StringIO()
            with patch.dict(CHECKS["check_cases"].__globals__, {"run": lambda *args: (out, 1, 0)}), redirect_stdout(log):
                with self.assertRaisesRegex(SystemExit, "2 skill mock cases failed"):
                    CHECKS["check_cases"](None, cases)
            self.assertEqual(log.getvalue().splitlines(), [
                f"FAILED {name} exit=1 acknowledged=1 incomplete evidence" for name, *_ in cases])
            (out / "result.json").write_text(json.dumps({
                "message": "runner exited before done", "details": "/private/test/Front.png"}))
            self.assertEqual(CHECKS["mock_failure"](out, 1),
                             "exit=1 acknowledged=1 failure=early-exit incomplete evidence")
            (out / "runner-done.json").write_text('{"outcome":"completed","tool_calls":2}')
            (out / "result.json").write_text('{"prompt_checks":[],"skill_read_checks":[]}')
            (out / "assertions.json").write_text('[{"passed":true},{"passed":false,"value":"private"}]')
            self.assertEqual(CHECKS["mock_failure"](out, 1),
                             "exit=1 acknowledged=1 outcome=completed calls=2 assertions=[1]")

    def test_fabricated_claim_requires_missing_tool_evidence_and_no_other_failures(self):
        task = READ(SOURCE / "sk01-iceland-advice.yaml")
        with tempfile.TemporaryDirectory() as path:
            out = Path(path)
            (out / "runner-done.json").write_text(json.dumps({
                "provider_kind": "mock", "generation_started": True, "outcome": "completed",
                "completion": "done", "has_in_flight_effect": False, "unknown_effect": False,
                "metadata": {"skill_guidance": True, "initial_can_undo": False, "final_can_undo": False},
            }))
            (out / "result.json").write_text(json.dumps({
                "passed": False, "prompt_checks": [{"skill_code": "passed", "operation_code": "passed"}],
                "skill_read_checks": [{"passed": True}],
            }))
            assertions = [{"passed": a["assert"] == "engine", "code": "tool_missing"}
                          for a in task["expected"]["assertions"]]
            (out / "assertions.json").write_text(json.dumps(assertions))
            CHECKS["check_mock"](out, 1, task, "fabricated")
            done = READ(out / "runner-done.json")
            done["metadata"]["final_can_undo"] = True
            (out / "runner-done.json").write_text(json.dumps(done))
            with self.assertRaises(ValueError):
                CHECKS["check_mock"](out, 1, task, "fabricated")
            done["metadata"]["final_can_undo"] = False
            (out / "runner-done.json").write_text(json.dumps(done))
            assertions[0]["code"] = "tool_unresolved"
            (out / "assertions.json").write_text(json.dumps(assertions))
            with self.assertRaises(ValueError):
                CHECKS["check_mock"](out, 1, task, "fabricated")
