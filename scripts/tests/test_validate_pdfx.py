"""Synthetic CLI contract tests only. These do not validate a production PDF."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "validate-pdfx.sh"
TOOL = '''#!/usr/bin/env python3
import json
import os
import sys
from pathlib import Path
if sys.argv[1:] == ["--version"]:
    print("test double v1")
    sys.exit()
assert sys.argv[1:3] == ["--analyze", "--timeout=120"]
assert sys.argv[3].startswith("--report=JSONV2,ALWAYS,ALLCHECKS,PATH=")
name = sys.argv[-1]
errors = {"missing-output-intent.pdf":"intent", "missing-font.pdf":"font", "outside-trim.pdf":"trim"}
code = errors.get(name)
mode = os.environ.get("FAKE_PDFX")
if mode == "license": sys.exit(102)
if mode == "fix": sys.exit(5)
if mode == "write": Path(name).write_bytes(b"modified")
if mode == "always": code = None
hit = {"triggers":[{"id":"unexpected" if mode == "wrong" else code}]}
hits = [hit] if code else []
if mode == "extra" and code: hits.append({"triggers":[{"id":"unrelated"}]})
checks = [{"severity":"Error", "comment":code, "hits":hits}]
report = {"env":{"license":"private"}, "result":{"steps":[{"checks":checks}]}}
if mode == "empty": report["result"]["steps"] = []
if mode != "absent": Path(sys.argv[3].split("PATH=")[1]).write_text(json.dumps(report))
sys.exit(3 if code else 0)
'''


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Validation(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "folder with spaces"
        self.root.mkdir()
        self.corpus = self.root / "pdfx"
        self.corpus.mkdir()
        for name in ("press", "press-compressed", "missing-output-intent", "outside-trim", "missing-font"):
            (self.corpus / (name + ".pdf")).write_bytes(b"%PDF-1.6 " + name.encode())
        self.tool = self.root / "fake"
        self.tool.write_text(TOOL)
        self.tool.chmod(0o700)
        self.profile = self.root / "check.kfpx"
        self.profile.write_bytes(b"mock profile")
        self.lock = self.root / "lock.json"
        self.lock.write_text(json.dumps(dict(binary_sha256=sha(self.tool), profile_sha256=sha(self.profile),
                                            version="test double v1",
                                            error_ids={"X4-07": "intent", "X4-08": "trim", "X4-09": "font"})))

    def invoke(self, mode, status):
        out = self.root / mode
        result = subprocess.run([SCRIPT, "--tool", self.tool, "--profile", self.profile, "--lock", self.lock,
                                 "--corpus", self.corpus, "--out", out], capture_output=True, text=True,
                                env={**os.environ, "FAKE_PDFX":mode}, timeout=30)
        self.assertEqual(result.returncode, status, result.stdout + result.stderr)
        if status == 2:
            self.assertIn("UNQUALIFIED", result.stderr)
            self.assertNotIn("PASS", result.stdout)
        return out

    def test_verified_positive_and_negative_reports_are_hashed(self):
        out = self.invoke("ok", 0)
        index = (out / "index.json").read_text()
        self.assertNotIn("private", index)
        cases = json.loads(index)["cases"]
        self.assertEqual(len(cases), 5)
        for case in cases:
            self.assertEqual(sha(out / case["report"]), case["report_sha256"])
            self.assertEqual(sha(self.corpus / case["file"]), case["sha256"])
        self.invoke("ok", 2)  # Never reuse evidence.

    def test_wrong_cause_additional_errors_and_false_negatives_fail(self):
        for mode in ("wrong", "extra", "always"):
            with self.subTest(mode=mode):
                out = self.invoke(mode, 1)
                self.assertFalse(json.loads((out / "index.json").read_text())["matched"])

    def test_missing_or_changed_tool_corpus_and_profile_are_unqualified(self):
        for mode in ("license", "absent", "empty", "fix", "write"):
            with self.subTest(mode=mode):
                self.invoke(mode, 2)
        self.assertEqual((self.corpus / "press.pdf").read_bytes(), b"%PDF-1.6 press")
        (self.corpus / "press.pdf").unlink()
        self.invoke("missing", 2)
        self.profile.write_bytes(b"wrong profile")
        self.invoke("changed-profile", 2)
        self.tool.write_text("wrong version")
        self.invoke("changed-tool", 2)
        self.tool.unlink()
        self.invoke("no-tool", 2)
