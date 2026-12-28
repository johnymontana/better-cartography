"""Offline hiking exercise. All coordinates are synthetic, CC0-1.0."""
import hashlib
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "evals/skills/data"
PACK = ROOT / "testdata/catalog-fixtures"


class HikingInputs(unittest.TestCase):
    def test_paths_and_landmarks_fit_the_licensed_ramp(self):
        manifest = json.loads((PACK / "manifest.json").read_text())
        self.assertEqual(manifest["licence"], "CC0-1.0 (synthetic)")
        tile = "raster/dem-4269-1as.tif"
        spec = manifest["outputs"][tile]
        self.assertEqual(hashlib.sha256((PACK / tile).read_bytes()).hexdigest(), spec["sha256"])
        self.assertEqual(spec["expected"]["vertical_unit"], "metre")
        west, south, east, north = spec["expected"]["extent"]
        paths = json.loads((DATA / "hiking-trails.geojson").read_text())["features"]
        landmarks = json.loads((DATA / "hiking-landmarks.geojson").read_text())["features"]
        self.assertEqual([f["properties"]["trail_id"] for f in paths], ["T1", "T2"])
        self.assertEqual([f["properties"]["name"] for f in landmarks], ["Trailhead", "Fork", "Lookout"])
        for feature in paths + landmarks:
            self.assertEqual(feature["properties"]["source"], "Fictional Valley CC0")
        for path in paths:
            self.assertEqual(path["geometry"]["type"], "LineString")
            self.assertEqual(path["properties"]["class"], "path")
            for x, y in path["geometry"]["coordinates"]:
                # Both angular CRSs place these fictional vertices well
                # inside the footprint, over one cell clear of the edge.
                self.assertTrue(west + 1 / 3600 < x < east - 1 / 3600)
                self.assertTrue(south + 1 / 3600 < y < north - 1 / 3600)
        main, spur = [path["geometry"]["coordinates"] for path in paths]
        self.assertEqual(spur[0], main[3])
        self.assertEqual([f["geometry"]["coordinates"] for f in landmarks], [main[0], main[3], main[-1]])
