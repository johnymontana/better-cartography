"""Portable checks on the M5 negative controls. The App gate runs the real tools."""
import json
from pathlib import Path
import runpy
import tempfile
import unittest
import zlib

ROOT = Path(__file__).resolve().parents[2]
CHECKS = runpy.run_path(str(ROOT / "scripts/test-m5-evals.py"))


class M5Controls(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_skill_preflight_precedes_export_tools_and_approvals(self):
        for name in ["m5-29-raster", "m5-30-pdfx"]:
            mock = CHECKS["read"](ROOT / "evals/mocks" / (name + ".mock.json"))
            self.assertEqual(mock["script"][0], [{"tool": "read_skill", "arguments": {"id": "export"}}])
            self.assertEqual(mock["script"][1][0]["tool"], "switch_phase")

    def test_label_pin_starts_with_the_style_skill(self):
        mock = CHECKS["read"](ROOT / "evals/mocks/m5-proposal-pinned.mock.json")
        self.assertEqual(mock["script"][0], [{"tool": "read_skill", "arguments": {"id": "style-labels"}}])

    def test_every_control_changes_exactly_one_real_operation(self):
        evals = ROOT / "evals"
        wrong = self.root / "wrong"
        ids = CHECKS["make_controls"](evals, wrong)
        operations = {row["id"].replace(".", "_"): row
                      for row in CHECKS["read"](ROOT / "schemas/capabilities.json")["operations"]}
        for name in ids:
            file = name + ".mock.json"
            real = CHECKS["read"](evals / "mocks" / file)
            changed = CHECKS["read"](wrong / file)
            self.assertEqual(real["provider"], "mock")
            deltas = [(a, b) for a, b in zip(real["script"], changed["script"], strict=True) if a != b]
            self.assertEqual(len(deltas), 1, name)
            before, after = deltas[0]
            self.assertEqual(before[0]["tool"], after[0]["tool"])
            for stream in changed["script"]:
                for step in stream:
                    if step["tool"] in ("switch_phase", "finish", "ask_user", "read_skill"):
                        continue
                    row = operations[step["tool"]]
                    self.assertEqual(row["availability"]["state"], "implemented", name)
                    required = {arg["name"] for arg in row["arguments"] if arg["required"]}
                    arguments = step["arguments"]
                    self.assertLessEqual(required, set(arguments), name)
                    self.assertLessEqual(set(arguments), {a["name"] for a in row["arguments"]}, name)
                    for arg in row["arguments"]:
                        if arg["type"] == "enum" and arg["name"] in arguments:
                            self.assertIn(arguments[arg["name"]], arg["values"], name)

    def test_crashes_and_unresolved_calls_cannot_pass_as_wrong_states(self):
        case = self.root / "case"
        case.mkdir()
        row = {"task_id": "case", "passed": False, "provider_kind": "mock",
               "outcome": "completed", "generation_started": True}
        (self.root / "suite-result.json").write_text(json.dumps({"task_count": 1, "results": [row]}))
        oracle = CHECKS["ASSERTION_FAILURE"]
        for reason, code, index in [("runner exited", "state_mismatch", 0),
                                    (oracle, "tool_missing", 0),
                                    (oracle, "state_mismatch", 1)]:
            (case / "result.json").write_text(json.dumps({"message": reason}))
            (case / "assertions.json").write_text(json.dumps([{"passed": False, "index": index, "code": code}]))
            with self.assertRaises(ValueError):
                CHECKS["check_run"](self.root, ["case"], True)
        (case / "assertions.json").write_text(json.dumps([{"passed": False, "index": 0, "code": "state_mismatch"}]))
        CHECKS["check_run"](self.root, ["case"], True)

    def test_diagnostics_omit_tool_content_and_control_sequences(self):
        record = {"operation_id": "art.text.add", "arguments": {"name": "private"},
                  "outcome": {"outcome": "validation_error",
                              "errors": [{"code": "invalid", "message": "private"}, {"code": "\n::warning::"}]}}
        (self.root / "verified-tools.jsonl").write_text(json.dumps(record))
        self.assertEqual(CHECKS["receipt_summary"](self.root), "art.text.add/validation_error/invalid/?")

    def test_read_the_destination_profile_even_when_another_profile_is_embedded(self):
        evals = ROOT / "evals"
        raster = self.root / "m5-29-raster"
        raster.mkdir()
        (raster / "front.png").write_bytes(b"\x89PNG\r\n\x1a\n" + bytes(8) + bytes.fromhex("0000012000000090"))
        press = self.root / "m5-30-pdfx"
        press.mkdir()
        pdf = press / "front.pdf"
        data = b"%PDF-1.6\nPDF/X-4\n/DestOutputProfile 7 0 R\n"
        for n, name in [(7, "press"), (8, "proof")]:
            stream = zlib.compress((evals / f"fixtures/press/m5-{name}.icc").read_bytes())
            data += (f"{n} 0 obj\n<< /Length {len(stream)} /Filter /FlateDecode >>\nstream\n"
                     .encode() + stream + b"\nendstream\nendobj\n")
        pdf.write_bytes(data)
        CHECKS["check_files"](evals, self.root, False)
        pdf.write_bytes(data.replace(b"Profile 7", b"Profile 8"))
        with self.assertRaisesRegex(ValueError, "Wrong embedded output intent"):
            CHECKS["check_files"](evals, self.root, False)
