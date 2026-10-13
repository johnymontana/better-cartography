"""Pure reporting tests, authored here; no workload/renderer involved."""
import unittest
import json
from pathlib import Path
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

    def test_no_request_attempt_is_retained_beside_ten_successful_warm_requests(self):
        samples=[]; records=[]
        for index in range(11):
            request=f"request-{index}"
            samples.append({"index":index,"kind":"cold" if index==0 else "warm",
                            "origin_request_id":request})
            records.append({"renderer_id":"r","frame":index,"event":"presented","presented_time":index+1,
                "target_width":2048,"target_height":1280,"unqualified_reasons":[],"images":[{
                    "origin_request_id":request,"current_request_id":request,"image_id":index,
                    "requested_quality":"final","image_quality":"final","stage":"ready",
                    "width":2048,"height":1280,"cpu_nodes":1,"metal_nodes":0,"cache_hits":0,
                    "request_to_present_lower_seconds":.01,"request_to_present_upper_seconds":.02}]})
        manifest={"cohorts":[{"name":"example","renderer_id":"r","width":2048,"height":1280,"samples":samples}]}
        self.assertEqual(report.reduce(records,manifest)["cohorts"][0]["target_status"],"PASS")
        failed={"index":11,"kind":"warm","attempted":True,"origin_request_id":None,
                "observed_failure":"accepted edit produced no request"}
        samples.append(failed)
        cohort=report.reduce(records,manifest)["cohorts"][0]
        self.assertFalse(cohort["complete"])
        self.assertEqual(cohort["target_status"],"UNMET")
        self.assertEqual(cohort["warm_upper_bound"]["count"],10)
        self.assertEqual(len(cohort["outcomes"]),12)
        self.assertEqual(cohort["outcomes"][-1]["attempt"],failed)
        self.assertEqual(cohort["outcomes"][-1]["reason"],"no_originating_request")
        self.assertEqual(cohort["outcomes"][-1]["attempt_state"],"attempted")
        self.assertIsNone(cohort["outcomes"][-1]["first_presentation"])

    def test_frozen_untouched_template_is_incomplete_not_fabricated_attempts(self):
        manifest=json.loads((Path(__file__).parent/'native-attempts.template.json').read_text())
        output=report.reduce([],manifest)
        outcomes=[row for cohort in output['cohorts'] for row in cohort['outcomes']]
        self.assertEqual(len(outcomes),88)
        self.assertTrue(all(row['status']=='UNMET' and row['attempt_state']=='not_attempted'
                            and row['reason']=='attempt_not_recorded' for row in outcomes))
        self.assertTrue(all(not cohort['complete'] and cohort['target_status']!='PASS' for cohort in output['cohorts']))

    def test_contradictory_unattempted_request_is_refused(self):
        manifest={"cohorts":[{"name":"example","renderer_id":"r","width":2048,"height":1280,
            "samples":[{"kind":"cold","attempted":False,"origin_request_id":"actual-id"}]}]}
        with self.assertRaisesRegex(ValueError,"unattempted"):
            report.reduce([],manifest)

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
