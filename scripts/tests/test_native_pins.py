"""The portable guard uses the Mac preview's upstream versions and CI's PROJ."""

import hashlib
import json
import runpy
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
check = runpy.run_path(str(ROOT / "scripts/check-native-pins.py"))["check"]
build = runpy.run_path(str(ROOT / "deps/native/build.py"))


class NativeBuildTest(unittest.TestCase):
    def test_only_generated_sqlite_writer_version_can_differ(self):
        canonical = bytes(range(128))
        pin = {"size": len(canonical), "sha256": hashlib.sha256(canonical).hexdigest()}
        check_database = build["check_database"]
        check_database(canonical, canonical, pin)
        for offset in (0, 95, 96, 97, 98, 99, 100, 127):
            with self.subTest(offset=offset):
                changed = bytearray(canonical)
                changed[offset] ^= 1
                if 96 <= offset <= 99:
                    check_database(changed, canonical, pin)
                else:
                    with self.assertRaisesRegex(SystemExit, "generated"):
                        check_database(changed, canonical, pin)
                with self.assertRaisesRegex(SystemExit, "manifest"):
                    check_database(changed, changed, pin)
        with self.assertRaisesRegex(SystemExit, "manifest"):
            check_database(canonical, canonical, {**pin, "size": 127})

    def test_no_homebrew_in_nested_cmake_caches(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = Path(tmp, "build", "gdal", "CMakeCache.txt")
            cache.parent.mkdir(parents=True)
            for prefix in ("/opt/homebrew", "/usr/local"):
                cache.write_text(f"PROJ_DIR:PATH={prefix}/lib/cmake/proj")
                with self.assertRaisesRegex(SystemExit, "host path"):
                    build["check_cache"](Path(tmp))


class NativePinsTest(unittest.TestCase):
    def setUp(self):
        self.manifest = json.loads((ROOT / "deps/native/manifest.json").read_text())
        self.parts = self.manifest["components"]
        self.preview = json.loads((ROOT / "deps/preview/native-dependencies.json").read_text())
        self.action = (ROOT / ".github/actions/native-dependencies/action.yml").read_text()

    def test_only_the_homebrew_revision_is_ignored(self):
        zstd = self.parts["zstd"]["version"]
        self.preview["homebrew"]["zstd"]["version"] = zstd + "_12"
        check(self.manifest, self.preview, self.action)
        self.preview["homebrew"]["zstd"]["version"] = zstd + ".1_12"
        with self.assertRaisesRegex(ValueError, "zstd"):
            check(self.manifest, self.preview, self.action)

    def test_gdal_must_match_the_separate_preview_source_pin(self):
        self.parts["gdal"]["version"] = "0.0.1"
        with self.assertRaisesRegex(ValueError, "gdal"):
            check(self.manifest, self.preview, self.action)

    def test_no_silent_omission_or_component_override(self):
        self.parts["geos"]["cmake"].append("CMAKE_OSX_DEPLOYMENT_TARGET=26.0")
        with self.assertRaisesRegex(ValueError, "geos"):
            check(self.manifest, self.preview, self.action)
        del self.parts["geos"]
        with self.assertRaisesRegex(ValueError, "geos"):
            check(self.manifest, self.preview, self.action)

    def test_ci_install_checks_and_bottle_hash_must_match(self):
        proj = self.parts["proj"]["version"]
        for old in (
            f"!= {proj}",
            f"/proj--{proj}",
            f"= {proj}\n",
            f"PROJ_RUNTIME_VERSION={proj}",
            self.manifest["proj_db"]["bottle_sha256"],
        ):
            with self.subTest(old=old):
                with self.assertRaisesRegex(ValueError, "PROJ"):
                    check(self.manifest, self.preview, self.action.replace(old, "different"))
