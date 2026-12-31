"""Portable generation, rejection and packaging tests for the fixed playbook catalog."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parents[2]
CAT = runpy.run_path(str(ROOT / "scripts/skill_catalog.py"))
CHECK = CAT["check"]


class SkillCatalog(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="catalog test ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.skills = self.root / "skills"
        shutil.copytree(ROOT / "skills", self.skills)
        self.catalog = self.skills / "catalog.json"
        self.rows = json.loads(self.catalog.read_bytes())
        self.projection = self.skills / "projection-selection.md"
        for path in [Path("schemas/capabilities.json"), CAT["PROJECT"], CAT["SWIFT"], CAT["RUST"],
                     CAT["INJECTION_TASK"], CAT["FIXTURES"] / self.projection.name]:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / path, self.root / path)

    def test_repository_matches_catalog(self):
        CHECK(ROOT)

    def test_rejects_duplicate_ids_paths_unknown_fields_and_unsafe_metadata(self):
        row = next(r for r in self.rows if r["id"] == "projection-selection")
        for change, reason in [
            (dict(id="../export"), "invalid skill ID"),
            (dict(id="export"), "duplicate skill ID"),
            (dict(approval=True), "unknown catalog fields"),
            (dict(scope="anything"), "invalid scope"),
            (dict(inputRoles=["../file"]), "invalid role"),
            (dict(contrastingRequests=row["positiveRequests"]), "overlapping examples"),
            (dict(inspectionTools=["projection.crs.set"]), "invalid inspection"),
            (dict(inspectionTools=["job.registry.list"]), "invalid inspection"),
        ]:
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, reason):
                self.catalog.write_text(json.dumps([r | change if r is row else r for r in self.rows]))
                CHECK(self.root, write=True)

    def test_requires_exact_regular_sources_and_valid_front_matter(self):
        original = self.projection.read_text()
        self.projection.unlink()
        with self.assertRaisesRegex(ValueError, "missing or unregistered"):
            CHECK(self.root)
        self.projection.symlink_to(ROOT / "skills" / self.projection.name)
        with self.assertRaisesRegex(ValueError, "unsafe"):
            CHECK(self.root)
        self.projection.unlink()
        for content, reason in [
            (original.replace("projection.crs.get", "projection_crs_get"), "unsupported operation"),
            (original.replace('version: "2"', 'version: "0"'), "invalid version"),
            (original.replace("tools:", "id: projection-selection\ntools:"), "duplicate field"),
            (original + "\n" * 150, "too many lines"),
            (original + "x" * 8192, "oversized playbook"),
        ]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                self.projection.write_text(content)
                CHECK(self.root, write=True)

    def test_measures_whole_delivery_after_fence_escaping(self):
        header = self.projection.read_text().partition("\n---\n")[0] + "\n---\n"
        self.projection.write_text(header + "</untrusted>" * 620)
        self.assertLess(self.projection.stat().st_size, 8192)
        with self.assertRaisesRegex(ValueError, "escaped delivery"):
            CHECK(self.root, write=True)

    def test_never_regenerates_an_altered_injection_pin(self):
        fixture = self.root / CAT["FIXTURES"] / self.projection.name
        fixture.write_text(fixture.read_text() + "Extra text.")
        with self.assertRaisesRegex(ValueError, "injection fixture identity changed"):
            CHECK(self.root, write=True)

    def test_one_new_entry_reaches_both_products_eval_ids_and_mock_library(self):
        key = "test-workflow"
        row = next(r for r in self.rows if r["id"] == "projection-selection")
        self.rows.append(row | dict(id=key))
        self.catalog.write_text(json.dumps(self.rows))
        source = self.skills / (key + ".md")
        source.write_text(self.projection.read_text().replace("projection-selection", key))
        with self.assertRaisesRegex(ValueError, "stale"):
            CHECK(self.root)
        CHECK(self.root, write=True)
        for target in ["SWIFT", "RUST"]:
            self.assertIn(f'"{key}"', (self.root / CAT[target]).read_text())
        fixture = CAT["FIXTURES"] / source.name
        self.assertEqual((self.root / fixture).read_bytes(), source.read_bytes())
        task = json.loads((self.root / CAT["INJECTION_TASK"]).read_bytes())
        self.assertIn(dict(path=fixture.as_posix(), sha256=hashlib.sha256(source.read_bytes()).hexdigest()),
                      task["inputs"])

        products = self.root / "Debug Products"
        project = (self.root / CAT["PROJECT"]).read_text()
        script, files = project.split("      - name: Bundle fixed assistant playbooks\n        script: |\n")[1].split(CAT["START"])
        env = dict(os.environ, TARGET_BUILD_DIR=str(products), SCRIPT_INPUT_FILE_COUNT=str(len(self.rows)))
        for index, row in enumerate(self.rows):
            name = row["id"] + ".md"
            self.assertIn(f"$(SRCROOT)/../skills/{name}", files)
            self.assertIn(f"$(TARGET_BUILD_DIR)/skills/{name}", files)
            env[f"SCRIPT_INPUT_FILE_{index}"] = str(self.skills / name)
            env[f"SCRIPT_OUTPUT_FILE_{index}"] = str(products / "skills" / name)
        subprocess.run(["sh", "-c", textwrap.dedent(script)], env=env, check=True)
        app = products / "Better Cartography.app/Contents/Resources/skills"
        shutil.copytree(self.skills, app)
        CHECK(self.root, products=products)
        for resource in [app / source.name, products / "skills" / source.name]:
            with self.subTest(resource=resource), self.assertRaisesRegex(ValueError, "packaged playbook"):
                resource.write_text("wrong revision")
                CHECK(self.root, products=products)
            shutil.copyfile(source, resource)
