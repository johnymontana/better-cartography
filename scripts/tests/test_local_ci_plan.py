"""Decisions made by scripts/local-ci.sh: app-job skipping and generated job scripts."""
import importlib.util
from pathlib import Path
import tempfile
import textwrap
import unittest

SPEC = importlib.util.spec_from_file_location(
    "local_ci_plan", Path(__file__).parents[1] / "local_ci_plan.py"
)
plan = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(plan)

CI = textwrap.dedent("""\
    name: CI
    env:
      CARGO_TERM_COLOR: always
    jobs:
      engine:
        steps:
          - name: Native dependencies
            run: brew install gdal pkgconf
          - name: Test
            working-directory: engine
            env:
              CARTO_REQUIRE_GPU: "1"
            run: cargo test --workspace
          - name: Scene regression gate
            if: github.event_name == 'pull_request'
            run: |
              git fetch --depth=1 origin main
              scripts/bench-scene-ab.sh
          - name: Upload
            if: failure()
            run: echo never
      app:
        needs: engine
        steps:
          - name: Build
            working-directory: app
            run: xcodebuild build
    """)


class AppJobNeeded(unittest.TestCase):
    def test_engine_only_and_docs_changes_skip_the_app_job(self):
        self.assertFalse(plan.app_job_needed([
            "engine/crates/carto-session/src/lib.rs", "docs/m3-status.md",
            "scripts/worktree-cache.py", "CHANGELOG.md", "testdata/README.md", ""]))

    def test_app_affecting_paths_need_it(self):
        for path in ["app/Sources/App/main.swift", "app/project.yml",
                     "app/Packages/CartoAgent/Package.swift", "engine/crates/carto-ffi/src/lib.rs",
                     "engine/Cargo.lock", "engine/Cargo.toml", "engine/.cargo/config.toml",
                     "scripts/build-engine.sh", "Makefile", ".github/workflows/ci.yml",
                     "scripts/local-ci.sh", "deps/build.sh", "vendor/skia-bindings/build.rs"]:
            self.assertTrue(plan.app_job_needed(["docs/x.md", path]), path)


class GeneratedSteps(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.ci = Path(self.temp.name) / "ci.yml"
        self.ci.write_text(CI)
        self.out = Path(self.temp.name) / "steps"

    def scripts(self, nextest):
        jobs = plan.generate_steps(self.ci, self.out, nextest=nextest)
        return jobs, {j: (self.out / f"steps-{j}.sh").read_text() for j in jobs}

    def test_one_script_per_job_with_run_steps_only(self):
        jobs, scripts = self.scripts(nextest=False)
        self.assertEqual(jobs, ["engine", "app"])
        engine, app = scripts["engine"], scripts["app"]
        self.assertNotIn("brew install", engine)
        self.assertNotIn("echo never", engine)
        self.assertIn("cargo test --workspace", engine)
        self.assertIn('export CARTO_REQUIRE_GPU="1"', engine)
        self.assertIn('cd "$ROOT/engine"', engine)
        self.assertIn("git fetch origin main", engine)
        self.assertNotIn("--depth", engine)
        self.assertIn('export CARGO_TERM_COLOR="always"', app)
        self.assertIn("xcodebuild build", app)
        self.assertNotIn("cargo test", app)
        self.assertIn("LOCAL CI FAILED at step: engine: Test", engine)

    def test_timing_steps_wait_for_quiet_and_retry_once(self):
        _, scripts = self.scripts(nextest=False)
        engine = scripts["engine"]
        self.assertIn("wait_for_quiet() {", engine)
        self.assertIn('wait_for_quiet "engine: Scene regression gate"', engine)
        self.assertIn("LOCAL CI FAILED at step: engine: Scene regression gate (after retry)", engine)
        self.assertIn("LOCAL CI retried: engine: Scene regression gate", engine)
        self.assertNotIn('wait_for_quiet "engine: Test"', engine)
        self.assertIn("LOCAL CI FAILED at step: engine: Test", engine)
        self.assertNotIn("after retry)\"; exit 1; }\n" + "echo \"::endgroup:: engine: Test", engine)
        self.assertNotIn("wait_for_quiet \"app", scripts["app"])

    def test_nextest_replaces_only_the_workspace_test_step(self):
        _, scripts = self.scripts(nextest=True)
        engine = scripts["engine"]
        self.assertIn("cargo nextest run --workspace --retries 1 && cargo test --doc --workspace", engine)
        self.assertNotIn("\ncargo test --workspace\n", engine)
        self.assertIn("engine: Test (nextest)", engine)
        self.assertIn("scripts/bench-scene-ab.sh", engine)


if __name__ == "__main__":
    unittest.main()
