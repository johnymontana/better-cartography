"""Pure reporting tests, authored here; no workload/renderer involved."""
import unittest
import report

class ReportTests(unittest.TestCase):
    def test_nearest_rank_and_even_median_keep_outlier(self):
        result = report.summary([0.1] * 9 + [3.0])
        self.assertEqual(result["p50_seconds"], 0.1)
        self.assertEqual(result["p95_seconds"], 3.0)
        self.assertEqual(result["max_seconds"], 3.0)

    def test_missing_attempt_remains_unmet(self):
        manifest = {"cohorts": [{"name": "example", "renderer_id": "r", "width": 2048, "height": 2048,
            "samples": [{"kind": "cold", "origin_request_id": "not-present"}]}]}
        output = report.reduce([], manifest)
        self.assertEqual(output["cohorts"][0]["outcomes"][0]["status"], "UNMET")
        self.assertEqual(output["cohorts"][0]["target_status"], "UNMET")

    def test_repeated_request_cannot_manufacture_ten_warm_recomputations(self):
        manifest = {"cohorts": [{"name": "example", "renderer_id": "r", "width": 2048, "height": 2048,
            "samples": [{"kind": "warm", "origin_request_id": "same"}] * 10}]}
        with self.assertRaisesRegex(ValueError, "repeated"):
            report.reduce([], manifest)

    def test_all_cache_image_does_not_count_as_numeric_recompute(self):
        image = {"origin_request_id": "r1", "current_request_id": "r1", "requested_quality": "final",
                 "image_quality": "final", "stage": "ready", "width": 512, "height": 512,
                 "cpu_nodes": 0, "metal_nodes": 0, "cache_hits": 900,
                 "request_to_present_lower_seconds": .01, "request_to_present_upper_seconds": .02}
        record = {"renderer_id": "r", "frame": 1, "event": "presented", "images": [image],
                  "target_width": 512, "target_height": 512, "unqualified_reasons": []}
        manifest = {"cohorts": [{"name": "example", "renderer_id": "r", "width": 512, "height": 512,
            "samples": [{"kind": "warm", "origin_request_id": "r1"}]}]}
        sample = report.reduce([record], manifest)["cohorts"][0]["outcomes"][0]
        self.assertEqual(sample["status"], "UNMET")
        self.assertIn("no_numeric_execution", sample["unqualified_records"][0]["reasons"])

    def test_stale_or_nonfinal_records_cannot_win_by_having_short_age(self):
        image = {"origin_request_id": "request", "current_request_id": "request", "requested_quality": "final",
                 "image_quality": "preview", "stage": "ready", "width": 2048, "height": 2048,
                 "request_to_present_lower_seconds": 0.1, "request_to_present_upper_seconds": 0.2}
        record = {"renderer_id": "r", "frame": 1, "event": "presented", "images": [image],
                  "target_width": 2048, "target_height": 2048, "unqualified_reasons": ["stale_scene"]}
        manifest = {"cohorts": [{"name": "example", "renderer_id": "r", "width": 2048, "height": 2048,
            "samples": [{"kind": "cold", "origin_request_id": "request"}]}]}
        sample = report.reduce([record], manifest)["cohorts"][0]["outcomes"][0]
        self.assertEqual(sample["status"], "UNMET")
        self.assertIn("not_final", sample["unqualified_records"][0]["reasons"])

if __name__ == "__main__":
    unittest.main()
