"""Offline tests for the generated M4 catalog fixture pack (#335)."""
import copy
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("catalog_fixtures", ROOT / "scripts/catalog-fixtures.py")
fixtures = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fixtures)
PACK = ROOT / "testdata/catalog-fixtures"


class CatalogFixtures(unittest.TestCase):
    def test_generation_into_a_temp_dir_matches_the_committed_pack_byte_for_byte(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            fixtures.write(out)
            (out / "README.md").write_bytes((PACK / "README.md").read_bytes())
            self.assertEqual(fixtures.check(out), [])
            self.assertEqual(fixtures.main(["--check", "--out", str(out)]), 0)
            for name in list(fixtures.SPEC) + ["manifest.json"]:
                with self.subTest(name=name):
                    generated = (out / name).read_bytes()
                    committed = (PACK / name).read_bytes()
                    self.assertEqual(hashlib.sha256(generated).hexdigest(),
                                     hashlib.sha256(committed).hexdigest())
                    self.assertEqual(generated, committed)
        self.assertEqual(fixtures.check(PACK), [])

    def test_regional_metadata_must_be_complete_and_bounded(self):
        spec = importlib.util.spec_from_file_location(
            "regional", ROOT / "scripts/catalog/check_regional_source.py"
        )
        regional = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(regional)
        for status, headers, body, valid in [
            (200, {"Content-Length": "4"}, b"data", True),
            (200, {}, b"data", True),
            (206, {}, b"data", False),
            (200, {"Content-Range": "bytes 0-3/5"}, b"data", False),
            (200, {"Content-Length": "4"}, b"dat", False),
            (200, {"Content-Length": "3"}, b"data", False),
            (200, {"Content-Length": "unknown"}, b"data", False),
            (200, {}, b"extra", False),
        ]:
            with self.subTest(status=status, headers=headers, body=body):
                response = io.BytesIO(body)
                response.status = status
                response.headers = headers
                if valid:
                    self.assertEqual(regional.read_metadata(response, 4), body)
                else:
                    with self.assertRaises(ValueError):
                        regional.read_metadata(response, 4)

    def test_regional_smoke_grids_preserve_signed_counts_and_distinct_crs(self):
        files = fixtures.regional_smoke_grids()
        for name, sample, epsg, layout, values in [
            ("synthetic-mapbiomas.tif", 1, 4326, "<4H", (3, 33, 3, 33)),
            ("synthetic-deafrica.tif", 2, 6933, "<4h", (0, 9, 32767, -999)),
        ]:
            with self.subTest(name=name):
                data = files[name]
                offset, = struct.unpack_from("<I", data, 4)
                count, = struct.unpack_from("<H", data, offset)
                entries = [struct.unpack_from("<HHII", data, offset + 2 + 12 * i) for i in range(count)]
                tags = {tag: val for tag, _, _, val in entries}
                self.assertEqual((tags[256], tags[257], tags[258], tags[339]), (2, 2, 16, sample))
                self.assertEqual(struct.unpack_from("<16H", data, tags[34735])[-1], epsg)
                self.assertEqual(struct.unpack_from(layout, data, tags[273]), values)
                if sample == 2:
                    self.assertEqual(data[tags[42113]:tags[42113] + 5], b"-999\0")
                else:
                    self.assertNotIn(42113, tags)

    def test_generation_is_deterministic(self):
        self.assertEqual(fixtures.generate(), fixtures.generate())

    def test_manifest_hashes_and_sizes_describe_the_committed_files(self):
        manifest = json.loads((PACK / "manifest.json").read_text())
        self.assertEqual(manifest["pack"], "catalog-fixture-pack")
        self.assertEqual(manifest["pack_version"], 1)
        self.assertEqual(manifest["generator"], "scripts/catalog-fixtures.py")
        self.assertEqual(manifest["licence"], "CC0-1.0 (synthetic)")
        self.assertEqual(sorted(manifest["outputs"]), sorted(fixtures.SPEC))
        total = 0
        for name, entry in manifest["outputs"].items():
            data = (PACK / name).read_bytes()
            total += len(data)
            digest = hashlib.sha256(data).hexdigest()
            self.assertEqual(entry["bytes"], len(data), name)
            self.assertEqual(entry["sha256"], digest, name)
            self.assertEqual(entry["expected"]["snapshot_id"], "sha256:" + digest, name)
            self.assertIn(entry["kind"], {"vector", "raster", "tile", "aoi", "page", "table", "service"})
            self.assertIn(entry["axis_order"], {"lon_lat", "x_y", "lat_lon"})
        self.assertLess(total + len((PACK / "manifest.json").read_bytes()), 256 * 1024)

    def test_a_changed_fixture_fails_instead_of_approving_itself(self):
        files = fixtures.outputs()
        fixtures.verify(files)
        damaged = dict(files)
        damaged["vector/places-v1.geojson"] = files["vector/places-v1.geojson"].replace(b'"E"', b'"Z"', 1)
        with self.assertRaises(fixtures.SpecMismatch):
            fixtures.verify(damaged, check_hashes=False)
        reformatted = dict(files)
        reformatted["pages/page-1.json"] = files["pages/page-1.json"] + b"\n"
        with self.assertRaisesRegex(fixtures.SpecMismatch, "snapshot_id"):
            fixtures.verify(reformatted)

    def test_a_changed_spec_fails_even_when_the_hash_is_updated(self):
        original = fixtures.SPEC
        try:
            fixtures.SPEC = copy.deepcopy(original)
            fixtures.SPEC["vector/places-v1.geojson"]["expected"]["feature_count"] = 7
            with self.assertRaises(fixtures.SpecMismatch):
                fixtures.generate()
        finally:
            fixtures.SPEC = original

    def test_check_reports_unexpected_and_modified_files(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            fixtures.write(out)
            (out / "README.md").write_text("pack\n")
            (out / "stray.json").write_text("{}")
            (out / "raster/dem-nodata.tif").write_bytes(b"II*\0")
            problems = fixtures.check(out)
            self.assertIn("unexpected stray.json", problems)
            self.assertIn("differs raster/dem-nodata.tif", problems)

    def test_literal_expectations_hold_in_the_bytes(self):
        """Independent re-reads of facts the Rust tests also rely on."""
        v1 = json.loads((PACK / "vector/places-v1.geojson").read_bytes())
        ids = [f.get("id") for f in v1["features"]]
        self.assertEqual(ids.count("E"), 2)
        self.assertEqual(ids.count(None), 1)
        v2 = json.loads((PACK / "vector/places-v2.geojson").read_bytes())
        v2_ids = {f.get("id") for f in v2["features"]}
        self.assertTrue({"A.1", "A.2", "G"} <= v2_ids and not {"A", "C"} & v2_ids)
        self.assertIn("kind", v2["features"][0]["properties"])
        self.assertNotIn("class", v2["features"][0]["properties"])
        pages = [json.loads((PACK / f"pages/page-{i}.json").read_bytes()) for i in (1, 2, 3)]
        self.assertEqual([len(p["features"]) for p in pages], [3, 3, 1])
        self.assertEqual({p["numberMatched"] for p in pages}, {7})
        self.assertEqual([[l["href"] for l in p["links"]] for p in pages], [["{{next}}"], ["{{next}}"], []])
        tiff = (PACK / "raster/dem-nodata.tif").read_bytes()
        self.assertEqual(tiff[:4], b"II*\0")
        self.assertIn(b"-9999\0", tiff)
        self.assertIn(b">foot</Item>", (PACK / "raster/dem-3857-ft.tif").read_bytes())

    def test_png_tiles_are_stored_deflate_with_the_literal_terrarium_heights(self):
        for (z, x, y), height in fixtures.TERRARIUM.items():
            with self.subTest(tile=(z, x, y)):
                data = (PACK / f"tiles/terrarium/{z}/{x}/{y}.png").read_bytes()
                self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
                length = struct.unpack(">I", data[33:37])[0]
                stream = data[41:41 + length]
                self.assertEqual(stream[:2], b"\x78\x01")
                self.assertEqual(stream[2] & 0b110, 0, "BTYPE 00: stored block")
                raw = zlib.decompress(stream)
                r, g, b = raw[1:4]
                self.assertEqual(r * 256 + g + b / 256 - 32768, height)

    def test_overture_parts_keep_row_groups_apart_with_literal_statistics(self):
        manifest = json.loads((PACK / "manifest.json").read_text())
        for name in ("vector/overture/part-0.parquet", "vector/overture/part-1.parquet"):
            with self.subTest(name=name):
                data = (PACK / name).read_bytes()
                expected = manifest["outputs"][name]["expected"]
                self.assertEqual(data[:4] + data[-4:], b"PAR1PAR1")
                footer = struct.unpack("<I", data[-8:-4])[0]
                self.assertEqual(footer, expected["footer_bytes"])
                groups = expected["row_groups"]
                for group, following in zip(groups, groups[1:]):
                    # DuckDB merges reads less than 16 KiB apart.
                    self.assertGreaterEqual(following["offset"] - group["offset"] - group["bytes"],
                                            32 * 1024)
                last = groups[-1]
                self.assertGreaterEqual(len(data) - 8 - footer - last["offset"] - last["bytes"],
                                        32 * 1024, "DuckDB reads at least the last 16 KiB")
                for group in groups:
                    west, south, east, north = group["bbox"]
                    self.assertIn(struct.pack("<f", west), data[group["offset"]:])
                self.assertIn(b'"primary_column":"geometry"', data)
        damaged = dict(fixtures.outputs())
        part = bytearray(damaged["vector/overture/part-0.parquet"])
        part[-5] ^= 0xFF
        damaged["vector/overture/part-0.parquet"] = bytes(part)
        with self.assertRaises(fixtures.SpecMismatch):
            fixtures.verify(damaged, check_hashes=False)


if __name__ == "__main__":
    unittest.main()
