#!/usr/bin/env python3
"""Verify the fixture pack offline. No production cartography code is invoked."""

import argparse
import csv
import hashlib
import io
import json
import math
import re
import subprocess
from collections import Counter
from pathlib import Path
from xml.etree import ElementTree

PACK = Path(__file__).resolve().parent
ROOT = PACK.parents[1]


def require(condition, problem):
    if not condition:
        raise ValueError(problem)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def records(name):
    with (PACK / name).open(encoding="utf-8", newline="") as file:
        return list(csv.DictReader(file))


def features(name):
    return json.loads((ROOT / "testdata/tetons" / name).read_text())["features"]


def check_registry(manifest):
    files = manifest["inputs"]
    for name, info in files.items():
        data = (ROOT / name).read_bytes()
        require(len(data) == info["bytes"] and digest(data) == info["sha256"], name)
        require(info["source"] in manifest["sources"], f"Missing rights for {name}")
    used = {path for case in manifest["cases"].values() for path in case["inputs"]}
    require(used == set(files), "Case inputs and hash records differ")

    matrix = json.loads((ROOT / "docs/m5.5-requirements.json").read_text())
    require((ROOT / matrix["fixture_manifest"]).resolve() == PACK / "manifest.json",
            "Requirement matrix links to the wrong fixture manifest")
    rows = matrix["requirements"]
    require(len({r["id"] for r in rows}) == len(rows), "Duplicate requirement ID")
    owners = [r["owner"] for r in rows]
    require(sorted(owners) == list(range(430, 459)), "Missing or duplicate authoritative owner")
    for row in rows:
        owner = row["owner"]
        require(row["fixture_ids"] and set(row["fixture_ids"]) <= manifest["cases"].keys(),
                f"Missing fixture for #{owner}")
        require(all((ROOT / p).is_file() for p in row["evidence"]["source_paths"]),
                f"Missing source evidence file for #{owner}")
        require(owner not in row["depends_on"], f"Self dependency on #{owner}")


def check_editorial(case):
    expected = case["expected"]
    ids = [row["properties"]["gnis_id"] for row in features("towns.geojson")]
    data = records("editorial.csv")
    counts = Counter(row["gnis_id"] for row in data)
    require(len(data) == expected["right_rows"] and len(ids) == expected["left_features"],
            "Editorial row counts")
    require(sorted(k for k, count in counts.items() if count > 1) ==
            expected["duplicate_right_keys"], "Duplicate join keys")
    require(sorted(set(counts) - set(ids)) == expected["right_only_keys"], "Right-only keys")
    require(len(set(ids) - set(counts)) == expected["left_without_match"], "Left-only keys")
    require([r["gnis_id"] for r in data if not r["numerator"]] ==
            expected["null_numerator"], "Unknown numerator")
    require([r["gnis_id"] for r in data if r["denominator"] == "0"] ==
            expected["zero_denominator"], "Zero denominator")
    valid = [r for r in data if r["gnis_id"] in ids and counts[r["gnis_id"]] == 1
             and r["numerator"] and float(r["denominator"]) != 0]
    rates = {r["gnis_id"]: float(r["numerator"]) / float(r["denominator"]) for r in valid}
    require(rates == expected["classified_rates"], "Joined rates")
    bins = Counter(sum(rate >= b for b in expected["breaks"]) for rate in rates.values())
    require([bins[i] for i in range(3)] == expected["class_counts"], "Threshold equality")
    radii = [6 * math.sqrt(int(r["numerator"]) / 4) for r in valid]
    require(radii == expected["proportional_radius_pt_for_values_0_2_4"], "Proportional radii")
    lakes = [f["properties"] for f in features("lakes.geojson")]
    require(len(lakes) == expected["lake_count"], "NHD lake count")
    require(sorted(x["gnis_id"] for x in lakes if x["areasqkm"] > 4) ==
            expected["lake_ids_over_4_km2"], "Real lake classification")


def check_trail(case, tolerance):
    expected = case["expected"]
    root = ElementTree.parse(PACK / "visitor.gpx").getroot()
    segments = [s.findall("{*}trkpt") for s in root.findall(".//{*}trkseg")]
    require([len(s) for s in segments] == expected["segments"], "GPX segment boundaries")
    require(len(root.findall("{*}wpt")) == expected["waypoints"], "Waypoint count")
    length, ascent, descent = 0.0, 0.0, 0.0
    missing = []
    for i, segment in enumerate(segments):
        for j, p in enumerate(segment):
            require(float(p.attrib["lat"]) == 0.0, "Equatorial oracle requires latitude zero")
            elevation = p.findtext("{*}ele")
            if elevation is None:
                missing.append([i, j])
            if j == 0:
                continue
            prev = segment[j - 1]
            arc = abs(float(p.attrib["lon"]) - float(prev.attrib["lon"]))
            length += math.radians(arc) * 6378137
            previous_elevation = prev.findtext("{*}ele")
            if elevation is not None and previous_elevation is not None:
                delta = float(elevation) - float(previous_elevation)
                ascent += max(0, delta)
                descent += max(0, -delta)
    require(abs(length - expected["horizontal_length_m"]) <= tolerance["ellipsoidal_length_m_abs"],
            "Track length, excluding the break")
    require((ascent, descent, missing) ==
            (expected["known_ascent_m"], expected["known_descent_m"], expected["unknown_height_indices"]),
            "Profile elevation and missing samples")
    require(expected["complete_vertical_profile"] == (not missing), "Profile completeness")
    require([r["FEATURE_ID"] for r in records("glacier-trail-names.csv")] ==
            expected["trail_name_ids"], "GNIS trail-name identifiers")
    require(len(features("rivers.geojson")) == expected["river_features"], "NHD river count")


def polygons(name):
    # These fixture WKT rings contain integer Cartesian coordinates only.
    def ring(text):
        match = re.fullmatch(r"POLYGON \(\(([-0-9 ,]+)\)\)", text)
        require(match is not None, "Expected a single polygon ring")
        points = [tuple(map(int, point.split())) for point in match[1].split(",")]
        require(points[0] == points[-1] and all(len(p) == 2 for p in points), "Unclosed 2D ring")
        return points
    return {r["area_id"]: ring(r["WKT"]) for r in records(name)}


def area(points):
    return abs(sum(x * ny - nx * y for (x, y), (nx, ny) in zip(points, points[1:]))) / 2


def check_study(case, gdal, tolerance):
    expected = case["expected"]
    zones = polygons("study-areas.csv")
    require({k: area(ring) for k, ring in zones.items()} == expected["area_m2"], "Zone areas")
    boxes = []
    for ring in zones.values():
        xs, ys = zip(*ring)
        require(len(set(xs)) == len(set(ys)) == 2, "Expected axis-aligned rectangles")
        boxes.append((min(xs), min(ys), max(xs), max(ys)))
    a, b = boxes
    overlap = (min(a[2], b[2]) - max(a[0], b[0])) * (min(a[3], b[3]) - max(a[1], b[1]))
    require(overlap == expected["intersection_m2"], "Rectangle intersection")
    require(sum(expected["area_m2"].values()) - overlap == expected["union_m2"], "Dissolved area")
    require(area(zones["A"]) - overlap == expected["difference_A_minus_B_m2"], "Difference")
    covers, contains = [], []
    for row in records("study-points.csv"):
        x, y = float(row["x_m"]), float(row["y_m"])
        if a[0] <= x <= a[2] and a[1] <= y <= a[3]:
            covers.append(row["point_id"])
        if a[0] < x < a[2] and a[1] < y < a[3]:
            contains.append(row["point_id"])
        if row["point_id"] == "tie":
            distances = {key: math.hypot(x - (box[0] + box[2]) / 2, y - (box[1] + box[3]) / 2)
                         for key, box in zip(zones, boxes)}
            ties = sorted(k for k, d in distances.items() if d == min(distances.values()))
            require(ties == expected["nearest_centroid_to_tie"] and ties[0] == expected["chosen_tie"]
                    and min(distances.values()) == expected["tie_distance_m"], "Centroid ties")
    require((covers, contains) == (expected["covers_A"], expected["contains_A"]), "Boundary policy")

    # The application, CLI and registry all use these EPSG:3857 copies.
    # Check coordinates against the original CSV and count pairs by hand.
    points = json.loads((PACK / "join-points.geojson").read_text())
    areas = json.loads((PACK / "join-zones.geojson").read_text())
    for source in (points, areas):
        require(source["crs"]["properties"]["name"] == "EPSG:3857", "Join coordinate units")
    xy = {f["properties"]["point_id"]: f["geometry"]["coordinates"] for f in points["features"]}
    require(xy == {r["point_id"]: [float(r["x_m"]), float(r["y_m"])]
                   for r in records("study-points.csv")}, "Join point positions")
    rings = {f["properties"]["area_id"]: f["geometry"]["coordinates"][0] for f in areas["features"]}
    require(rings == {k: [list(x) for x in ring] for k, ring in zones.items()}, "Join zone shapes")
    values = {f["properties"]["area_id"]: f["properties"]["value"] for f in areas["features"]}
    require(values == {"A": 12, "B": None}, "Joined quantities")
    hits = Counter()
    nulls = within = 0
    for key, (x, y) in xy.items():
        for zone, (west, south, east, north) in zip(zones, boxes):
            if west <= x <= east and south <= y <= north:
                hits[key] += 1
                nulls += values[zone] is None
                within += west < x < east and south < y < north
    require(expected["spatial_join"] == {
        "pairs": sum(hits.values()), "matched": len(hits), "multiple": sum(n > 1 for n in hits.values()),
        "unmatched": len(xy) - len(hits), "excluded_nulls": nulls, "within_pairs": within
    }, "Location join multiplicity")

    if gdal:
        for sample in expected["raster_samples"]:
            path = str(ROOT / sample["path"])
            # gdallocationinfo can suppress nodata pixels. Read the raw cell and
            # independently check the pixel center against the frozen map location.
            col, row = sample["pixel_col_row"]
            fields = subprocess.check_output(
                ["gdal_translate", "-q", "-of", "XYZ", "-b", "1", "-epo", "-srcwin",
                 str(col), str(row), "1", "1", path, "/vsistdout/"], text=True
            ).split()
            require(len(fields) == 3, f"Expected one XYZ cell in {path}")
            x, y, value = map(float, fields)
            require(math.isclose(x, sample["xy"][0], rel_tol=0, abs_tol=1e-9) and
                    math.isclose(y, sample["xy"][1], rel_tol=0, abs_tol=1e-9),
                    f"Unexpected raster cell center in {path}")
            if sample["height_m"] is None:
                band = json.loads(subprocess.check_output(["gdalinfo", "-json", path]))["bands"][0]
                require(value == band["noDataValue"] == sample["source_nodata"], "Nodata sample")
            else:
                require(value == sample["source_ft"] and
                        abs(value * 0.3048 - sample["height_m"]) <= tolerance["height_m_abs"],
                        "International-foot height")


def check_shared(case):
    expected = case["expected"]
    zones = polygons("shared-seam.csv")
    west = [list(p) for p in zones["west"] if 0 < p[0] < 20]
    east = [list(p) for p in zones["east"][1:] if 0 < p[0] < 20]
    require(west == expected["shared_edge_detailed"] == east[::-1], "Shared edge order")
    chord = [west[0], west[-1]]
    require(chord == expected["shared_edge_overview"], "Simplified endpoints")
    require(chord[0][0] == chord[1][0] and max(abs(p[0] - chord[0][0]) for p in west)
            == expected["max_chord_offset_m"], "Simplification offset")
    areas = {k: area(ring) for k, ring in zones.items()}
    require(areas == expected["areas_each_scale_m2"] and sum(areas.values()) ==
            expected["union_m2"], "Shared coverage")
    snake = [f["properties"] for f in features("rivers.geojson") if f["properties"]["name"] == "Snake River"]
    require(sorted(f["huc8"] for f in snake) == ["17040101", "17040103"], "NHD watershed rows")


def check_faults(case):
    expected = case["expected"]
    try:
        json.loads((PACK / "truncated.geojson").read_text())
    except json.JSONDecodeError:
        pass
    else:
        raise ValueError("Truncation fixture lost its fault")
    old = {r["key"]: r for r in records("refresh-before.csv")}
    new = {r["key"]: r for r in records("refresh-after.csv")}
    refresh = expected["refresh"]
    require(sorted(new.keys() - old.keys()) == refresh["added"] and
            sorted(old.keys() - new.keys()) == refresh["removed"], "Source key reconciliation")
    edit = refresh["manual_edit"]
    conflicts = [[edit["key"], field] for field, value in edit.items() if field != "key"
                 and old[edit["key"]][field] != new[edit["key"]][field] != value]
    require(conflicts == refresh["conflicting_fields"], "Refresh conflict")
    require(all(int(new[k]["count"]) == v for k, v in refresh["updated_count"].items()), "New counts")
    require(all((ROOT / p).is_file() for p in expected["seed_destination"].values()), "Export seed")


def check_gnis_source(manifest, path):
    spec = manifest["sources"]["gnis-montana-2021"]
    require(path.stat().st_size == spec["bytes"] and digest(path.read_bytes()) == spec["sha256"],
            "GNIS archive differs from pinned publisher bytes")
    stored = records("glacier-trail-names.csv")
    keys = {row["FEATURE_ID"] for row in stored}
    with path.open(encoding="utf-8-sig", newline="") as source:
        selected = [r for r in csv.DictReader(source, delimiter="|") if r["FEATURE_ID"] in keys]
    text = io.StringIO(newline="")
    writer = csv.DictWriter(text, fieldnames=stored[0].keys(), extrasaction="ignore", lineterminator="\n")
    writer.writeheader()
    writer.writerows(selected)
    require(text.getvalue().encode() == (PACK / "glacier-trail-names.csv").read_bytes(),
            "Committed rows differ from the original Montana GNIS file")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gnis-source", type=Path, help="also reproduce trail names from the pinned local file")
    parser.add_argument("--gdal", action="store_true", help="also sample the actual TIFFs using GDAL")
    options = parser.parse_args()
    manifest = json.loads((PACK / "manifest.json").read_text())
    cases = manifest["cases"]
    check_registry(manifest)
    check_editorial(cases["editorial"])
    check_trail(cases["trail-visitor"], manifest["tolerances"])
    check_study(cases["study-area"], options.gdal, manifest["tolerances"])
    check_shared(cases["multiscale"])
    check_faults(cases["faults"])
    if options.gnis_source:
        check_gnis_source(manifest, options.gnis_source)
    print(f"Verified {len(manifest['inputs'])} input hashes, five fixture cases and matrix references.")
    if options.gdal:
        print("GDAL verified both raster controls.")
    if options.gnis_source:
        print("GNIS original reproduced the committed three trail-name rows.")


if __name__ == "__main__":
    main()
