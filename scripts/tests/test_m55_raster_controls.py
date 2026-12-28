"""Exercise both M5.5 raster controls even on runners without GDAL binaries."""
import importlib.util
import json
from pathlib import Path
import unittest
from unittest.mock import patch


PACK = Path(__file__).resolve().parents[2] / "testdata/m5.5"
SPEC = importlib.util.spec_from_file_location("m55_check", PACK / "check.py")
checker = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(checker)


class RasterControls(unittest.TestCase):
    def check(self, void="10.025 50.024999999999999 -9999", nodata=-9999, feet="1113875 6449375 1023"):
        manifest = json.loads((PACK / "manifest.json").read_text())
        with patch.object(checker.subprocess, "check_output", side_effect=[
            void, json.dumps({"bands": [{"noDataValue": nodata}]}), feet
        ]):
            checker.check_study(manifest["cases"]["study-area"], True, manifest["tolerances"])

    def test_raw_void_and_international_feet(self):
        self.check()

    def test_empty_or_extra_cells_are_not_nodata(self):
        for raw in ("", "10.025 50.025 -9999\n10.035 50.025 100"):
            with self.subTest(raw=raw), self.assertRaisesRegex(ValueError, "one XYZ cell"):
                self.check(void=raw)

    def test_nodata_requires_both_stored_value_and_metadata(self):
        for mismatch in ({"nodata": 0}, {"void": "10.025 50.025 0"}):
            with self.subTest(mismatch=mismatch), self.assertRaisesRegex(ValueError, "Nodata sample"):
                self.check(**mismatch)

    def test_right_height_at_wrong_cell_fails(self):
        with self.assertRaisesRegex(ValueError, "cell center"):
            self.check(feet="1114125 6449375 1023")

    def test_wrong_height_fails(self):
        with self.assertRaisesRegex(ValueError, "International-foot height"):
            self.check(feet="1113875 6449375 0")
