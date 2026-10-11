"""Failure-path coverage for the optional build cache (no large fixture needed)."""
import fcntl
import importlib.util
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location(
    "worktree_cache", Path(__file__).parents[1] / "worktree-cache.py"
)
cache = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(cache)


class CacheTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source, self.target = self.root / "source", self.root / "target"
        self.source.mkdir()
        self.target.mkdir()
        self.cache = patch.object(cache, "CACHE", self.root / "cache")
        self.cache.start()
        self.addCleanup(self.cache.stop)
        self.clone = patch.object(cache, "clone", self.copy)
        self.clone.start()
        self.addCleanup(self.clone.stop)
        self.invalidate = patch.object(cache, "invalidate_local_artifacts")
        self.invalidation = self.invalidate.start()
        self.addCleanup(self.invalidate.stop)

    @staticmethod
    def copy(source, destination):
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(source, destination)

    def write_source(self, text="warm"):
        path = self.source / "engine/target/debug/artifact"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def test_missing_snapshot_leaves_destination_cold(self):
        cache.seed(self.target)
        self.assertFalse((self.target / "engine/target").exists())

    def test_snapshot_is_independent_and_existing_target_is_kept(self):
        self.write_source()
        cache.publish(self.source)
        self.write_source("new source build")
        cache.seed(self.target)
        artifact = self.target / "engine/target/debug/artifact"
        self.invalidation.assert_called_once()
        self.assertEqual(artifact.read_text(), "warm")
        artifact.write_text("worker build")
        cache.seed(self.target)
        self.assertEqual(artifact.read_text(), "worker build")
        self.assertEqual((cache.CACHE / "current/engine/target/debug/artifact").read_text(), "warm")

    def test_failed_clone_removes_partial_target(self):
        self.write_source()
        cache.publish(self.source)

        def fail(source, destination):
            destination.mkdir()
            (destination / "partial").write_text("incomplete")
            raise OSError("simulated clone failure")

        with patch.object(cache, "clone", fail), self.assertRaises(OSError):
            cache.seed(self.target)
        self.assertFalse((self.target / "engine/target").exists())
        self.assertEqual(list((self.target / "engine").iterdir()), [])

    def test_failed_invalidation_never_publishes_a_stale_target(self):
        self.write_source()
        cache.publish(self.source)
        self.invalidation.side_effect = OSError("could not invalidate local crates")
        with self.assertRaises(OSError):
            cache.seed(self.target)
        self.assertFalse((self.target / "engine/target").exists())
        self.assertEqual(list((self.target / "engine").iterdir()), [])

    def test_running_cargo_retains_previous_snapshot(self):
        self.write_source()
        cache.publish(self.source)
        self.write_source("in progress")
        with (self.source / "engine/target/debug/.cargo-lock").open("a") as handle:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with self.assertRaises(BlockingIOError):
                cache.publish(self.source)
        self.assertEqual((cache.CACHE / "current/engine/target/debug/artifact").read_text(), "warm")


if __name__ == "__main__":
    unittest.main()
