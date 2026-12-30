"""Scoring and redaction checks. Never launch a provider or model."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("replay", ROOT / "scripts/catalog/replay.py")
replay = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(replay)


class ReplayTests(unittest.TestCase):
    def setUp(self):
        corpus = replay.CORPUS.read_bytes()
        self.digest = hashlib.sha256(corpus).hexdigest()
        self.questions = json.loads(corpus)
        self.usage = dict(requests=6, observed_body_bytes=1230, observed_wire_bytes=1800,
                          reused_bytes=500, peak_buffer_bytes=500, staged_bytes=1230,
                          process_peak_bytes=1048576)
        samples = [dict(id=q["id"], hits=[], times_ms=[1, 2, 200]) for q in self.questions]
        self.run_data = dict(corpus_sha256=self.digest, path="rust_search", model="none", network="no_network_client", rows=1000,
                             cold_index_ms=999, first_search_ms=5000, warmups=1, repetitions=3,
                             process_peak_bytes=5000, build="test", samples=samples)

    def test_relevance_counts_top_three_and_excludes_ambiguous_or_absent(self):
        self.run_data["samples"][0]["hits"] = [
            dict(id="a", listing="review"), dict(id="b", listing="blocked"),
            dict(id=self.questions[0]["expected"][0], listing="supported")]
        metrics = replay.evaluate(self.run_data, self.questions, self.digest)
        eligible = [q["id"] for q in self.questions if q["expected"]]
        self.assertGreaterEqual(len(eligible), 50)
        self.assertEqual(metrics["eligible"], len(eligible))
        self.assertEqual(metrics["misses"], eligible[1:])
        self.assertAlmostEqual(metrics["top_three"], 1 / len(eligible))
        self.assertFalse(metrics["relevance_goal_met"])
        self.assertEqual(metrics["p50_ms"], 2)
        self.assertEqual(metrics["p95_ms"], 200)
        self.assertIsNone(metrics["native_goal_met"])

    def test_availability_is_distinct_from_relevance(self):
        for i, q in enumerate(self.questions):
            if q["id"] in {"q12", "q45", "q46", "q47", "q48", "q55", "q56", "q58"}:
                hit = dict(id=(q["expected"] or ["unsupported"])[0],
                           listing="blocked" if q["id"] == "q48" else "supported")
                self.run_data["samples"][i]["hits"].append(hit)
        metrics = replay.evaluate(self.run_data, self.questions, self.digest)
        self.assertEqual(metrics["false_availability"], ["q12", "q47", "q56"])
        for key in ("q12", "q45", "q46", "q47", "q48", "q58"):
            self.assertNotIn(key, metrics["misses"])
        self.assertIn("q55", metrics["clarify"])

    def test_native_latency_is_advisory_but_attempted_network_fails(self):
        self.run_data.update(path="native_model", network="denied", rejected_requests=0)
        for sample in self.run_data["samples"]:
            sample["times_ms"][-1] = 201
        self.assertFalse(replay.evaluate(self.run_data, self.questions, self.digest)["native_goal_met"])
        self.run_data["rejected_requests"] = 1
        with self.assertRaises(ValueError):
            replay.evaluate(self.run_data, self.questions, self.digest)

    def test_submitted_queries_use_the_field_page_size_and_network_guard(self):
        run = dict(self.run_data, path="native_submit", network="denied", page_size=50, rejected_requests=0)
        self.assertTrue(replay.evaluate(run, self.questions, self.digest)["native_goal_met"])
        for key, value in (("page_size", 20), ("network", "live"), ("rejected_requests", 1)):
            with self.assertRaises(ValueError):
                replay.evaluate({**run, key: value}, self.questions, self.digest)
        with self.assertRaises(ValueError):
            replay.evaluate(dict(run, path="native_model"), self.questions, self.digest)

    def test_native_report_scores_field_separately_and_preserves_partial_failure(self):
        hardware = replay.hardware()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            transfer = dict(self.usage, network="loopback", model="scripted_sdk", verified_resume=True,
                            offline_after_reopen=True, transfer="fixture.places", role_id="fixture.places",
                            provider_id="fixture", job_id="job", layer_id="layer", revision=1,
                            plan_id="a" * 64, snapshot_id="b" * 64, final_disk_bytes=1230)
            (root / "catalog-replay-transfer.json").write_text(json.dumps(transfer))
            for rows in replay.SIZES:
                run = dict(self.run_data, path="native_model", rows=rows, network="denied", rejected_requests=0)
                (root / f"catalog-replay-{rows}.json").write_text(json.dumps(run))
                submitted = dict(run, path="native_submit", page_size=50, samples=run["samples"].copy())
                hit = dict(id=self.questions[0]["expected"][0], listing="supported")
                submitted["samples"][0] = dict(submitted["samples"][0], hits=[hit])
                (root / f"catalog-submit-{rows}.json").write_text(json.dumps(submitted))

            def score(*args):
                argv = ["replay", "--native", folder, "--output", folder, *args]
                with patch.object(replay.sys, "argv", argv), patch.object(replay.sys, "platform", "darwin"), \
                        patch.object(replay, "hardware", return_value=hardware), patch("builtins.print"):
                    replay.main()
                return json.loads((root / "report.json").read_text())

            report = score()
            self.assertEqual(len(report["runs"]), 6)
            eligible = [q["id"] for q in self.questions if q["expected"]]
            for path, misses in (("native_model", eligible), ("native_submit", eligible[1:])):
                runs = [r for r in report["runs"] if r["path"] == path]
                self.assertEqual([r["rows"] for r in runs], list(replay.SIZES))
                for run in runs:
                    self.assertEqual(run["summary"]["misses"], misses)
            (root / "catalog-submit-50000.json").unlink()
            with self.assertRaises(FileNotFoundError):
                score()
            diagnostic = score("--failed-smoke")
            self.assertTrue(diagnostic["failed_smoke"])
            self.assertEqual(len(diagnostic["runs"]), 3)
            self.assertIn("incomplete Mac search field replay", diagnostic["unverified"])

    def test_duplicate_questions_invalid_timing_or_network_mode_never_score(self):
        for key, value in [("network", "live"), ("cold_index_ms", float("nan")), ("repetitions", 4),
                           ("corpus_sha256", "0" * 64), ("network_bytes", 1), ("requests", 1)]:
            with self.assertRaises(ValueError):
                replay.evaluate(dict(self.run_data, **{key: value}), self.questions, self.digest)
        self.run_data["samples"][0]["id"] = self.run_data["samples"][1]["id"]
        with self.assertRaises(ValueError):
            replay.evaluate(self.run_data, self.questions, self.digest)

    def test_transfer_needs_actual_fixture_delivery_and_verified_bytes(self):
        transfer = dict(self.usage, network="loopback", model="scripted_sdk", verified_resume=True,
                        offline_after_reopen=True, transfer="fixture.places", role_id="fixture.places",
                        provider_id="fixture", job_id="job", layer_id="layer", revision=1,
                        plan_id="a" * 64, snapshot_id="b" * 64, final_disk_bytes=1230)
        replay.verify_transfer(transfer)
        for key, value in [("role_id", "overture.places"), ("verified_resume", False),
                           ("reused_bytes", 0), ("observed_wire_bytes", 1000), ("snapshot_id", "")]:
            with self.assertRaises(ValueError):
                replay.verify_transfer(dict(transfer, **{key: value}))

    def test_compact_observations_do_not_infer_accessibility_from_success(self):
        values = dict(open_button_visible_to_ax=True, search_visible_to_ax=False, key_view_changed="true")
        values["details"] = {"search_visible_to_ax": "Lost <focus>"}
        table = replay.compact_observations(dict(accessibility=values))
        self.assertIn("Lost &lt;focus&gt;", table)
        self.assertNotIn("<focus>", table)
        self.assertEqual(table.count(">Observed<"), 1)
        self.assertEqual(table.count("Needs review"), 1)
        self.assertEqual(table.count("Not recorded"), 1)
        self.assertIn("VoiceOver", table)
        for missing in (None, [], {}, {"unknown": True}):
            self.assertEqual(replay.compact_observations(dict(accessibility=missing)).count("Not recorded"), 3)

    def test_report_surfaces_all_missed_observations_before_results(self):
        self.run_data["summary"] = replay.evaluate(self.run_data, self.questions, self.digest)
        transfer = dict(self.usage, network="loopback", model="scripted_sdk", verified_resume=True,
                        offline_after_reopen=True, transfer="fixture.places", role_id="fixture.places",
                        provider_id="fixture", job_id="job", layer_id="layer", revision=1,
                        plan_id="a" * 64, snapshot_id="b" * 64, final_disk_bytes=1230,
                        accessibility=dict(open_button_visible_to_ax=False, search_visible_to_ax=False,
                                           key_view_changed=False))
        report = dict(hardware=replay.hardware(), revision="test", unverified=[], runs=[self.run_data],
                      scripted_assistant_and_transfer=transfer)
        page = replay.html(report, self.questions)
        self.assertEqual(page.count("Needs review"), 3)
        self.assertLess(page.index("Needs review"), page.index("Warm p95"))
        self.assertIn("500 verified bytes", page)
        transfer["offline_after_reopen"] = False
        with self.assertRaises(ValueError):
            replay.html(report, self.questions)

    def test_fault_summary_requires_all_cases_and_resume_observation(self):
        marker = "CATALOG_REPLAY_USAGE " + json.dumps(self.usage) + "\n"
        stdout = "".join(f"test fixture::{name} ... {marker if label == 'Resume' else ''}ok\n"
                         for label, name in replay.FAULTS.items())
        summary = f"\ntest result: ok. {len(replay.FAULTS)} passed; 0 failed; 0 ignored; 0 measured\n"
        for invalid in (stdout, summary, stdout + summary.replace("0 ignored", "10 ignored"),
                        stdout.replace("... ok", "... ignored", 1) + summary,
                        stdout.replace(marker, "") + summary, stdout + marker + summary):
            with self.assertRaises(ValueError):
                replay.fault_summary(invalid)
        with patch.object(replay.subprocess, "run") as run:
            run.return_value.stdout = stdout + summary
            self.assertEqual(replay.run_faults()["usage"], self.usage)
            self.assertEqual(run.call_args.kwargs["env"]["CARTO_REQUIRE_HTTPFS"], "1")
            self.assertTrue(run.call_args.kwargs["check"])

    def test_report_renders_untrusted_strings_as_text(self):
        self.run_data["samples"][0]["hits"].append(dict(id="<script>", listing="review"))
        self.run_data["summary"] = replay.evaluate(self.run_data, self.questions, self.digest)
        page = replay.html(dict(hardware=replay.hardware(), revision="test", unverified=[], runs=[self.run_data]), self.questions)
        self.assertNotIn("<script>", page)
        self.assertIn("&lt;script&gt;", page)

    def test_failed_smoke_keeps_diagnostic_measurements_separate(self):
        self.run_data["summary"] = replay.evaluate(self.run_data, self.questions, self.digest)
        report = dict(hardware=replay.hardware(), revision="test", unverified=[], runs=[self.run_data])
        self.assertNotIn("diagnostic only", replay.html(report, self.questions))
        report["failed_smoke"] = True
        page = replay.html(report, self.questions)
        self.assertIn("The Mac test suite failed", page)
        self.assertLess(page.index("diagnostic only"), page.index("Warm p95"))
