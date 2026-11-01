"""The prune keeps the newest artifact set per workspace crate and per executable name."""
import importlib.util
import os
from pathlib import Path
import tempfile
import time
import unittest

SPEC = importlib.util.spec_from_file_location(
    "prune_incremental", Path(__file__).parents[1] / "prune-incremental.py"
)
prune = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(prune)


class PruneTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.deps = Path(self.temp.name) / "debug/deps"
        self.deps.mkdir(parents=True)

    def executable(self, name, digest, age):
        path = self.deps / f"{name}-{digest}"
        path.write_bytes(b"\x00")
        path.chmod(0o755)
        (self.deps / f"{name}-{digest}.d").write_text("")
        when = time.time() - age
        for p in (path, self.deps / f"{name}-{digest}.d"):
            os.utime(p, (when, when))
        return path

    def test_keeps_the_newest_executable_per_name_and_leaves_dependencies(self):
        old = self.executable("tetons_map", "a" * 16, age=7200)
        new = self.executable("tetons_map", "b" * 16, age=10)
        other = self.executable("map_export", "c" * 16, age=3600)
        rlib = self.deps / "libduckdb-1111111111111111.rlib"
        rlib.write_bytes(b"\x00")
        removed = prune.prune(Path(self.temp.name), keep=1)
        self.assertFalse(old.exists())
        self.assertFalse((self.deps / f"tetons_map-{'a' * 16}.d").exists())
        self.assertTrue(new.exists())
        self.assertTrue(other.exists())
        self.assertTrue(rlib.exists())
        self.assertEqual(sorted(p.name for p in removed), sorted([old.name, old.name + ".d"]))

    def test_workspace_crate_sets_are_still_pruned_by_crate(self):
        old = self.deps / f"libcarto_core-{'a' * 16}.rlib"; old.write_bytes(b"\x00")
        os.utime(old, (time.time() - 7200,) * 2)
        new = self.deps / f"libcarto_core-{'b' * 16}.rlib"; new.write_bytes(b"\x00")
        prune.prune(Path(self.temp.name), keep=1)
        self.assertFalse(old.exists())
        self.assertTrue(new.exists())


if __name__ == "__main__":
    unittest.main()
