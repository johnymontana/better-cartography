"""Offline tests of testdata/fetch.sh's pinned, checksum-verified Natural Earth fetch (#546).

The fetches here are served from a temporary directory through file:// URLs with a temporary
checksum record (the NATURAL_EARTH_BASE / NATURAL_EARTH_SUMS / NATURAL_EARTH_DIR overrides),
so no test touches the network or testdata/natural-earth.
"""
import filecmp
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
FETCH = ROOT / "testdata/fetch.sh"
RECORD = ROOT / "testdata/natural-earth.sha256"
SMALL = [
    "ne_110m_admin_0_countries",
    "ne_110m_populated_places",
    "ne_110m_rivers_lake_centerlines",
    "ne_110m_lakes",
]
LARGE = [
    "ne_10m_admin_0_countries",
    "ne_10m_rivers_lake_centerlines",
    "ne_10m_populated_places",
]
LINE = re.compile(r"^([0-9a-f]{64})  (\S+\.geojson)$")


def record_lines(path=RECORD):
    return path.read_text().splitlines()


def committed_record():
    out = {}
    for line in record_lines():
        match = LINE.match(line)
        assert match, f"malformed record line: {line!r}"
        out[match.group(2)] = match.group(1)
    return out


class CommittedPin(unittest.TestCase):
    def test_record_names_and_order(self):
        names = []
        for line in record_lines():
            match = LINE.match(line)
            self.assertIsNotNone(match, f"not shasum -c format: {line!r}")
            names.append(match.group(2))
        original = [f"{n}.geojson" for n in SMALL + LARGE]
        self.assertEqual(names[:len(original)], original)
        self.assertEqual(names[len(original):], sorted(set(names) - set(original)))
        bundle = ROOT / "engine/crates/carto-catalog/assets/descriptors.json"
        pins = {d["product"] + ".geojson": d["pinned_assets"][0]["sha256"]
                for d in json.loads(bundle.read_text())["descriptors"]
                if d["provider_id"] == "natural-earth" and d["source_location"].endswith(".geojson")}
        self.assertEqual(committed_record(), pins)
        sample = ROOT / "testdata/natural-earth-examples/ne_110m_rivers_lake_centerlines.geojson"
        self.assertEqual(hashlib.sha256(sample.read_bytes()).hexdigest(), pins[sample.name])

    def test_eval_inputs_match_the_record(self):
        record = committed_record()
        task = (ROOT / "evals/tasks/001-import-and-style.yaml").read_text()
        match = re.search(
            r"path: testdata/natural-earth/ne_110m_admin_0_countries\.geojson\s*\n"
            r"\s*sha256:\s*\"?([0-9a-f]{64})\"?",
            task,
        )
        self.assertIsNotNone(match, "001 no longer pins ne_110m_admin_0_countries")
        self.assertEqual(match.group(1), record["ne_110m_admin_0_countries.geojson"])
        # Every task that reads a Natural Earth file pins the record's bytes.
        pair = re.compile(
            r"path: testdata/natural-earth/(\S+\.geojson)\s*\n\s*sha256:\s*\"?([0-9a-f]{64})\"?"
        )
        for path in sorted((ROOT / "evals/tasks").glob("*.yaml")):
            for name, sha in pair.findall(path.read_text()):
                self.assertIn(name, record, f"{path.name} reads {name}, absent from the record")
                self.assertEqual(sha, record[name], f"{path.name}: {name}")

    def test_script_pins_a_commit(self):
        script = FETCH.read_text()
        rev = re.search(r"^REV=([0-9a-f]{40})$", script, re.M)
        self.assertIsNotNone(rev, "fetch.sh must pin REV to a 40-hex commit")
        self.assertIn("natural-earth-vector/$REV/geojson", script)
        self.assertNotIn("/master/", script)


class Fetch(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.served = base / "served"
        self.target = base / "target"
        self.served.mkdir()
        self.sums = base / "record.sha256"
        lines = []
        for name in SMALL + LARGE:
            data = f'{{"type":"FeatureCollection","name":"{name}","features":[]}}\n'.encode()
            (self.served / f"{name}.geojson").write_bytes(data)
            lines.append(f"{hashlib.sha256(data).hexdigest()}  {name}.geojson")
        self.sums.write_text("\n".join(lines) + "\n")

    def tearDown(self):
        self.tmp.cleanup()

    def run_fetch(self, *args):
        env = dict(
            os.environ,
            NATURAL_EARTH_BASE=f"file://{self.served}",
            NATURAL_EARTH_DIR=str(self.target),
            NATURAL_EARTH_SUMS=str(self.sums),
        )
        return subprocess.run(
            [str(FETCH), *args], env=env, capture_output=True, text=True, timeout=60
        )

    def leftovers(self):
        return sorted(p.name for p in self.target.iterdir()) if self.target.exists() else []

    def test_fetch_then_verify_is_byte_identical(self):
        first = self.run_fetch()
        self.assertEqual(first.returncode, 0, first.stderr)
        for name in SMALL:
            self.assertIn(f"fetched {name}\n", first.stdout)
        self.assertIn(f"fixtures in {self.target}", first.stdout)
        self.assertEqual(self.leftovers(), sorted(f"{n}.geojson" for n in SMALL))
        before = {n: (self.target / f"{n}.geojson").stat().st_mtime_ns for n in SMALL}
        second = self.run_fetch()
        self.assertEqual(second.returncode, 0, second.stderr)
        for name in SMALL:
            self.assertIn(f"verified {name}\n", second.stdout)
            self.assertNotIn(f"fetched {name}", second.stdout)
            self.assertTrue(
                filecmp.cmp(self.served / f"{name}.geojson", self.target / f"{name}.geojson",
                            shallow=False)
            )
            self.assertEqual((self.target / f"{name}.geojson").stat().st_mtime_ns, before[name])

    def test_wrong_served_bytes_fail_and_leave_nothing(self):
        (self.served / "ne_110m_lakes.geojson").write_bytes(b"not the pinned bytes\n")
        actual = hashlib.sha256(b"not the pinned bytes\n").hexdigest()
        expected = LINE.match(record_lines(self.sums)[3]).group(1)
        result = self.run_fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn(
            f"testdata/fetch.sh: ne_110m_lakes.geojson downloaded with wrong bytes "
            f"(expected {expected}, actual {actual})",
            result.stderr,
        )
        self.assertIn("no longer serves these bytes", result.stderr)
        self.assertIn("evals/tasks/*.yaml", result.stderr)
        self.assertFalse((self.target / "ne_110m_lakes.geojson").exists())
        self.assertEqual([n for n in self.leftovers() if n.endswith(".part")], [])

    def test_present_stale_file_is_reported_and_untouched(self):
        self.target.mkdir()
        stale = self.target / "ne_110m_admin_0_countries.geojson"
        stale.write_bytes(b"pre-pin bytes\n")
        result = self.run_fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn("ne_110m_admin_0_countries.geojson present but stale (expected ", result.stderr)
        self.assertIn(hashlib.sha256(b"pre-pin bytes\n").hexdigest(), result.stderr)
        self.assertIn(f"delete {stale} and rerun", result.stderr)
        self.assertEqual(stale.read_bytes(), b"pre-pin bytes\n")
        self.assertEqual([n for n in self.leftovers() if n.endswith(".part")], [])

    def test_missing_checksum_refuses_to_download(self):
        self.sums.write_text("\n".join(record_lines(self.sums)[1:]) + "\n")
        result = self.run_fetch()
        self.assertEqual(result.returncode, 1)
        self.assertIn("no checksum for ne_110m_admin_0_countries", result.stderr)
        self.assertEqual(self.leftovers(), [])

    def test_10m_verifies_all_seven(self):
        first = self.run_fetch("--10m")
        self.assertEqual(first.returncode, 0, first.stderr)
        second = self.run_fetch("--10m")
        self.assertEqual(second.returncode, 0, second.stderr)
        for name in SMALL + LARGE:
            self.assertIn(f"fetched {name}\n", first.stdout)
            self.assertIn(f"verified {name}\n", second.stdout)
        self.assertEqual(self.leftovers(), sorted(f"{n}.geojson" for n in SMALL + LARGE))


if __name__ == "__main__":
    unittest.main()
