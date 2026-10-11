"""Offline tests for the independently decoded, version-pinned terrain tiles."""
import importlib.util
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("terrain_tiles", ROOT / "testdata/terrain/fetch_tiles.py")
tiles = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(tiles)


def chunk(kind, value):
    return struct.pack(">I", len(value)) + kind + value + struct.pack(">I", zlib.crc32(kind + value))


def png(packed, width=2, height=2):
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(packed)) + chunk(b"IEND", b""))


class TerrainTileFixtures(unittest.TestCase):
    def test_literal_terrarium_heights_include_zero_negative_and_fraction(self):
        for channels, expected in [([128, 0, 0], 0), ([127, 255, 128], -0.5),
                                   ([128, 0, 1], 1 / 256), ([129, 0, 0], 256)]:
            self.assertEqual(tiles.height_metres(bytes(channels)), expected)

    def test_all_png_filters_against_literal_rgb_bytes(self):
        expected = bytes([128, 0, 0, 127, 255, 128, 128, 0, 1, 129, 0, 0])
        # These filtered scanlines are literal arithmetic, not produced by the decoder.
        rows = [
            bytes([0, 128, 0, 0, 127, 255, 128, 0, 128, 0, 1, 129, 0, 0]),
            bytes([1, 128, 0, 0, 255, 255, 128, 1, 128, 0, 1, 1, 0, 255]),
            bytes([2, 128, 0, 0, 127, 255, 128, 2, 0, 0, 1, 2, 1, 128]),
            bytes([3, 128, 0, 0, 63, 255, 128, 3, 64, 0, 1, 2, 129, 192]),
            bytes([4, 128, 0, 0, 255, 255, 128, 4, 0, 0, 1, 2, 1, 128]),
        ]
        for filtering, packed in enumerate(rows):
            with self.subTest(filtering=filtering):
                self.assertEqual(tiles.decode_png(png(packed), 2, 2), expected)

    def test_crc_truncation_decompression_bomb_and_invalid_filter_fail(self):
        valid = png(bytes([0] * 14))
        damaged = bytearray(valid)
        damaged[16] ^= 1
        for data in [bytes(damaged), valid[:-1], png(b"\x00" * 1_000_000), png(bytes([5] + [0] * 13))]:
            with self.subTest(length=len(data)), self.assertRaises((ValueError, zlib.error)):
                tiles.decode_png(data, 2, 2)

    def test_cached_mosaic_publication_is_idempotent_and_refuses_changed_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            recipe = {"decoded_mosaic": {"filename": "mosaic.bin"}}
            tiles.publish_mosaic(recipe, root, b"original")
            tiles.publish_mosaic(recipe, root, b"original")
            (root / "mosaic.bin").write_bytes(b"modified")
            with self.assertRaises(ValueError):
                tiles.publish_mosaic(recipe, root, b"original")
            self.assertEqual((root / "mosaic.bin").read_bytes(), b"modified")

    def test_manifest_pins_adjacent_versions_and_independent_cross_edge_oracle(self):
        recipe = json.loads((ROOT / "testdata/terrain/tiles.json").read_text())
        west, east = recipe["tiles"]
        self.assertEqual(west["xyz"], [12, 2133, 1454])
        self.assertEqual(east["xyz"], [12, 2134, 1454])
        for tile in recipe["tiles"]:
            self.assertIn("?versionId=", tile["versioned_url"])
            self.assertEqual(len(tile["sha256"]), 64)
        wa, ea = west["pixel_corner_affine_epsg3857"], east["pixel_corner_affine_epsg3857"]
        self.assertAlmostEqual(wa[0] + 256 * wa[1], ea[0], places=7)
        self.assertEqual(wa[1:], ea[1:])
        sample = recipe["decoded_mosaic"]["cross_edge_sample"]
        h = sample["heights_m"]
        self.assertEqual((-h[0] + 9 * h[1] + 9 * h[2] - h[3]) / 16, 8329267 / 4096)
        self.assertEqual(sample["height_m"], 8329267 / 4096)


if __name__ == "__main__":
    unittest.main()
