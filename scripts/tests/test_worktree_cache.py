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

    def test_seed_caps_cargo_jobs_for_the_worktree(self):
        with patch.object(cache, "CARGO_JOBS", "6"):
            cache.seed(self.target)
        config = self.target / ".cargo/config.toml"
        self.assertIn("[build]\njobs = 6\n", config.read_text())
        config.write_text("[build]\njobs = 2\n")
        with patch.object(cache, "CARGO_JOBS", "6"):
            cache.seed(self.target)
        self.assertEqual(config.read_text(), "[build]\njobs = 2\n")
        with patch.object(cache, "CARGO_JOBS", "all"):
            cache.seed(self.root / "other")
        self.assertFalse((self.root / "other/.cargo").exists())

    def test_missing_snapshot_leaves_destination_cold(self):
        cache.seed(self.target)
        self.assertFalse((self.target / "engine/target").exists())

    def test_snapshot_is_independent_and_existing_target_is_kept(self):
        self.write_source()
        cache.publish(self.source)
        self.write_source("new source build")
        cache.seed(self.target)
        artifact = self.target / "engine/target/debug/artifact"
        # Once at publish (pruning the staged snapshot), once at seed.
        self.assertEqual(self.invalidation.call_count, 2)
        self.assertEqual(artifact.read_text(), "warm")
        artifact.write_text("worker build")
        cache.seed(self.target)
        self.assertEqual(artifact.read_text(), "worker build")
        self.assertEqual((cache.CACHE / "current/engine/target/debug/artifact").read_text(), "warm")

    def test_publish_prunes_the_staged_engine_target_only(self):
        self.write_source()
        (self.source / "app/build").mkdir(parents=True)
        cache.publish(self.source)
        self.invalidation.assert_called_once()
        checkout, staged = self.invalidation.call_args.args
        self.assertEqual(checkout, self.source)
        self.assertTrue(str(staged).endswith("engine/target"))
        self.assertNotIn(str(self.source), str(staged))
        self.assertTrue((cache.CACHE / "current/app/build").is_dir())

    def test_failed_publish_pruning_retains_previous_snapshot(self):
        self.write_source()
        cache.publish(self.source)
        self.write_source("newer")
        self.invalidation.side_effect = OSError("cargo clean failed")
        with self.assertRaises(OSError):
            cache.publish(self.source)
        self.assertEqual((cache.CACHE / "current/engine/target/debug/artifact").read_text(), "warm")
        self.assertEqual([p.name for p in cache.CACHE.iterdir() if p.is_dir()], ["current"])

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

    def test_invalidation_cleans_every_profile(self):
        self.invalidate.stop()
        self.addCleanup(self.invalidate.start)
        calls = []
        with patch.object(cache.subprocess, "run", side_effect=lambda cmd, **kw: calls.append(cmd)):
            cache.invalidate_local_artifacts(self.source, self.target / "engine/target")
        workspace = [c for c in calls if "--workspace" in c]
        skia = [c for c in calls if "skia-bindings" in c]
        self.assertEqual(len(workspace), len(cache.PROFILES))
        self.assertEqual(len(skia), len(cache.PROFILES))
        self.assertTrue(any("--release" in c for c in workspace))
        self.assertTrue(any("--release" not in c for c in workspace))
        self.assertTrue(any("--release" in c for c in skia))
        for command in calls:
            self.assertEqual(command[:2], ["cargo", "clean"])
            self.assertIn(str(self.target / "engine/target"), command)


if __name__ == "__main__":
    unittest.main()
