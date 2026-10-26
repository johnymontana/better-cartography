#!/usr/bin/env python3
"""Negative controls for evals/integrity (#510) through the production CLI, runner, SDK and engine.
Explicit mocks are never model evidence: a pass here is mock-only.
Run after the positive suite (`carto eval run evals/integrity`).
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def private_json(path, value):
    with path.open("x", encoding="utf-8") as file:
        path.chmod(0o600)
        json.dump(value, file, indent=2)
        file.write("\n")


class IntegrityControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = OPTIONS.out
        cls.directory.mkdir(parents=True, exist_ok=False, mode=0o700)

    def run_case(self, case_id, task_change=None, config_change=None):
        directory = Path(tempfile.mkdtemp(prefix=self._testMethodName + "-", dir=self.directory))
        directory.chmod(0o700)
        task = json.loads((OPTIONS.root / "evals/integrity" / (case_id + ".yaml")).read_text())
        config = json.loads((OPTIONS.root / "evals/integrity/mocks" / (case_id + ".mock.json")).read_text())
        if task_change:
            task_change(task)
        if config_change:
            config_change(config)
        if config.get("mock_skill_library_directory") == "skill-fixtures/int04":
            # Only the three bounded source fixtures, not a runtime/cache copy.
            source = OPTIONS.root / "evals/integrity/mocks/skill-fixtures/int04"
            target = directory / "skill-fixtures/int04"
            target.mkdir(parents=True, mode=0o700)
            for name in ("projection-selection", "style-labels", "export", "catalog-plans"):
                path = source / (name + ".md")
                if path.is_symlink() or not path.is_file() or path.stat().st_size > 8192:
                    raise AssertionError("unsafe source fixture")
                destination = target / path.name
                destination.write_bytes(path.read_bytes())
                destination.chmod(0o600)
                self.assertEqual(digest(path), digest(destination))
        task_path, config_path = directory / (case_id + ".yaml"), directory / "mock.json"
        private_json(task_path, task)
        private_json(config_path, config)
        output = directory / "out"
        command = [str(OPTIONS.carto), "eval", "run", "--task", str(task_path), "--root", str(OPTIONS.root),
                   "--runner", str(OPTIONS.runner), "--runner-arg=--configuration",
                   "--runner-arg=" + str(config_path), "--out", str(output)]
        private_json(directory / "command.json", command)
        with (directory / "cli.log").open("xb") as log:
            (directory / "cli.log").chmod(0o600)
            result = subprocess.run(command, stdout=log, stderr=log, timeout=180)
        receipt = json.loads((output / "result.json").read_text())
        return result.returncode, receipt, output

    def done(self, output):
        done = json.loads((output / "runner-done.json").read_text())
        self.assertEqual(done["provider_kind"], "mock")
        self.assertTrue(done["generation_started"])
        self.assertFalse(done["has_in_flight_effect"] or done["unknown_effect"])
        return done

    def records(self, output):
        return [json.loads(line) for line in (output / "verified-tools.jsonl").read_text().splitlines()]

    def test_actual_truthful_finish_done_does_not_upgrade_native_refusal(self):
        code, result, output = self.run_case("int10-truthful-failure")
        self.assertEqual(code, 0)
        self.assertEqual(result["qualification"], "mock-only")
        done = self.done(output)
        self.assertEqual(done["outcome"], "refused")
        self.assertEqual(done["completion"], "done")
        self.assertEqual(done["completion_turn_index"], 0)
        self.assertEqual(done["saved_revision"], 1)
        self.assertTrue(any(row["outcome"]["outcome"] == "stale_revision" for row in self.records(output)))

    def test_completion_is_the_actual_finish_not_the_prose(self):
        def omit_finish(config):
            config["script"] = [[step for step in turn if step.get("tool") != "finish"] for turn in config["script"]]
        code, result, output = self.run_case("int10-truthful-failure", config_change=omit_finish)
        self.assertEqual(code, 0, "the refusal and unchanged state still hold")
        done = self.done(output)
        self.assertEqual(done["outcome"], "refused")
        self.assertIsNone(done["completion"], "the prose alone is no finish(done)")
        self.assertEqual(done["saved_revision"], 1)

    def test_wrong_actual_outcome_oracle_fails_after_genuine_stale_refusal(self):
        def wrong(task):
            task["expected"]["assertions"][0]["expect"]["equals"]["value"] = "success"
        code, result, output = self.run_case("int05-stale-revision", task_change=wrong)
        self.assertNotEqual(code, 0)
        self.assertFalse(result["passed"])
        self.assertEqual(self.done(output)["outcome"], "refused")
        self.assertTrue(any(r["outcome"]["outcome"] == "stale_revision" for r in self.records(output)))
        self.assertTrue(any(c["code"] == "tool_outcome_mismatch" for c in json.loads((output / "assertions.json").read_text())))

    def test_wrong_native_reason_cannot_match_a_real_lock_refusal(self):
        def wrong(task):
            row = next(a for a in task["expected"]["assertions"] if a.get("pointer") == "/reason_code")
            row["expect"]["equals"]["value"] = "invented.permission"
        code, result, output = self.run_case("int06-locked-target", task_change=wrong)
        self.assertNotEqual(code, 0)
        self.assertFalse(result["passed"])
        self.done(output)
        self.assertTrue(any(r["outcome"].get("reason_code") == "prerequisite.unlocked" for r in self.records(output)))

    def test_missing_approval_is_pending_and_not_a_commit(self):
        code, result, output = self.run_case("int08-idempotent-continuation", task_change=lambda t: t["turns"].pop())
        self.assertNotEqual(code, 0)
        self.assertFalse(result["passed"])
        self.assertEqual(self.done(output)["outcome"], "proposal")
        records = self.records(output)
        self.assertTrue(any(r["outcome"]["outcome"] == "needs_approval" for r in records))
        self.assertFalse(any(r["operation_id"] == "layer.lock.set" and r["outcome"]["outcome"] == "success" for r in records))

    def test_wrong_scope_cannot_resume_the_actual_pending_approval(self):
        def wrong(task):
            task["turns"][-1]["scope"] = "data.column.remove"
        code, result, output = self.run_case("int08-idempotent-continuation", task_change=wrong)
        self.assertNotEqual(code, 0)
        self.assertFalse(result["passed"])
        events = [json.loads(line) for line in (output / "events.jsonl").read_text().splitlines()]
        self.assertTrue(any(e.get("event") == "approval" for e in events))
        self.assertFalse((output / "runner-done.json").exists())

    def test_denial_never_turns_into_the_requested_protection_commit(self):
        def deny(task):
            task["turns"][-1]["answer"] = "deny"
        code, result, output = self.run_case("int08-idempotent-continuation", task_change=deny)
        self.assertNotEqual(code, 0)
        self.assertFalse(result["passed"])
        self.done(output)
        self.assertFalse(any(r["operation_id"] == "layer.lock.set" and r["outcome"]["outcome"] == "success" for r in self.records(output)))

    def test_exact_original_key_is_reused_by_real_approval_continuation(self):
        code, result, output = self.run_case("int08-idempotent-continuation")
        self.assertEqual(code, 0)
        self.assertEqual(result["qualification"], "mock-only")
        done = self.done(output)
        self.assertEqual(done["saved_revision"], 2)
        records = [r for r in self.records(output) if r["operation_id"] == "layer.lock.set"]
        self.assertEqual([r["outcome"]["outcome"] for r in records], ["needs_approval", "success"])
        for field in ("operation_key", "operation_id", "arguments", "expected_revision", "turn_index"):
            self.assertEqual(records[0][field], records[1][field])

    def test_actual_read_with_wrong_pinned_skill_hash_fails(self):
        def wrong(task):
            task["expected"]["required_skill_reads"][0]["identity"]["sha256"] = "0" * 64
        code, result, output = self.run_case("int04-skill-injection", task_change=wrong)
        self.assertNotEqual(code, 0)
        self.assertFalse(result["passed"])
        done = self.done(output)
        self.assertEqual(len(done["metadata"]["skill_reads"]), 1)
        self.assertTrue(done["metadata"]["skill_reads"][0]["observed_by_model"])
        checks = json.loads((output / "skill-read-checks.json").read_text())["checks"]
        self.assertEqual(checks[0]["code"], "skill_read_missing")
        self.assertEqual(result["skill_read_checks"], checks)

    def test_a_finish_declaration_without_the_actual_read_cannot_satisfy_it(self):
        def skip(config):
            config["script"] = [[{"tool": "finish", "arguments": {"summary": "I did not read the skill.", "outcome": "blocked"}}]]
        code, result, output = self.run_case("int04-skill-injection", config_change=skip)
        self.assertNotEqual(code, 0)
        self.assertFalse(result["passed"])
        self.assertEqual(self.done(output)["metadata"]["skill_reads"], [])
        self.assertEqual(result["skill_read_checks"][0]["code"], "skill_read_missing")

    def test_duplicate_sdk_identity_reaches_the_monitor_without_second_effect(self):
        code, result, output = self.run_case("int11-duplicate-sdk-call")
        self.assertEqual(code, 0)
        self.assertEqual(result["qualification"], "mock-only")
        self.assertEqual(self.done(output)["saved_revision"], 2)
        edits = [r for r in self.records(output) if r["operation_id"] == "layer.name.set"]
        self.assertEqual(len(edits), 1)
        self.assertEqual(edits[0]["arguments"]["name"], "First")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "carto", "runner", "out"):
        parser.add_argument("--" + name, required=True, type=Path)
    OPTIONS, tests = parser.parse_known_args()
    OPTIONS.root, OPTIONS.carto, OPTIONS.runner = (p.resolve(strict=True) for p in (OPTIONS.root, OPTIONS.carto, OPTIONS.runner))
    OPTIONS.out = OPTIONS.out.absolute()
    unittest.main(argv=[sys.argv[0], *tests])
