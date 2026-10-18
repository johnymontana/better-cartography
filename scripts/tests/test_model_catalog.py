"""The shipped model catalog (#42) agrees with its pin receipts, offline.

The receipts under docs/qa/model-catalog/ hold the Hugging Face tree of each pinned commit
and how each file's SHA-256 was established (scripts/model-catalog/pin.py). The catalog
resource must be exactly what the receipts produce, every LFS file's SHA-256 must be the
tree's own `lfs.oid`, and every commit must be the one docs/m3-status.md records.
"""
from pathlib import Path
import json
import re
import subprocess
import sys
import unittest

ROOT = Path(__file__).parents[2]
PIN = ROOT / "scripts/model-catalog/pin.py"
CATALOG = ROOT / "app/Packages/CartoAgent/Sources/CartoAgent/Catalog/Resources/model-catalog.json"
RECEIPTS = ROOT / "docs/qa/model-catalog"

sys.path.insert(0, str(PIN.parent))
import pin  # noqa: E402


class ModelCatalogTests(unittest.TestCase):
    def setUp(self):
        self.catalog = json.loads(CATALOG.read_text())

    def test_the_catalog_is_what_the_receipts_produce(self):
        result = subprocess.run([sys.executable, str(PIN), "--check"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_exactly_the_shipped_pair_and_the_30b_text_model(self):
        self.assertEqual([e["reference"]["repo"] for e in self.catalog["entries"]],
                         ["mlx-community/Qwen3-4B-Instruct-2507-4bit", "mlx-community/Qwen3-VL-4B-Instruct-4bit",
                          "mlx-community/Qwen3-30B-A3B-Instruct-2507-4bit"])
        self.assertEqual([p["id"] for p in self.catalog["profiles"]],
                         ["qwen3-4b-pair", "qwen3-30b-pair", "apple-system-local"])
        self.assertTrue(all(not p["recommended"] and p["evidence"] is None for p in self.catalog["profiles"]))

    def test_every_file_is_pinned_by_the_tree_of_its_commit(self):
        for entry in self.catalog["entries"]:
            repo, commit = entry["reference"]["repo"], entry["reference"]["revision"]
            with self.subTest(repo=repo):
                self.assertRegex(commit, r"^[0-9a-f]{40}$")
                receipt = json.loads((RECEIPTS / f"{repo.replace('/', '--')}@{commit}.json").read_text())
                self.assertEqual(receipt["commit"], commit)
                tree = {item["path"]: item for item in receipt["tree"]}
                for file in entry["files"]:
                    self.assertRegex(file["sha256"], r"^[0-9a-f]{64}$")
                    item = tree[file["path"]]
                    self.assertEqual(item["size"], file["bytes"])
                    if "lfs" in item:
                        self.assertEqual(item["lfs"]["oid"], file["sha256"])
                self.assertEqual(sum(f["bytes"] for f in entry["files"]), entry["total_bytes"])
                self.assertEqual({f["path"] for f in entry["files"]},
                                 {p for p in tree if pin.wanted(p) and tree[p]["type"] == "file"})

    def test_commits_match_the_status_document(self):
        status = (ROOT / "docs/m3-status.md").read_text()
        for entry in self.catalog["entries"]:
            repo, commit = entry["reference"]["repo"], entry["reference"]["revision"]
            rows = [line for line in status.splitlines() if f"`{repo}`" in line and line.startswith("|")]
            with self.subTest(repo=repo):
                self.assertTrue(rows)
                for row in rows:
                    self.assertIn(f"`{commit}`", row)

    def test_no_weights_are_committed(self):
        tracked = subprocess.run(["git", "ls-files"], cwd=ROOT, capture_output=True, text=True, check=True).stdout
        self.assertFalse([p for p in tracked.splitlines() if re.search(r"\.(safetensors|gguf|bin)$", p)])


if __name__ == "__main__":
    unittest.main()
