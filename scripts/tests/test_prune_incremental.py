"""The prune keeps the newest N incremental directories, artifact sets per crate and executables per name."""
import importlib.util
import os
from pathlib import Path
import tempfile
import time
import unittest
import unittest.mock

SPEC = importlib.util.spec_from_file_location(
    "prune_incremental", Path(__file__).parents[1] / "prune-incremental.py"
)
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

    def test_workspace_artifact_sets_are_pruned_and_external_deps_kept(self):
        with tempfile.TemporaryDirectory() as temp:
            deps = Path(temp) / "debug/deps"
            deps.mkdir(parents=True)
            now = time.time()
            for i, h in enumerate(["a" * 16, "b" * 16, "c" * 16]):
                for name in (f"libcarto_session-{h}.rlib", f"carto_session-{h}", f"carto_session-{h}.d", f"carto_session-{h}.carto_session.0.rcgu.o"):
                    p = deps / name
                    p.write_text("x")
                    os.utime(p, (now - i, now - i))
            (deps / "libserde-0123456789abcdef.rlib").write_text("external")
            removed = prune.prune(Path(temp), keep=2)
            names = sorted(p.name for p in deps.iterdir())
            self.assertNotIn(f"libcarto_session-{'c' * 16}.rlib", names)
            self.assertIn(f"libcarto_session-{'a' * 16}.rlib", names)
            self.assertIn("libserde-0123456789abcdef.rlib", names)
            self.assertEqual(len(removed), 4)

    def test_a_file_that_vanishes_during_the_prune_does_not_abort_it(self):
        with tempfile.TemporaryDirectory() as temp:
            deps = Path(temp) / "debug/deps"
            deps.mkdir(parents=True)
            now = time.time()
            for i, h in enumerate(["a" * 16, "b" * 16]):
                p = deps / f"libcarto_session-{h}.rlib"
                p.write_text("x")
                os.utime(p, (now - i, now - i))
            vanished = deps / f"libcarto_session-{'c' * 16}.rlib"
            vanished.write_text("x")
            real_stat = Path.stat

            def flaky_stat(self, *args, **kwargs):
                if self == vanished:
                    raise FileNotFoundError(self)
                return real_stat(self, *args, **kwargs)

            with unittest.mock.patch.object(Path, "stat", flaky_stat):
                removed = prune.prune(Path(temp), keep=1)
            self.assertIn(vanished.name, [p.name for p in removed])
            self.assertTrue((deps / f"libcarto_session-{'a' * 16}.rlib").exists())

    def test_example_binaries_are_pruned_per_name_too(self):
        with tempfile.TemporaryDirectory() as temp:
            examples = Path(temp) / "debug/examples"
            examples.mkdir(parents=True)
            old = self.executable_set(examples, "schemas", "a" * 16, age=7200)
            new = self.executable_set(examples, "schemas", "b" * 16, age=10)
            prune.prune(Path(temp), keep=1)
            for p in old:
                self.assertFalse(p.exists(), p)
            for p in new:
                self.assertTrue(p.exists(), p)

    def test_missing_target_is_a_noop(self):
        self.assertEqual(prune.prune(Path("/nonexistent/target"), keep=3), [])

    def executable_set(self, deps, name, digest, age):
        """An integration-test binary with the companions Cargo keeps beside it."""
        binary = deps / f"{name}-{digest}"
        binary.write_bytes(b"\x00")
        binary.chmod(0o755)
        companions = [deps / f"{name}-{digest}.d", deps / f"{name}-{digest}.{name}.a1b2c3-cgu.0.rcgu.o"]
        for c in companions:
            c.write_text("")
        dsym = deps / f"{name}-{digest}.dSYM"
        dsym.mkdir()
        (dsym / "Contents").write_text("")
        when = time.time() - age
        for p in (binary, dsym, *companions):
            os.utime(p, (when, when))
        return [binary, dsym, *companions]

    def test_keeps_the_newest_executable_per_name_with_its_companions(self):
        with tempfile.TemporaryDirectory() as temp:
            deps = Path(temp) / "debug/deps"
            deps.mkdir(parents=True)
            old = self.executable_set(deps, "tetons_map", "a" * 16, age=7200)
            new = self.executable_set(deps, "tetons_map", "b" * 16, age=10)
            other = self.executable_set(deps, "map_export", "c" * 16, age=3600)
            rlib = deps / "libduckdb-1111111111111111.rlib"
            rlib.write_bytes(b"\x00")
            orphan = deps / f"gone-{'d' * 16}.d"   # its executable was deleted elsewhere: left alone
            orphan.write_text("")
            removed = prune.prune(Path(temp), keep=1)
            for p in old:
                self.assertFalse(p.exists(), p)
            for p in new + other:
                self.assertTrue(p.exists(), p)
            self.assertTrue(rlib.exists())
            self.assertTrue(orphan.exists())
            self.assertEqual(sorted(p.name for p in removed), sorted(p.name for p in old))

    def test_crate_unit_test_binaries_stay_under_the_crate_rule(self):
        with tempfile.TemporaryDirectory() as temp:
            deps = Path(temp) / "debug/deps"
            deps.mkdir(parents=True)
            binary = deps / f"carto_core-{'a' * 16}"
            binary.write_bytes(b"\x00")
            binary.chmod(0o755)
            self.assertEqual(prune.executable_sets(deps), {})


if __name__ == "__main__":
    unittest.main()
