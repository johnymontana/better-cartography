"""Offline tests of tetons-fixture-pack@1: manifest, committed subsets, refusals."""
import hashlib
import importlib.util
import io
import json
import os
import subprocess
from pathlib import Path
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("tetons_fetch", ROOT / "testdata/tetons/fetch.py")
FETCH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FETCH)
PACK = ROOT / "testdata/tetons"


class Response(io.BytesIO):
    def __init__(self, data, length=None, url="https://example.test/fixture"):
        super().__init__(data)
        self.headers = {} if length is None else {"Content-Length": str(length)}
        self.url = url

    def geturl(self):
        return self.url


def coordinates(geometry):
    """Every [x, y] position of a GeoJSON geometry."""
    def walk(value):
        if isinstance(value[0], (int, float)):
            yield value
        else:
            for item in value:
                yield from walk(item)
    yield from walk(geometry["coordinates"])


class TetonsManifestTests(unittest.TestCase):
    def setUp(self):
        self.pack = FETCH.manifest()

    def test_identity_geography_and_budget(self):
        pack = self.pack
        self.assertEqual((pack["schema_version"], pack["pack"], pack["pack_version"]),
                         (1, "tetons-fixture-pack", 1))
        self.assertEqual(pack["aoi_wgs84"], [-111.0, 43.45, -110.5, 43.95])
        self.assertEqual(pack["working_crs"], "EPSG:26912")
        self.assertEqual(pack["map_scale_denominator"], 100000)
        self.assertEqual(pack["gdal_reference_version"], "3.13.1")
        # The 3DEP tile fits the shared 50 MiB cap by about 1 MB; never raise it silently.
        self.assertEqual(pack["maximum_source_bytes"], 52428800)
        for recipe in [pack["dem"], *pack["vectors"]]:
            with self.subTest(recipe=recipe["id"]):
                self.assertTrue(recipe["source_url"].startswith("https://prd-tnm.s3.amazonaws.com/"))
                self.assertLessEqual(recipe["source_bytes"], pack["maximum_source_bytes"])
                self.assertRegex(recipe["source_sha256"], "^[0-9a-f]{64}$")
                review = recipe["license_review"]
                for key in ("status", "reviewed_date", "basis", "license_url", "attribution"):
                    self.assertTrue(review[key], key)
        self.assertEqual([v["id"] for v in pack["vectors"]],
                         ["gnis-wy", "nhd-17040101", "nhd-17040103"])

    def test_dem_window_is_exactly_the_aoi(self):
        dem = self.pack["dem"]
        x0, dx, _, y0, _, dy = dem["source_affine"]
        col, row, width, height = dem["srcwin"]
        self.assertEqual(dem["source_crs"], "EPSG:4269")
        self.assertEqual(dem["nodata"], -999999.0)
        self.assertEqual(dem["window_affine"][0], x0 + col * dx)
        self.assertAlmostEqual(dem["window_affine"][3], y0 + row * dy, places=9)
        west, south, east, north = self.pack["aoi_wgs84"]
        self.assertAlmostEqual(dem["window_affine"][0], west, places=6)
        self.assertAlmostEqual(dem["window_affine"][3], north, places=6)
        self.assertAlmostEqual(dem["window_affine"][0] + width * dx, east, places=6)
        self.assertAlmostEqual(dem["window_affine"][3] + height * dy, south, places=6)
        self.assertGreater(dem["window_bytes"], width * height * 4)

    def test_terrain_import_spec_pins_the_window(self):
        spec = json.loads((ROOT / "docs/qa/tetons-fixture/terrain-import.json.in").read_text())
        source = spec["sources"][0]
        self.assertEqual(source["location"], {"type": "linked_file", "path": "@DEM@"})
        self.assertEqual(source["expected_revision"],
                         {"type": "sha256", "value": self.pack["dem"]["window_sha256"]})
        self.assertEqual(spec["ownership"], "managed_copy")
        self.assertEqual(spec["processing"], {"mode": "source_extent",
                                              "crs": {"kind": "epsg", "code": 26912},
                                              "resolution_m": 30.0})
        self.assertEqual(spec["map_scale_denominator"], 100000.0)


class TetonsCommittedSubsetTests(unittest.TestCase):
    def setUp(self):
        self.record = json.loads((PACK / "derived.json").read_text())
        self.aoi = FETCH.manifest()["aoi_wgs84"]

    def test_checksums_match_derived_record(self):
        self.assertEqual(self.record["pack"], "tetons-fixture-pack")
        self.assertEqual(sorted(self.record["outputs"]),
                         ["lakes.geojson", "rivers.geojson", "towns.geojson"])
        FETCH.check_committed(self.record)
        total = sum(entry["bytes"] for entry in self.record["outputs"].values())
        self.assertLess(total, 256 * 1024, "committed subsets stay small")
        for name, entry in self.record["outputs"].items():
            with self.subTest(name=name):
                self.assertTrue(entry["argv"] and entry["inputs"])
                for argv in entry["argv"]:
                    self.assertEqual(argv[0], "ogr2ogr")
                    self.assertFalse(any("/Users/" in part or "/tmp/" in part for part in argv),
                                     "recorded argv is portable")

    def test_every_feature_is_named_typed_and_inside_the_aoi(self):
        west, south, east, north = self.aoi
        kinds = {"towns.geojson": "populated_place", "rivers.geojson": "river",
                 "lakes.geojson": "lake"}
        for name, kind in kinds.items():
            with self.subTest(name=name):
                collection = json.loads((PACK / name).read_text())
                self.assertTrue(collection["features"])
                for feature in collection["features"]:
                    properties = feature["properties"]
                    self.assertTrue(properties["name"].strip())
                    self.assertTrue(properties["gnis_id"])
                    self.assertEqual(properties["kind"], kind)
                    if kind != "populated_place":
                        self.assertIn(properties["huc8"], ("17040101", "17040103"))
                    for x, y in coordinates(feature["geometry"]):
                        self.assertTrue(west - 1e-5 <= x <= east + 1e-5, (name, x))
                        self.assertTrue(south - 1e-5 <= y <= north + 1e-5, (name, y))
        towns = {f["properties"]["name"]
                 for f in json.loads((PACK / "towns.geojson").read_text())["features"]}
        self.assertTrue({"Jackson", "Wilson", "Teton Village", "Moose", "Kelly",
                         "Colter Bay Village"} <= towns)
        rivers = {f["properties"]["name"]
                  for f in json.loads((PACK / "rivers.geojson").read_text())["features"]}
        self.assertTrue({"Snake River", "Buffalo Fork", "Pacific Creek", "Gros Ventre River"} <= rivers)

    def test_changed_committed_subset_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in self.record["outputs"]:
                (Path(directory) / name).write_bytes((PACK / name).read_bytes())
            FETCH.check_committed(self.record, Path(directory))
            (Path(directory) / "towns.geojson").write_bytes(b"{}")
            with self.assertRaisesRegex(ValueError, "identity mismatch"):
                FETCH.check_committed(self.record, Path(directory))


class TetonsAcquisitionTests(unittest.TestCase):
    def test_verify_fails_rather_than_skips_when_sources_are_absent(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(ValueError, "absent"):
                FETCH.verify_pack(Path(directory), ["gnis-wy"])

    def test_vector_download_is_pinned_and_atomic(self):
        payload = b"pinned archive"
        recipe = {"source_url": "https://example.test/archive.zip", "source_filename": "a.zip",
                  "source_bytes": len(payload),
                  "source_sha256": hashlib.sha256(payload).hexdigest()}
        pack = {"maximum_source_bytes": 1024}
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(ValueError, "identity mismatch"):
                FETCH.acquire_vector(recipe, pack, Path(directory),
                                     lambda url, timeout: Response(b"tampered data!", len(payload)))
            self.assertEqual(list((Path(directory) / "sources").iterdir()), [])
        with tempfile.TemporaryDirectory() as directory:
            FETCH.acquire_vector(recipe, pack, Path(directory),
                                 lambda url, timeout: Response(payload, len(payload)))
            self.assertEqual((Path(directory) / "sources/a.zip").read_bytes(), payload)

    def test_shell_default_fetch_ignores_republished_vector_archives(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            ne = root / "natural-earth"
            ne.mkdir()
            names = ["ne_110m_admin_0_countries", "ne_110m_populated_places",
                     "ne_110m_rivers_lake_centerlines", "ne_110m_lakes"]
            payload = b'{"type":"FeatureCollection","features":[]}\n'
            for name in names:
                (ne / (name + ".geojson")).write_bytes(payload)
            sums = root / "sums"
            sums.write_text("".join(hashlib.sha256(payload).hexdigest() + "  " + name + ".geojson\n" for name in names))
            binaries = root / "bin"
            binaries.mkdir()
            # The old --fetch all route fails exactly as after a monthly GNIS
            # republish. The intended DEM-only route needs no upstream archive.
            python = binaries / "python3"
            python.write_text('#!/bin/sh\n'
                              'if [ "$2" = "--fetch" ] && [ "$3" = "tetons-n44w111" ] && [ "$#" = 3 ]; then\n'
                              '  exit 0\nfi\n'
                              'echo "upstream GNIS republished: pinned archive refused" >&2\nexit 19\n')
            python.chmod(0o755)
            env = dict(os.environ, PATH=str(binaries) + os.pathsep + os.environ["PATH"],
                       NATURAL_EARTH_DIR=str(ne), NATURAL_EARTH_SUMS=str(sums))
            result = subprocess.run(["bash", str(ROOT / "testdata/fetch.sh"), "--tetons"],
                                    env=env, text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("--fetch tetons-n44w111", result.stdout)

    def test_over_budget_and_plain_http_sources_never_reach_the_network(self):
        def refuse(*args, **kwargs):
            self.fail("refused download reached the network")
        with tempfile.TemporaryDirectory() as directory:
            for url, size in (("https://example.test/big", 2048), ("http://example.test/a", 4)):
                with self.subTest(url=url), self.assertRaises(ValueError):
                    FETCH.download(url, Path(directory) / "x", size, "0" * 64, 1024, refuse)

    def test_nodata_declaration_is_required(self):
        info = {"size": [2, 2], "geoTransform": [0, 1, 0, 0, 0, -1],
                "bands": [{"type": "Float32", "noDataValue": -999999.0}]}
        FETCH.validate_metadata_with_nodata(info, [2, 2], [0, 1, 0, 0, 0, -1], -999999.0)
        for change in ({"noDataValue": None}, {"type": "Int16"}, {}):
            band = dict(info["bands"][0], **change)
            if not change:
                band.pop("noDataValue")
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "nodata"):
                FETCH.validate_metadata_with_nodata(dict(info, bands=[band]), [2, 2],
                                                    [0, 1, 0, 0, 0, -1], -999999.0)
        with self.assertRaisesRegex(ValueError, "affine"):
            FETCH.validate_metadata_with_nodata(info, [2, 2], [0, 1, 0, 1, 0, -1], -999999.0)

    def test_recorded_commands_clip_reproject_and_name_columns(self):
        pack = FETCH.manifest()
        plans = FETCH.derive_commands(pack, Path("/root"), Path("/work"))
        self.assertEqual(sorted(plans), ["lakes.geojson", "rivers.geojson", "towns.geojson"])
        for name, plan in plans.items():
            for argv in plan["commands"]:
                joined = " ".join(argv)
                with self.subTest(name=name):
                    self.assertIn("-clipsrc -111.0 43.45 -110.5 43.95", joined)
                    self.assertIn("-t_srs EPSG:4326", joined)
                    self.assertIn("-dim XY", joined)
                    self.assertIn(" AS name", joined)
                    self.assertIn("PROJ_NETWORK OFF", joined)


if __name__ == "__main__":
    unittest.main()
