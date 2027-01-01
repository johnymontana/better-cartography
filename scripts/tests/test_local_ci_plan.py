"""Decisions made by scripts/local-ci.sh: app-job skipping and generated job scripts."""
import importlib.util
import json
import os
from pathlib import Path
import selectors
import subprocess
import tempfile
import textwrap
import time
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
          - name: Persistent build directory
            if: runner.environment == 'self-hosted'
            run: ln -s elsewhere engine/target
          - name: Metal toolchain
            if: runner.environment == 'github-hosted'
            run: xcodebuild -downloadComponent MetalToolchain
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


class HostedCiNeeded(unittest.TestCase):
    """Hosted CI ignores documentation paths; the merge queue must agree with ci.yml."""

    def test_documentation_only_changes_need_no_hosted_run(self):
        self.assertFalse(plan.ci_needed([
            "docs/beta-0.5.md", "docs/design/studio.md", "docs/adr/0001-x.md", "changelog.d/1-x.md", "website/src/a.ts",
            "README.md", "AGENTS.md", ".github/workflows/website.yml", ""]))

    def test_anything_tests_can_read_needs_one(self):
        for path in ["skills/relief.md", "evals/smoke/x.yaml", "testdata/README.md",
                     "engine/crates/carto-core/src/lib.rs", "app/project.yml",
                     ".github/workflows/ci.yml", "scripts/merge-queue.sh"]:
            self.assertTrue(plan.ci_needed([path]), path)

    def test_both_workflows_match_the_merge_queue(self):
        ignored = ["docs/**", "changelog.d/**", "website/**", "*.md", ".github/workflows/website.yml"]
        inputs = ["docs/design/studio-routes.md", "docs/m3-status.md",
                  "docs/qa/tetons-fixture/rivers-style.json",
                  "docs/qa/tetons-fixture/terrain-import.json.in"]
        expected = ["**", *["!" + glob for glob in ignored], *inputs]
        for glob in ignored:
            self.assertFalse(plan.ci_needed([glob.replace("**", "x/y").replace("*", "x")]))
        for path in inputs:
            self.assertTrue(plan.ci_needed([path]), path)
            self.assertTrue(plan.app_job_needed([path]), path)
        for file in ("ci.yml", "ci-fast.yml"):
            path = Path(__file__).parents[2] / ".github/workflows" / file
            # Ruby YAML 1.1 reads the unquoted key 'on' as true.
            workflow = json.loads(subprocess.check_output([
                "ruby", "-ryaml", "-rjson", "-e", "puts JSON.generate(YAML.load_file(ARGV[0]))", path]))
            triggers = workflow.get("on", workflow.get("true"))
            for event in ("push", "pull_request"):
                self.assertEqual(triggers[event]["paths"], expected, (file, event))
            self.assertEqual(workflow["permissions"], {"contents": "read"})
            jobs = workflow["jobs"]
            if file == "ci.yml":
                self.assertEqual({job["name"]: job["runs-on"] for job in jobs.values()},
                                 {"Guard (Linux)": "ubuntu-latest", "Engine (Rust)": "xcode-27",
                                  "App (Xcode)": "xcode-27"})
                self.assertEqual(jobs["engine"]["needs"], "guard")
                self.assertEqual(jobs["app"]["needs"], "guard")
                # The App job links several binaries before it can start the Swift
                # tests. Its faster build profile must never reach Engine benchmarks.
                for key, value in {"CARTO_SCENE_AUTHORING": "1",
                                   "CARGO_PROFILE_RELEASE_LTO": "off",
                                   "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16"}.items():
                    self.assertEqual(jobs["app"]["env"][key], value)
                    self.assertNotIn(key, jobs["engine"].get("env", {}))
                    self.assertNotIn(key, workflow.get("env", {}))
                self.assertEqual(set(triggers["pull_request"]["types"]), {"labeled", "synchronize", "closed"})
                self.assertIn("contains(github.event.pull_request.labels.*.name, 'approved')", jobs["guard"]["if"])
                self.assertIn("github.event.label.name == 'approved'", jobs["guard"]["if"])
                self.assertIn("github.event.action != 'closed'", jobs["guard"]["if"])
                mac = "needs.guard.outputs.deferred != 'yes' && needs.guard.outputs.ios_only != 'yes'"
                self.assertEqual(jobs["engine"]["if"], mac)
                self.assertEqual(jobs["app"]["if"], mac + " && needs.guard.outputs.app == 'yes'")
                guard = jobs["guard"]
                self.assertEqual(guard["outputs"]["ios_only"], "${{ steps.changes.outputs.ios_only }}")
                steps = {s.get("name"): s for s in guard["steps"]}
                self.assertIn("steps.changes.outputs.ios_only == 'yes'", steps["iOS-only changes"]["if"])
                self.assertIn("steps.changes.outputs.ios_only != 'yes'", steps["Check Mac queue"]["if"])
                self.assertIn("ios-only --null", steps["Changed paths"]["run"])
                group = workflow["concurrency"]["group"]
                self.assertIn("format('ci-refs/pull/{0}/merge', github.event.number)", group)
                self.assertIn("!github.event.pull_request.merged", group)
                self.assertIn("format('ci-{0}', github.ref)", group)
                self.assertTrue(workflow["concurrency"]["cancel-in-progress"])
                self.assertIn("github.event.label.name != 'approved'", workflow["concurrency"]["group"])
                self.assertIn("github.run_id", workflow["concurrency"]["group"])
            else:
                self.assertEqual(set(triggers["pull_request"]["types"]), {"opened", "reopened", "synchronize"})
                self.assertTrue(all(job["runs-on"] == "ubuntu-latest" and "needs" not in job
                                    for job in jobs.values()))


class IosOnly(unittest.TestCase):
    def test_local_train_keeps_guard_and_skips_only_the_applicable_mac_jobs(self):
        scripts = Path(__file__).parents[1].resolve()
        source = (scripts / "local-ci.sh").read_text()
        decide = source.split("# Which jobs to run.", 1)[1].split("export RUNNER_TEMP", 1)[0]
        select = source.split("run_jobs=()", 1)[1].split("mode_args=(job-mode)", 1)[0]
        body = ('set -euo pipefail\nbase=$(git rev-list --max-parents=0 HEAD)\nmerge=HEAD\n' + decide
                + '\njobs="guard engine app"\nrun_jobs=()\n' + select + '\necho "${run_jobs[*]}"')
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            def git(*args):
                subprocess.run(["git", *args], cwd=root, check=True)
            git("init", "-q", "-b", "main")
            git("-c", "user.name=CI", "-c", "user.email=ci@example.invalid", "commit", "--allow-empty", "-qm", "base")
            for path, expected in [("app/iOS/x.swift", "guard"), ("docs/x.md", "guard"),
                                   ("engine/x.rs", "guard engine"), ("app/x.swift", "guard engine app")]:
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).touch()
                git("add", path)
                env = {**os.environ, "CARTO_LOCAL_CI_FULL": "", "CARTO_LOCAL_CI_NEXTEST": "0",
                       "PLAN_TOOL": str(scripts / "local_ci_plan.py")}
                git("-c", "user.name=CI", "-c", "user.email=ci@example.invalid", "commit", "-qm", path)
                result = subprocess.check_output(["bash", "-c", body], cwd=root, env=env, text=True)
                self.assertEqual(result.strip(), expected, path)

    def test_only_ios_roots_with_optional_ignored_paths(self):
        paths = ["app/iOS/App.swift", "scripts/ios/build.sh", "README.md", "docs/ios-status.md",
                 ".github/workflows/website.yml", "changelog.d/1.md", ""]
        self.assertTrue(plan.ci_needed(paths))
        self.assertTrue(plan.ios_only(paths))
        self.assertFalse(plan.app_job_needed(paths))
        self.assertFalse(plan.ios_only(["docs/only.md", ""]))
        for other in ["app/iOS2/Sources", "scripts/ios-check", "engine/y.rs", "design/ios-v1/README.md",
                      "schemas/capabilities.ipad.json", "app/Packages/PublishedMapKit/source.swift",
                      *plan.DOC_INPUTS]:
            self.assertFalse(plan.ios_only(paths + [other]), other)
        self.assertTrue(plan.app_job_needed(paths + ["app/Sources/App.swift"]))
        self.assertFalse(plan.app_job_needed(paths + ["engine/y.rs"]))

    def test_cli_accepts_newline_and_nul_separated_inventories(self):
        command = ["python3", str(Path(__file__).parents[1] / "local_ci_plan.py")]
        paths = b"app/iOS/x.swift\nchangelog.d/1.md\n"
        self.assertEqual(subprocess.check_output([*command, "ios-only"], input=paths), b"yes\n")
        self.assertEqual(subprocess.check_output([*command, "app-needed"], input=paths), b"no\n")
        self.assertEqual(subprocess.check_output([*command, "ios-only"], input=paths+b"engine/y.rs\n"), b"no\n")
        self.assertEqual(subprocess.check_output([*command, "ios-only", "--null"],
                         input=b"scripts/ios/a\nfile\0docs/d.md\0"), b"yes\n")


class AppJobNeeded(unittest.TestCase):
    def test_corpus_and_oracle_changes_run_the_production_bridge(self):
        for path in ["evals/regressions/fast-feedback/ff01-list.yaml", "evals/golden/001.png",
                     "evals/regressions/fast-feedback/mocks/ff01-list.mock.json",
                     "engine/crates/carto-cli/Cargo.toml", "engine/crates/carto-cli/src/main.rs",
                     "engine/crates/carto-cli/src/eval.rs", "engine/crates/carto-cli/src/eval/runner.rs",
                     "engine/crates/carto-session/Cargo.toml", "engine/crates/carto-session/src/eval.rs",
                     "engine/crates/carto-session/src/eval/assertions.rs",
                     "scripts/test-fast-feedback.py", "scripts/test-headless-runner.py",
                     "scripts/test-headless-assertions.py", "scripts/test-integrity.py", "scripts/skill_catalog.py", "scripts/test-skill-evals.py",
                     "evals/integrity/int04-skill-injection.yaml",
                     "evals/integrity/mocks/skill-fixtures/int04/projection-selection.md",
                     "evals/integrity/data/injected.geojson"]:
            self.assertTrue(plan.app_job_needed([path]), path)

    def test_engine_only_and_docs_changes_skip_the_app_job(self):
        self.assertFalse(plan.app_job_needed([
            "engine/crates/carto-session/src/lib.rs", "docs/m5-status.md",
            "scripts/worktree-cache.py", "CHANGELOG.md", "testdata/README.md", ""]))

    def test_app_affecting_paths_need_it(self):
        for path in ["app/Sources/App/main.swift", "app/project.yml",
                     "app/Packages/CartoAgent/Package.swift", "engine/crates/carto-ffi/src/lib.rs",
                     "engine/Cargo.lock", "engine/Cargo.toml", "engine/.cargo/config.toml",
                     "scripts/build-engine.sh", "Makefile", ".github/workflows/ci.yml",
                     "scripts/local-ci.sh", "deps/build.sh", "vendor/skia-bindings/build.rs",
                     "scripts/model-catalog/bundle.py", "schemas/capabilities.json",
                     "skills/export.md", "scripts/agent-offline/launch.py", "scripts/sandbox/confine.py",
                     "scripts/check-terrain-kernel.py", "testdata/fetch.sh", "testdata/natural-earth.sha256",
                     "testdata/catalog-fixtures/source.json",
                     "scripts/prepare-beta-sample.py", "testdata/tetons/lakes.geojson",
                     "testdata/tetons/sources.json", "testdata/terrain/fetch.py",
                     "engine/crates/carto-session/examples/tetons_map.rs",
                     "engine/crates/carto-session/examples/support/tetons_map.rs",
                     "docs/qa/tetons-fixture/rivers-style.json",
                     "docs/qa/tetons-fixture/terrain-import.json.in"]:
            self.assertTrue(plan.app_job_needed(["docs/x.md", path]), path)


class JobScheduling(unittest.TestCase):
    def test_checkout_changes_serialize_every_source_reader(self):
        for path in ["engine/crates/carto-session/src/lib.rs", "vendor/a file\nwith newline.rs"]:
            self.assertEqual(plan.scheduling_mode(["app/NewView.swift", path], ["engine", "app"]), "serial")

    def test_app_only_changes_keep_concurrency_and_explicit_override_is_retained(self):
        paths = ["app/NewView.swift", "docs/change.md"]
        self.assertEqual(plan.scheduling_mode(paths, ["engine", "app"]), "concurrent")
        self.assertEqual(plan.scheduling_mode(paths, ["engine", "app"], force_serial=True), "serial")
        self.assertEqual(plan.scheduling_mode(paths, ["engine"]), "serial")

    def test_cli_consumes_nul_separated_whole_train_paths(self):
        command = ["python3", str(Path(__file__).parents[1] / "local_ci_plan.py"), "job-mode", "engine", "app"]
        # A checkout-affecting first PR remains relevant even when the last PR is docs-only.
        result = subprocess.check_output(command, input=b"engine/crates/x/with\nnewline.rs\0docs/last-pr.md\0")
        self.assertEqual(result, b"serial\n")
        result = subprocess.check_output(command, input=b"app/NewView.swift\0")
        self.assertEqual(result, b"concurrent\n")

    def test_renamed_out_app_source_still_requires_the_app_job(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, text=True).strip()
            git("init", "-q", "-b", "main")
            git("config", "user.name", "CI fixture")
            git("config", "user.email", "ci-fixture@example.invalid")
            (root / "app").mkdir()
            (root / "app/Old.swift").write_text("existing app source\n")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            (root / "docs").mkdir()
            git("mv", "app/Old.swift", "docs/retired.txt")
            git("commit", "-qm", "move app source out")
            self.assertEqual(git("diff", "--name-only", base, "HEAD"), "docs/retired.txt")
            inventory = subprocess.check_output(["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD"], cwd=root)
            result = subprocess.check_output(["python3", str(Path(__file__).parents[1] / "local_ci_plan.py"),
                                              "app-needed", "--null"], input=inventory)
            self.assertEqual(result, b"yes\n")


class CheckoutSourceReader(unittest.TestCase):
    """Run the real dispatcher with a held source reader and real Git checkout.

    The deliberately concurrent negative control waits until base is checked out
    before releasing the reader. The safe schedule lets the reader finish first.
    Deadlines are independent hang ceilings; event ordering is the assertion.
    """

    def exercise(self, unsafe_control, rename_out=False):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, text=True).strip()
            git("init", "-q", "-b", "main")
            git("config", "user.name", "CI fixture")
            git("config", "user.email", "ci-fixture@example.invalid")
            (root / "engine").mkdir()
            (root / "app").mkdir()
            (root / "engine/value").write_text("base\n")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            if rename_out:
                (root / "docs").mkdir()
                git("mv", "engine/value", "docs/retired.txt")
            else:
                (root / "engine/value").write_text("candidate\n")
            (root / "app/NewView.swift").write_text("candidate source\n")
            git("add", ".")
            git("commit", "-qm", "new engine and app source")
            candidate = git("rev-parse", "HEAD")
            if rename_out:
                self.assertNotIn("engine/", git("diff", "--name-only", base, candidate))
                self.assertEqual(subprocess.run(["git", "diff", "--quiet", base, candidate, "--", "engine", "vendor"], cwd=root).returncode, 1)

            source = (Path(__file__).parents[1] / "local-ci.sh").read_text()
            scheduling = source.split("mode_args=(job-mode)", 1)[1].split('echo "LOCAL CI plan:', 1)[0]
            scheduling = "mode_args=(job-mode)" + scheduling
            dispatch = "status=0\n" + source.split("\nstatus=0\n", 1)[1].split('\nretried=""', 1)[0]
            (root / "steps-app.sh").write_text(textwrap.dedent('''\
                python3 - <<'PY'
                from pathlib import Path
                root = Path.cwd()
                source = root / "app/NewView.swift"
                original = source.read_text()
                print("reader-held", flush=True)
                try:
                    with (root / "release-reader").open("rb") as gate:
                        gate.read(1)
                    assert source.read_text() == original
                    print("reader-finished", flush=True)
                finally:
                    (root / "reader-finished").touch()
                PY
                '''))
            (root / "steps-engine.sh").write_text(textwrap.dedent('''\
                python3 - <<'PY'
                import os, subprocess, time
                from pathlib import Path
                root = Path.cwd()
                def wait(path):
                    deadline = time.monotonic() + 10
                    while not path.exists():
                        if time.monotonic() >= deadline:
                            raise TimeoutError("independent fixture hang ceiling")
                        time.sleep(0.001)
                wait(root / "allow-checkout")
                subprocess.run(["git", "checkout", "--quiet", "--detach", os.environ["FIXTURE_BASE"]], check=True)
                print("checkout-entered-base", flush=True)
                try:
                    wait(root / "reader-finished")
                finally:
                    subprocess.run(["git", "checkout", "--quiet", "--detach", os.environ["FIXTURE_CANDIDATE"]], check=True)
                print("checkout-restored-candidate", flush=True)
                PY
                '''))
            gate = root / "release-reader"
            os.mkfifo(gate)
            gate_fd = os.open(gate, os.O_RDWR)
            self.addCleanup(os.close, gate_fd)
            env = {**os.environ, "PLAN_TOOL": str(Path(__file__).parents[1] / "local_ci_plan.py"),
                   "FIXTURE_BASE": base, "FIXTURE_CANDIDATE": candidate}
            env.pop("CARTO_LOCAL_CI_SERIAL", None)
            # This isolated dispatch fixture has no remote or live PR heads.
            env.pop("CARTO_TRAIN_HEADS", None)
            prefix = 'set -euo pipefail\nbase="$FIXTURE_BASE"\nmerge="$FIXTURE_CANDIDATE"\nrun_jobs=(app engine)\nRUNNER_TEMP="$PWD"\n'
            override = "mode=concurrent\n" if unsafe_control else ""
            process = subprocess.Popen(["bash", "-c", prefix + scheduling + override + dispatch],
                                       cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            self.addCleanup(lambda: process.poll() is None and process.kill())
            observed = bytearray()
            selector = selectors.DefaultSelector()
            self.addCleanup(selector.close)
            selector.register(process.stdout, selectors.EVENT_READ)
            def event(value):
                deadline = time.monotonic() + 15
                while value not in observed:
                    remaining = deadline - time.monotonic()
                    self.assertGreater(remaining, 0, observed.decode(errors="replace"))
                    self.assertTrue(selector.select(remaining), observed.decode(errors="replace"))
                    chunk = os.read(process.stdout.fileno(), 65536)
                    self.assertTrue(chunk, observed.decode(errors="replace"))
                    observed.extend(chunk)
            event(b"reader-held")
            (root / "allow-checkout").touch()
            if unsafe_control:
                event(b"checkout-entered-base")
            os.write(gate_fd, b"1")
            rest, _ = process.communicate(timeout=15)
            observed.extend(rest)
            self.assertEqual(git("rev-parse", "HEAD"), candidate)
            self.assertEqual((root / "app/NewView.swift").read_text(), "candidate source\n")
            text = observed.decode(errors="replace")
            if unsafe_control:
                self.assertNotEqual(process.returncode, 0, text)
                self.assertIn("FileNotFoundError", text)
            else:
                self.assertEqual(process.returncode, 0, text)
                self.assertLess(text.index("reader-finished"), text.index("checkout-entered-base"))

    def test_actual_default_dispatch_finishes_source_reader_before_checkout(self):
        self.exercise(unsafe_control=False)

    def test_concurrent_negative_control_detects_missing_candidate_source(self):
        self.exercise(unsafe_control=True)

    def test_renamed_out_engine_source_still_excludes_checkout_from_reader(self):
        self.exercise(unsafe_control=False, rename_out=True)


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
        self.assertNotIn("ln -s elsewhere", engine)
        self.assertNotIn("downloadComponent", engine)
        self.assertIn("cargo test --workspace", engine)
        self.assertIn('export CARTO_REQUIRE_GPU="1"', engine)
        self.assertIn('cd "$ROOT/engine"', engine)
        self.assertIn("git fetch origin main", engine)
        self.assertNotIn("--depth", engine)
        self.assertIn('export CARGO_TERM_COLOR="always"', app)
        self.assertIn("xcodebuild build", app)
        self.assertNotIn("cargo test", app)
        self.assertIn("LOCAL CI FAILED at step: engine: Test", engine)

    def test_multi_command_steps_stop_at_the_first_failure(self):
        self.ci.write_text(textwrap.dedent("""\
            jobs:
              app:
                steps:
                  - name: Build
                    run: |
                      false
                      echo hidden
            """))
        _, scripts = self.scripts(nextest=False)
        result = subprocess.run(["bash", "-c", scripts["app"]], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("LOCAL CI FAILED at step: app: Build", result.stdout)
        self.assertNotIn("hidden", result.stdout)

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


class WholeTrainSceneBase(unittest.TestCase):
    """Execute the actual generated gate against real merge parents, without builds."""

    def test_an_engine_change_before_a_final_docs_pr_uses_original_main(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, text=True).strip()
            git("init", "-q", "-b", "main")
            git("config", "user.name", "CI fixture")
            git("config", "user.email", "ci-fixture@example.invalid")
            (root / "engine").mkdir()
            (root / "engine/value").write_text("before\n")
            git("add", ".")
            git("commit", "-qm", "base")
            base = git("rev-parse", "HEAD")
            git("checkout", "-qb", "engine-pr")
            (root / "engine/value").write_text("after\n")
            git("commit", "-qam", "engine change")
            git("checkout", "-q", "main")
            git("merge", "-q", "--no-ff", "-m", "first PR", "engine-pr")
            first_merge = git("rev-parse", "HEAD")
            git("checkout", "-qb", "docs-pr", base)
            (root / "docs.md").write_text("documentation\n")
            git("add", "docs.md")
            git("commit", "-qm", "docs change")
            git("checkout", "-q", "main")
            git("merge", "-q", "--no-ff", "-m", "final PR", "docs-pr")
            self.assertEqual(git("rev-parse", "HEAD^"), first_merge)
            # The old gate would skip: the last PR changes no engine file.
            self.assertEqual(subprocess.run(["git", "diff", "--quiet", "HEAD^", "HEAD", "--", "engine"], cwd=root).returncode, 0)
            git("remote", "add", "origin", str(root))
            scripts = root / "scripts"
            scripts.mkdir()
            receipt = root / "comparison-base"
            bench = scripts / "bench-scene-ab.sh"
            bench.write_text('#!/bin/bash\nset -eu\nprintf "%s\\n" "$1" > comparison-base\n')
            bench.chmod(0o755)
            workflow = Path(__file__).parents[2] / ".github/workflows/ci.yml"
            out = root / "generated"
            plan.generate_steps(workflow, out)
            engine_script = (out / "steps-engine.sh").read_text()
            start = 'echo "::group::engine: Scene regression gate"'
            end = 'echo "::endgroup:: engine: Scene regression gate'
            gate = engine_script.split(start, 1)[1].split(end, 1)[0]
            prefix = 'set -euo pipefail\nROOT="$PWD"\nwait_for_quiet() { :; }\n'
            env = {**os.environ, "RUNNER_TEMP": str(root), "CARTO_LOCAL_CI_BASE_SHA": base}
            subprocess.run(["bash", "-c", prefix + gate], cwd=root, env=env, check=True, capture_output=True, text=True)
            self.assertEqual(receipt.read_text().strip(), base)
            # Without the local override, hosted CI keeps the immediate merge base.
            receipt.unlink()
            env.pop("CARTO_LOCAL_CI_BASE_SHA")
            subprocess.run(["bash", "-c", prefix + gate], cwd=root, env=env, check=True, capture_output=True, text=True)
            self.assertFalse(receipt.exists())


class AppTestPlan(unittest.TestCase):
    """Local CI must build the same products before the hosted test command."""

    def test_local_plan_builds_products_and_runs_the_hosted_app_checks(self):
        self.assertTrue(plan.app_job_needed(["scripts/ci-app-checks.py"]))
        with tempfile.TemporaryDirectory() as temp:
            workflow = Path(__file__).parents[2] / ".github/workflows/ci.yml"
            plan.generate_steps(workflow, temp)
            app = (Path(temp) / "steps-app.sh").read_text()
            self.assertEqual(app.count("scripts/ci-app-checks.py"), 1)
            builds = app.split("scripts/ci-app-checks.py", 1)[0]
            self.assertIn("-scheme BetterCartography", builds)
            self.assertIn("build-for-testing", builds)
            self.assertIn("-scheme CartoAgentRunner", builds)
            self.assertIn("cargo build --workspace --release --bin carto", builds)
            self.assertIn("scripts/ci-app-checks.py release", app)


if __name__ == "__main__":
    unittest.main()
