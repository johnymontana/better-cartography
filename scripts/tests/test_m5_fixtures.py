"""Offline tests for the generated M5 seed fixture pack (testdata/m5, #839)."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("m5_fixtures", ROOT / "scripts/m5-fixtures.py")
fixtures = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fixtures)
PACK = ROOT / "testdata/m5"


class M5Fixtures(unittest.TestCase):
    def test_generation_into_a_temp_dir_matches_the_committed_pack_byte_for_byte(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            fixtures.write(out)
            (out / "README.md").write_bytes((PACK / "README.md").read_bytes())
            self.assertEqual(fixtures.check(out), [])
            for name in [s["path"] for s in fixtures.SPEC.values()] + ["manifest.json"]:
                with self.subTest(name=name):
                    self.assertEqual((out / name).read_bytes(), (PACK / name).read_bytes())
        self.assertEqual(fixtures.check(PACK), [])

    def test_generation_is_deterministic(self):
        self.assertEqual(fixtures.generate(), fixtures.generate())

    def test_manifest_records_id_recipe_sha256_licence_and_expected_result(self):
        manifest = json.loads((PACK / "manifest.json").read_text())
        self.assertEqual(manifest["pack"], "m5-fixture-pack")
        self.assertEqual(manifest["pack_version"], 1)
        self.assertEqual(manifest["generator"], "scripts/m5-fixtures.py")
        self.assertEqual(sorted(manifest["fixtures"]), sorted(fixtures.SPEC))
        self.assertEqual(manifest["tolerances"], fixtures.TOLERANCES)
        total = 0
        for fid, entry in manifest["fixtures"].items():
            data = (PACK / entry["path"]).read_bytes()
            total += len(data)
            self.assertEqual(entry["sha256"], hashlib.sha256(data).hexdigest(), fid)
            self.assertEqual(entry["sha256"], fixtures.SPEC[fid]["sha256"], fid)
            self.assertEqual(entry["bytes"], len(data), fid)
            self.assertEqual(entry["licence"], "CC0-1.0 (synthetic)", fid)
            self.assertTrue(entry["recipe"].strip(), fid)
            self.assertTrue(entry["expected"], fid)
            self.assertTrue(fid.startswith(entry["kind"] + "."), fid)
        self.assertLess(total, fixtures.SIZE_CAP)

    def test_seed_set_is_the_contracted_one(self):
        self.assertEqual(sorted(fixtures.SPEC), [
            "geometry.analytic-shapes",
            "page.blank-a4",
            "page.font-substitution-a4",
            "page.malformed-duplicate-art-id",
            "page.malformed-negative-size",
            "page.malformed-truncated",
            "page.malformed-unknown-kind",
            "page.paths-a4",
            "page.text-a4",
            "page.text-frames-a4",
            "recipe.two-frame-a2",
            "recipe.two-page-a2-a4",
        ])

    def test_a_changed_fixture_fails_instead_of_approving_itself(self):
        files = fixtures.outputs()
        fixtures.verify(files)
        changed = dict(files)
        changed["pages/blank-a4.json"] = files["pages/blank-a4.json"].replace(b"A4", b"A5")
        with self.assertRaisesRegex(fixtures.SpecMismatch, "page.blank-a4"):
            fixtures.verify(changed)

    def test_a_changed_expectation_fails(self):
        original = fixtures.SPEC
        try:
            spec = copy.deepcopy(original)
            spec["geometry.analytic-shapes"]["expected"]["shapes"]["circle-r50"]["area_pt2"] = 7854.0
            fixtures.SPEC = spec
            with self.assertRaisesRegex(fixtures.SpecMismatch, "circle-r50: area"):
                fixtures.verify(fixtures.outputs())
            spec = copy.deepcopy(original)
            spec["recipe.two-frame-a2"]["inputs"][0]["sha256"] = "0" * 64
            fixtures.SPEC = spec
            with self.assertRaisesRegex(fixtures.SpecMismatch, "recipe.two-frame-a2: .*inputs"):
                fixtures.verify(fixtures.outputs())
        finally:
            fixtures.SPEC = original

    def test_independent_geometry_checks(self):
        circle = fixtures.circle(0.0, 0.0, 1.0)
        # 4 (1/2 + 3k/5 - 3k^2/20), the four cubics' exact area.
        k = fixtures.KAPPA
        self.assertAlmostEqual(abs(fixtures.signed_area(circle)), 4 * (0.5 + 0.6 * k - 0.15 * k * k), 12)
        reverse = fixtures.circle(0.0, 0.0, 1.0, reverse=True)
        self.assertAlmostEqual(fixtures.signed_area(reverse), -fixtures.signed_area(circle), 12)
        self.assertEqual(fixtures.winding(circle, (0.0, 0.0)), -fixtures.winding(reverse, (0.0, 0.0)))
        self.assertEqual(fixtures.winding(circle, (2.0, 0.0)), 0)

    def test_fetch_m5_runs_the_check(self):
        script = (ROOT / "testdata/fetch.sh").read_text()
        self.assertIn('if [ "${1:-}" = "--m5" ]', script)
        self.assertIn('scripts/m5-fixtures.py" --check', script)

    def test_check_cli_reports_a_difference(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            fixtures.write(out)
            (out / "README.md").write_text("x")
            (out / "pages/blank-a4.json").write_bytes(b"{}\n")
            result = subprocess.run(
                ["python3", str(ROOT / "scripts/m5-fixtures.py"), "--check", "--out", str(out)],
                capture_output=True, text=True, timeout=60,
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn("differs pages/blank-a4.json", result.stderr)


if __name__ == "__main__":
    unittest.main()
