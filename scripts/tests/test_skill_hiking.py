"""Offline hiking inputs for the synthetic exercise and the Jenny Lake review."""
import hashlib
import json
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "evals/skills/data"
PACK = ROOT / "testdata/catalog-fixtures"


class HikingInputs(unittest.TestCase):
    def test_west_shore_sources_and_geometry(self):
        folder = ROOT / "testdata/hiking"
        sources = json.loads((folder / "sources.json").read_bytes())["files"]
        self.assertEqual(set(sources), {"trails.geojson", "landmarks.geojson", "elevation.tif"})
        for name, source in sources.items():
            self.assertEqual(hashlib.sha256((folder / name).read_bytes()).hexdigest(), source["sha256"])
        terrain = sources["elevation.tif"]
        baseline = json.loads((ROOT / "testdata/tetons/sources.json").read_bytes())["dem"]
        self.assertEqual(terrain["source_sha256"], baseline["source_sha256"])
        self.assertEqual(terrain["vertical"], "NAVD88 metres")
        west, south, east, north = terrain["extent"]
        trails = json.loads((folder / "trails.geojson").read_bytes())["features"]
        sites = json.loads((folder / "landmarks.geojson").read_bytes())["features"]
        self.assertEqual(len(trails), 11)
        by_id = {}
        for feature in trails:
            props = feature["properties"]
            self.assertEqual(props["sourceoriginator"], "National Park Service")
            self.assertEqual(props["seasonopen"], "Unknown")
            self.assertEqual(feature["geometry"]["type"], "LineString")
            by_id[props["sourcefeatureid"]] = feature["geometry"]["coordinates"]
        self.assertEqual(sum(map(len, by_id.values())), 1716)
        # Check connectivity in memory. Preserve every published segment direction on disk.
        segments = [5482, -5479, 5486, 5473, -5474, -5516, -5517, -5512, -5518]
        ring = [by_id[str(abs(i))][::1 if i > 0 else -1] for i in segments]
        for current, following in zip(ring, ring[1:] + ring[:1]):
            self.assertEqual(current[-1], following[0])
        self.assertEqual(by_id["5481"][0], by_id["5473"][0])
        self.assertEqual({tuple(by_id["5480"][i]) for i in (0, -1)},
                         {tuple(by_id["5512"][0]), tuple(by_id["5516"][0])})
        self.assertEqual([(p["properties"]["gnis_id"], p["properties"]["name"]) for p in sites],
                         [("1589931", "Inspiration Point"), ("1597141", "Hidden Falls"), ("1598649", "Cascade Canyon")])
        landmarks = [p["geometry"]["coordinates"] for p in sites]
        self.assertNotIn(landmarks[1], by_id["5481"])  # The falls and the overlook are distinct.
        for line in [*by_id.values(), landmarks]:
            for x, y in line:
                self.assertTrue(west < x < east and south < y < north)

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
