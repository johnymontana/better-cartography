"""Scoring and redaction checks. Never launch a provider or model."""
import importlib.util
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("replay", ROOT / "scripts/catalog/replay.py")
replay = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(replay)


class ReplayTests(unittest.TestCase):
    def setUp(self):
        self.questions = json.loads(replay.CORPUS.read_bytes())
        samples = [dict(id=q["id"], hits=[], times_ms=[1, 2, 200]) for q in self.questions]
        self.run_data = dict(path="rust_search", model="none", network="no_network_client", rows=1000,
                             cold_index_ms=999, first_search_ms=5000, warmups=1, repetitions=3,
                             process_peak_bytes=5000, build="test", samples=samples)

    def test_relevance_counts_top_three_and_excludes_ambiguous_or_absent(self):
        self.run_data["samples"][0]["hits"] = [
            dict(id="a", listing="review"), dict(id="b", listing="blocked"),
            dict(id=self.questions[0]["expected"][0], listing="supported")]
        metrics = replay.evaluate(self.run_data, self.questions)
        self.assertEqual(metrics["eligible"], 55)
        self.assertEqual(len(metrics["misses"]), 54)
        self.assertAlmostEqual(metrics["top_three"], 1 / 55)
        self.assertFalse(metrics["relevance_goal_met"])
        self.assertEqual(metrics["p50_ms"], 2)
        self.assertEqual(metrics["p95_ms"], 200)
        self.assertIsNone(metrics["native_goal_met"])

    def test_availability_is_distinct_from_relevance(self):
        for i, q in enumerate(self.questions):
            if q["id"] in {"q45", "q46", "q56", "q55"}:
                hit = dict(id=(q["expected"] or ["unsupported"])[0],
                           listing="blocked" if q["id"] == "q46" else "supported")
                self.run_data["samples"][i]["hits"].append(hit)
        metrics = replay.evaluate(self.run_data, self.questions)
        self.assertEqual(metrics["false_availability"], ["q45", "q56"])
        self.assertNotIn("q46", metrics["misses"])
        self.assertIn("q55", metrics["clarify"])

    def test_native_latency_is_advisory_but_attempted_network_fails(self):
        self.run_data.update(path="native_model", network="denied", rejected_requests=0)
        for sample in self.run_data["samples"]:
            sample["times_ms"][-1] = 201
        self.assertFalse(replay.evaluate(self.run_data, self.questions)["native_goal_met"])
        self.run_data["rejected_requests"] = 1
        with self.assertRaises(ValueError):
            replay.evaluate(self.run_data, self.questions)

    def test_duplicate_questions_invalid_timing_or_network_mode_never_score(self):
        for key, value in [("network", "live"), ("cold_index_ms", float("nan")), ("repetitions", 4)]:
            with self.assertRaises(ValueError):
                replay.evaluate(dict(self.run_data, **{key: value}), self.questions)
        self.run_data["samples"][0]["id"] = self.run_data["samples"][1]["id"]
        with self.assertRaises(ValueError):
            replay.evaluate(self.run_data, self.questions)

    def test_fault_summary_requires_all_cases_and_resume_observation(self):
        stdout = "".join(f"test fixture::{name} ... ok\n" for name in replay.FAULTS.values())
        with self.assertRaises(ValueError):
            replay.fault_summary(stdout)
        usage = 'CATALOG_REPLAY_USAGE {"reused_bytes":500}\n'
        with self.assertRaises(ValueError):
            replay.fault_summary(usage)
        with self.assertRaises(ValueError):
            replay.fault_summary(stdout + usage + "1 ignored")
        self.assertEqual(replay.fault_summary(stdout + usage + "0 ignored")["usage"]["reused_bytes"], 500)

    def test_report_renders_untrusted_strings_as_text(self):
        self.run_data["samples"][0]["hits"].append(dict(id="<script>", listing="review"))
        self.run_data["summary"] = replay.evaluate(self.run_data, self.questions)
        page = replay.html(dict(hardware=replay.hardware(), revision="test", unverified=[], runs=[self.run_data]), self.questions)
        self.assertNotIn("<script>", page)
        self.assertIn("&lt;script&gt;", page)
