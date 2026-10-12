"""Pure receipt classification; never starts a process or engine."""
import unittest
from cancel import classify


def receipt(case, status):
    return {"case": case, "release": True, "gate_ns": 1_000_000_000, "result": {"status": status}}


class CancellationReceipts(unittest.TestCase):
    def test_timeout_is_not_overridden_by_a_late_pass(self):
        self.assertEqual(classify(0, True, receipt("cpu", "PASS"), "cpu")[0], "FAIL")

    def test_missing_phase_and_import_limit_are_not_passes(self):
        self.assertEqual(classify(0, False, receipt("metal", "NOT_EXERCISED"), "metal")[0], "NOT_EXERCISED")
        self.assertEqual(classify(0, False, receipt("import", "PASS"), "import")[0], "FAIL")

    def test_identity_debug_or_process_failure_refuses(self):
        self.assertEqual(classify(0, False, receipt("queued", "PASS"), "cpu")[0], "FAIL")
        value = receipt("cpu", "PASS")
        value["release"] = False
        self.assertEqual(classify(0, False, value, "cpu")[0], "FAIL")
        self.assertEqual(classify(1, False, receipt("cpu", "PASS"), "cpu")[0], "FAIL")

    def test_decoded_nonobject_shapes_remain_failed_attempts(self):
        for value in ([], None, {"result": []}, {"result": None}, {"result": "PASS"}):
            with self.subTest(value=value):
                self.assertEqual(classify(0, False, value, "cpu")[0], "FAIL")

    def test_actual_scoped_pass_is_retained(self):
        self.assertEqual(classify(0, False, receipt("cpu", "PASS"), "cpu"), ("PASS", []))
