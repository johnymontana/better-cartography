"""Offline tests of the terrain acquisition and reference contract."""
import copy
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("terrain_fetch", ROOT / "testdata/terrain/fetch.py")
FETCH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FETCH)


class Response(io.BytesIO):
    def __init__(self, data, length=None, url="https://example.test/fixture"):
        super().__init__(data)
        self.headers = {} if length is None else {"Content-Length": str(length)}
        self.url = url

    def geturl(self):
        return self.url


class TerrainFixtureTests(unittest.TestCase):
    def test_atomic_download_and_existing_identity(self):
        payload = b"a small deterministic fixture"
        checksum = hashlib.sha256(payload).hexdigest()
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "source.tif"
            calls = []

            def opener(url, timeout):
                calls.append((url, timeout))
                return Response(payload, len(payload))

            for _ in range(2):
                FETCH.download("https://example.test/fixture", target, len(payload), checksum, 1024, opener)
            self.assertEqual(target.read_bytes(), payload)
            self.assertEqual(len(calls), 1)
            target.write_bytes(b"unexpected local data")
            with self.assertRaisesRegex(ValueError, "identity mismatch"):
                FETCH.download("https://example.test/fixture", target, len(payload), checksum, 1024, opener)
            self.assertEqual(len(calls), 1)

    def test_failed_downloads_never_publish_partial_or_unpinned_data(self):
        expected = b"abcd"
        checksum = hashlib.sha256(expected).hexdigest()
        scenarios = [
            (b"ab", None, "https://example.test/fixture"),
            (b"abcde", None, "https://example.test/fixture"),
            (b"wrong", 5, "https://example.test/fixture"),
            (b"dcba", 4, "https://example.test/fixture"),
            (expected, 4, "http://example.test/fixture"),
        ]
        for data, length, url in scenarios:
            with self.subTest(data=data, length=length, url=url), tempfile.TemporaryDirectory() as directory:
                target = Path(directory) / "source.tif"
                with self.assertRaises(ValueError):
                    FETCH.download("https://example.test/fixture", target, 4, checksum, 8,
                                   lambda *a, **kw: Response(data, length, url))
                self.assertEqual(list(Path(directory).iterdir()), [])
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(ValueError, "budget"):
                FETCH.download("https://example.test/fixture", Path(directory) / "source", 9, checksum, 8,
                               lambda *a, **kw: self.fail("over-budget download reached network"))

    def test_interrupted_download_cleans_temporary_file(self):
        with tempfile.TemporaryDirectory() as directory:
            def fail(*args, **kwargs):
                raise OSError("offline")
            with self.assertRaises(OSError):
                FETCH.download("https://example.test/fixture", Path(directory) / "source", 4,
                               hashlib.sha256(b"abcd").hexdigest(), 8, fail)
            self.assertEqual(list(Path(directory).iterdir()), [])

    def test_alignment_type_and_valid_zero_contract(self):
        dimensions = [17, 13]
        affine = [100.0, 10.0, 0.0, 200.0, 0.0, -10.0]
        info = {"size": dimensions, "geoTransform": affine, "bands": [{"type": "Float32"}]}
        FETCH.validate_metadata(info, dimensions, affine)
        changed = copy.deepcopy(info)
        changed["geoTransform"][0] += 5.0
        with self.assertRaisesRegex(ValueError, "affine"):
            FETCH.validate_metadata(changed, dimensions, affine)
        changed = copy.deepcopy(info)
        changed["bands"][0]["noDataValue"] = 0
        with self.assertRaisesRegex(ValueError, "nodata"):
            FETCH.validate_metadata(changed, dimensions, affine)

    def test_required_missing_input_fails_instead_of_counting_as_pass(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(ValueError, "required fixture is absent"):
                FETCH.verify_bytes(Path(directory) / "missing.tif", 4, "unused")

    def test_gdal_version_accepts_codename_but_rejects_a_different_release(self):
        with patch.object(FETCH, "run", return_value='GDAL 3.13.1 "Iowa City", released 2026/06/01'):
            self.assertIn("3.13.1", FETCH.require_gdal("3.13.1"))
            with self.assertRaisesRegex(ValueError, "pin GDAL"):
                FETCH.require_gdal("3.13.0")

    def test_manifest_is_bounded_and_reference_semantics_are_pinned(self):
        manifest = json.loads((ROOT / "testdata/terrain/sources.json").read_text())
        self.assertEqual(len({r["id"] for r in manifest["fixtures"]}), 2)
        for recipe in manifest["fixtures"]:
            self.assertLessEqual(recipe["source_bytes"], manifest["maximum_source_bytes"])
            self.assertEqual(recipe["srcwin"][2:], [512, 512])
            self.assertEqual(len(recipe["source_sha256"]), 64)
            self.assertTrue(recipe["license_review"]["attribution"])
            commands = FETCH.reference_commands(recipe, Path("inputs"), Path("outputs"))
            warp = commands[0]
            for flag, value in [("-et", "0"), ("-ovr", "NONE"), ("-wm", "64"), ("-r", "cubic")]:
                self.assertEqual(warp[warp.index(flag) + 1], value)
            self.assertIn("NUM_THREADS=1", warp)
            self.assertIn("-te", warp)
            self.assertIn("-ts", warp)
            self.assertNotIn("-compute_edges", commands[1])


if __name__ == "__main__":
    unittest.main()
