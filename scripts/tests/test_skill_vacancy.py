"""Independent arithmetic for the native vacancy-map evidence (#1136)."""
import bisect
import csv
from decimal import Decimal
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
CASE = ROOT / "evals/skills/data/vacancy"


def table(name):
    rows = {}
    with (CASE / name).open(newline="", encoding="utf8") as source:
        for row in csv.DictReader(source):
            key = row["district_id"]
            if key in rows:
                raise ValueError(f"duplicate district {key}")
            rows[key] = int(row["vacant"]), int(row["units"])
    return rows


class VacancyMap(unittest.TestCase):
    def test_duplicate_and_corrected_key_set(self):
        with self.assertRaisesRegex(ValueError, "duplicate district 002"):
            table("duplicates.csv")
        polygons = json.loads((CASE / "districts.geojson").read_text())["features"]
        ids = [feature["properties"]["district_id"] for feature in polygons]
        self.assertEqual(ids, ["001", "002", "003", "004", "A05", "006"])
        self.assertEqual(set(table("vacancy.csv")), set(ids) - {"006"})
        for i, feature in enumerate(polygons):
            left, bottom = i % 3, 1 - i // 3
            ring = [[left, bottom], [left + 1, bottom], [left + 1, bottom + 1],
                    [left, bottom + 1], [left, bottom]]
            self.assertEqual(feature["geometry"], {"type": "Polygon", "coordinates": [ring]})

    def test_decimal_oracle_and_wrong_measure(self):
        expected = json.loads((CASE / "expected.json").read_text(), parse_float=Decimal)
        palette = json.loads((ROOT / "engine/crates/carto-core/assets/ramps.json").read_text())
        colors = next(p["stops"] for p in palette if p["name"] == "Tidewater")[::2]
        self.assertEqual(expected["units"], "ratio")
        self.assertEqual(expected["breaks"], [Decimal("0.10"), Decimal("0.20")])
        self.assertEqual(expected["pixels"], [1200, 800])
        observations = table("vacancy.csv")
        counts = [0, 0, 0]
        wrong = []
        self.assertEqual(len(expected["districts"]), 6)
        for i, district in enumerate(expected["districts"]):
            key = district["id"]
            num, den = observations.get(key, (None, None))
            self.assertEqual((district["vacant"], district["units"]), (num, den))
            if den is None:
                rate, color = "missing", "#dddddd"
            elif den == 0:
                rate, color = "invalid", "#b14e3c"
            else:
                rate = Decimal(num) / Decimal(den)
                index = bisect.bisect_right(expected["breaks"], rate)
                color = colors[index]
                counts[index] += 1
            self.assertEqual((district["rate"], district["color"]), (rate, color))
            self.assertEqual(district["pixel"], [200 + i % 3 * 400, 200 + i // 3 * 400])
            raw_color = colors[bisect.bisect_right(expected["breaks"], num)] if num is not None else "#dddddd"
            if raw_color != color:
                wrong.append(key)
        self.assertEqual(counts, expected["counts"])
        self.assertEqual(wrong, ["002", "004", "A05"])


if __name__ == "__main__":
    unittest.main()
