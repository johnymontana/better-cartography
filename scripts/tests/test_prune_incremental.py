"""prune-incremental keeps the newest N per crate and never touches deps."""
import importlib.util
import os
from pathlib import Path
import tempfile
import time
import unittest

SPEC = importlib.util.spec_from_file_location("prune_incremental", Path(__file__).parents[1] / "prune-incremental.py")
prune = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(prune)


class PruneTests(unittest.TestCase):
    def test_keeps_newest_per_crate_and_leaves_deps(self):
        with tempfile.TemporaryDirectory() as temp:
            target = Path(temp)
            inc = target / "debug/incremental"
            inc.mkdir(parents=True)
            (target / "debug/deps").mkdir()
            (target / "debug/deps/libx.rlib").write_text("keep")
            now = time.time()
            for i in range(5):
                d = inc / f"carto_session-{i}"
                d.mkdir()
                os.utime(d, (now - i, now - i))
            (inc / "carto_data-0").mkdir()
            removed = prune.prune(target, keep=3)
            kept = sorted(p.name for p in inc.iterdir())
            self.assertEqual(kept, ["carto_data-0", "carto_session-0", "carto_session-1", "carto_session-2"])
            self.assertEqual(len(removed), 2)
            self.assertTrue((target / "debug/deps/libx.rlib").exists())

    def test_missing_target_is_a_noop(self):
        self.assertEqual(prune.prune(Path("/nonexistent/target"), keep=3), [])


if __name__ == "__main__":
    unittest.main()
