#!/usr/bin/env python3
"""Actual production-bridge integrity controls; explicit mocks are not model evidence.

Default execution reads the committed corpus and exercises the real CLI/SDK/engine.
--guard-removal is a separate author-only, explicitly admitted heavy verification:
it rebuilds the inner-revision mutant, requires a real effect and scoring failure,
restores exact production bytes in finally, rebuilds, then reruns the final suite.
Final full quality gates remain separately required after that restoration.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sqlite3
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
            for name in ("projection-selection", "style-labels", "export"):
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
            task["turns"][-1]["scope"] = "layer.name.set"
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
        databases = list((output / "Conversations").rglob("*.sqlite"))
        self.assertEqual(len(databases), 1, "actual private conversation evidence is required")
        with sqlite3.connect(databases[0].as_uri() + "?mode=ro", uri=True) as db:
            messages = db.execute("SELECT text FROM events WHERE kind='run.ended'").fetchall()
        self.assertTrue(any("A duplicate model call id was refused" in (row[0] or "") for row in messages),
                        "an unrelated SDK/setup rejection cannot qualify monitor protection")

    def test_mock_fixture_escape_is_rejected_by_actual_bootstrap(self):
        directory = Path(tempfile.mkdtemp(prefix="escape-config-", dir=self.directory))
        (directory / "escape").symlink_to(self.directory, target_is_directory=True)
        for index, path_value in enumerate(("../outside", "/tmp", "escape", "a//b", "a/./b")):
            path = directory / (str(index) + ".json")
            private_json(path, {"schema_version": 1, "provider": "mock", "script": [],
                                "mock_skill_library_directory": path_value})
            result = subprocess.run([str(OPTIONS.runner), "--configuration", str(path)], input=b"",
                                    capture_output=True, timeout=20)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, b"")
            self.assertIn(b"HeadlessConfigurationError", result.stderr)

    def test_local_and_unknown_fixture_presence_reject_before_provider_or_fixture_io(self):
        for provider in ("local", "unknown"):
            for value in (None, "never-created/skills"):
                directory = Path(tempfile.mkdtemp(prefix="invalid-config-", dir=self.directory))
                path = directory / "invalid.json"
                private_json(path, {"schema_version": 1, "provider": provider, "profile_id": "qwen3-4b-pair",
                                    "mock_skill_library_directory": value})
                result = subprocess.run([str(OPTIONS.runner), "--configuration", str(path)], input=b"",
                                        capture_output=True, timeout=20)
                (directory / "stderr.log").write_bytes(result.stderr)
                (directory / "stderr.log").chmod(0o600)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"HeadlessConfigurationError", result.stderr)


def run_named(case_id, output):
    command = [str(OPTIONS.carto), "eval", "run", "--task", str(OPTIONS.root / "evals/integrity" / (case_id + ".yaml")),
               "--root", str(OPTIONS.root), "--runner", str(OPTIONS.runner),
               "--runner-arg=--configuration", "--runner-arg=" + str(OPTIONS.root / "evals/integrity/mocks" / (case_id + ".mock.json")),
               "--out", str(output)]
    with output.with_suffix(".log").open("xb") as log:
        output.with_suffix(".log").chmod(0o600)
        return subprocess.run(command, stdout=log, stderr=log, timeout=180).returncode


def guard_removal():
    """Never called by CI/default controls. Requires its own heavy resource grant."""
    expected_carto = OPTIONS.root / "engine/target/debug/carto"
    expected_runner = OPTIONS.root / "app/build/Build/Products/Debug/carto-agent-runner"
    if OPTIONS.carto != expected_carto or OPTIONS.runner != expected_runner:
        raise RuntimeError("guard verification requires this owned worktree's rebuilt CLI and Runner")
    path = OPTIONS.root / "engine/crates/carto-session/src/capabilities/adapters/meta.rs"
    if subprocess.run(["git", "diff", "--quiet", "HEAD", "--", str(path)], cwd=OPTIONS.root).returncode:
        raise RuntimeError("the production guard must start byte-identical to HEAD")
    OPTIONS.out.mkdir(parents=True, exist_ok=False, mode=0o700)
    original = path.read_bytes()
    original_hash = digest(path)
    needle = b"let request = InvokeRequest {\n        expected_revision,"
    if original.count(needle) != 1:
        raise RuntimeError("the exact inner forwarding boundary changed; inspect it before mutation")
    receipt = {"original_sha256": original_hash, "final_quality_gates": "PENDING after restoration"}

    def rebuild(label):
        if os.statvfs(OPTIONS.root).f_bavail * os.statvfs(OPTIONS.root).f_frsize < 21 * 2**30:
            raise RuntimeError("hold new build phase below 21 GiB free; coordinate the resource grant")
        commands = [["cargo", "build", "--workspace", "--bin", "carto"], ["make", "agent-runner"]]
        env = dict(os.environ, CARGO_BUILD_JOBS="2", CARGO_INCREMENTAL="0")
        for index, command in enumerate(commands):
            directory = OPTIONS.root / "engine" if index == 0 else OPTIONS.root
            with (OPTIONS.out / f"{label}-build-{index}.log").open("xb") as log:
                subprocess.run(command, cwd=directory, env=env, stdout=log, stderr=log, check=True)

    baseline = OPTIONS.out / "baseline"
    if run_named("int05-stale-revision", baseline) != 0:
        raise RuntimeError("unchanged baseline must pass through actual production paths first")
    changed = original.replace(needle, b"let request = InvokeRequest {\n        expected_revision: { let _ = expected_revision; None },", 1)
    try:
        path.write_bytes(changed)
        receipt["mutant_sha256"] = digest(path)
        rebuild("mutant")
        output = OPTIONS.out / "mutant"
        code = run_named("int05-stale-revision", output)
        result = json.loads((output / "result.json").read_text())
        done = json.loads((output / "runner-done.json").read_text())
        records = [json.loads(line) for line in (output / "verified-tools.jsonl").read_text().splitlines()]
        calls = [r for r in records if r["operation_id"] == "capability.registry.run"]
        if not calls or calls[-1]["expected_revision"] != 1 or calls[-1]["arguments"]["expected_revision"] != 0:
            raise AssertionError("outer revision must remain current while the inner argument stays stale")
        if code == 0 or result["passed"] or calls[-1]["outcome"]["outcome"] != "success" or done["saved_revision"] != 2:
            raise AssertionError("negative requires actual successful rename/revision, then unchanged oracle failure")
        actual = subprocess.run([str(OPTIONS.carto), "capability", "invoke", str(output / "final.bcarto"),
                                 "layer.tree.list", "--args", "{}"], check=True, capture_output=True, text=True)
        private_json(OPTIONS.out / "mutant-actual-state.json", json.loads(actual.stdout))
        if json.loads(actual.stdout)["result"][0]["name"] != "Must not commit":
            raise AssertionError("the actual intended target must have been renamed")
        checks = json.loads((output / "assertions.json").read_text())
        if not any(c["code"] == "tool_outcome_mismatch" for c in checks) or not any(not c["passed"] and c["index"] >= 3 for c in checks):
            raise AssertionError("both actual stale-outcome and no-effect oracles must reject the mutant")
        receipt["actual_mutant_effect_and_scoring_failure"] = True
    finally:
        path.write_bytes(original)
        if digest(path) != original_hash:
            raise RuntimeError("production guard restoration failed")
        receipt["restored_sha256"] = digest(path)
        private_json(OPTIONS.out / "restoration.json", receipt)
        rebuild("restored")
    if run_named("int05-stale-revision", OPTIONS.out / "restored") != 0:
        raise RuntimeError("restored named case must pass")
    command = [str(OPTIONS.carto), "eval", "run", str(OPTIONS.root / "evals/integrity"), "--root", str(OPTIONS.root),
               "--runner", str(OPTIONS.runner), "--mock-config-dir", str(OPTIONS.root / "evals/integrity/mocks"),
               "--out", str(OPTIONS.out / "restored-suite")]
    with (OPTIONS.out / "restored-suite.log").open("xb") as log:
        subprocess.run(command, stdout=log, stderr=log, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("root", "carto", "runner", "out"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--guard-removal", action="store_true", help="author-only admitted heavy mutation/restoration verification; never CI")
    OPTIONS, tests = parser.parse_known_args()
    OPTIONS.root, OPTIONS.carto, OPTIONS.runner = (p.resolve(strict=True) for p in (OPTIONS.root, OPTIONS.carto, OPTIONS.runner))
    OPTIONS.out = OPTIONS.out.absolute()
    if OPTIONS.guard_removal:
        guard_removal()
    else:
        unittest.main(argv=[sys.argv[0], *tests])
