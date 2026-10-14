import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock


SPEC = importlib.util.spec_from_file_location(
    "agent_offline_launch", Path(__file__).parents[1] / "agent-offline/launch.py"
)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
confine = MODULE.confine  # the module object the launcher calls

sys.path.insert(0, str(Path(__file__).parent))
from test_sandbox_confine import fake_sandbox_exec, make_bundle  # noqa: E402

HOST = {"reference": {"kind": "system", "repo": "probe.host"}, "runtime": "CartoAgent probe"}


def entry(event, **detail):
    return json.dumps({"at": "2026-10-14T00:00:00Z", "detail": detail, "event": event,
                       "ok": True, "provider": HOST})


def probe_log(errno_name="EPERM", done=True):
    lines = [entry("probe.start", selection="all"),
             entry("network.loopback", errno=errno_name,
                   networkDenied=str(errno_name in ("EPERM", "EACCES")).lower())]
    if done:
        lines.append(entry("probe.done", log="agent-probe.jsonl"))
    return "\n".join(lines) + "\n"


class AgentOfflineLaunchTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.app, self.binary = make_bundle(self.root, bundle_id=MODULE.DEFAULT_BUNDLE_ID,
                                            name="Better Cartography")
        self.package = self.root / "map.bcarto"
        self.package.mkdir()
        self.logs = self.root / "Diagnostics"
        self.logs.mkdir()

    def tearDown(self):
        self.directory.cleanup()

    def dry(self, *argv):
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            self.assertEqual(MODULE.main(list(argv)), 0)
        return json.loads(printed.getvalue())

    def probe_args(self, *extra):
        return ["probe", "--app", str(self.app), "--which", "all",
                "--package", str(self.package), "--log-dir", str(self.logs), *extra]

    def test_probe_dry_run_prints_the_child_argv_and_writes_nothing(self):
        plan = self.dry(*self.probe_args())
        self.assertEqual(plan["argv"], [str(self.binary), "-AgentProbe", "all",
                                        "-AgentProbeExit", "YES", str(self.package.resolve())])
        self.assertEqual(plan["bundle_id"], "com.bettercartography.app")
        self.assertTrue(Path(plan["out"]).name.startswith("agent-launch-"))
        self.assertEqual(Path(plan["out"]).parent, self.logs.resolve())
        self.assertEqual(list(self.logs.iterdir()), [])

    def test_probe_dry_run_passes_a_model_store(self):
        models = self.root / "models"
        models.mkdir()
        plan = self.dry(*self.probe_args("--models", str(models), "--which", "coordinator"))
        self.assertEqual(plan["argv"][1:], [
            "-AgentProbe", "coordinator", "-AgentProbeModels", str(models.resolve()),
            "-AgentProbeExit", "YES", str(self.package.resolve())])

    def test_missing_package_is_refused(self):
        argv = self.probe_args()
        argv[argv.index("--package") + 1] = str(self.root / "missing.bcarto")
        with self.assertRaises(FileNotFoundError):
            MODULE.main(argv)

    def test_bundle_identity_and_hash_are_checked(self):
        with self.assertRaisesRegex(ValueError, "bundle identifier is not com.example.other"):
            MODULE.main(self.probe_args("--bundle-id", "com.example.other"))
        other, _ = make_bundle(self.root / "other", bundle_id="com.example.other")
        plan = self.dry("probe", "--app", str(other), "--bundle-id", "com.example.other",
                        "--which", "system", "--package", str(self.package))
        self.assertEqual(plan["bundle_id"], "com.example.other")
        with self.assertRaisesRegex(ValueError, "executable hash mismatch"):
            MODULE.main(self.probe_args("--binary-sha256", "0" * 64))
        self.dry(*self.probe_args("--binary-sha256", confine.sha(self.binary)))

    def test_exec_passes_arguments_verbatim(self):
        plan = self.dry("exec", "--app", str(self.app), "--out", str(self.root / "r"),
                        "--", "--task", "evals/x.yaml", "-AgentProbe", "x")
        self.assertEqual(plan["argv"], [str(self.binary), "--task", "evals/x.yaml",
                                        "-AgentProbe", "x"])
        self.assertEqual(plan["out"], str((self.root / "r").resolve()))

    def test_exec_with_a_bare_binary_records_no_bundle_id(self):
        tool = self.root / "carto-agent-run"
        tool.write_text("#!/bin/sh\n")
        tool.chmod(0o755)
        plan = self.dry("exec", "--binary", str(tool), "--", "run", "--execute")
        self.assertEqual(plan["argv"], [str(tool.resolve()), "run", "--execute"])
        self.assertIsNone(plan["bundle_id"])

    def test_find_probe_log_matches_the_pid(self):
        (self.logs / "agent-probe-20261014T000000Z-41.jsonl").write_text("")
        wanted = self.logs / "agent-probe-20261014T000001Z-42.jsonl"
        wanted.write_text("")
        (self.logs / "agent-probe-20261014T000002Z-420.jsonl").write_text("")
        self.assertEqual(MODULE.find_probe_log(self.logs, 42), wanted)
        self.assertIsNone(MODULE.find_probe_log(self.logs, 7))

    def test_summary_is_qualified_only_on_eperm_and_done(self):
        cases = [("EPERM", True, True), ("EPERM", False, False),
                 ("ECONNREFUSED", True, False), ("EACCES", True, False)]
        for name, done, qualified in cases:
            with self.subTest(errno=name, done=done):
                path = self.logs / f"agent-probe-x-{name}-{done}.jsonl"
                path.write_text(probe_log(name, done))
                summary = MODULE.summarize_probe_log(path)
                self.assertEqual(summary["qualified"], qualified)
                self.assertEqual(summary["loopback"]["errno"], name)
                self.assertEqual(summary["done"], done)
                self.assertEqual(summary["lines"], 3 if done else 2)
                self.assertEqual(summary["sha256"], confine.sha(path))

    def execute(self, log_text):
        extra = f"printf '%s' '{log_text}' > \"{self.logs}/agent-probe-20261014T000000Z-$$.jsonl\"\n"
        sandbox = fake_sandbox_exec(self.root, extra=extra)
        out = self.root / "receipt"

        def process_path(pid):
            return str(self.binary) if (out / "confined-probe.json").exists() else None

        with mock.patch.object(confine, "SANDBOX_EXEC", str(sandbox)), \
                mock.patch.object(confine, "process_path", side_effect=process_path), \
                mock.patch.object(confine, "require_host"), \
                mock.patch.object(confine, "refuse_running"), \
                contextlib.redirect_stdout(io.StringIO()) as printed:
            try:
                MODULE.main(self.probe_args("--out", str(out), "--execute"))
                code = 0
            except SystemExit as error:
                code = error.code
        events = [json.loads(line) for line in printed.getvalue().splitlines()]
        return code, out.resolve(), events

    def test_end_to_end_receipt_sits_beside_a_denied_probe_log(self):
        code, out, events = self.execute(probe_log())
        self.assertEqual(code, 0)
        self.assertEqual([e["event"] for e in events], ["AGENT_LAUNCHED", "AGENT_DONE"])
        self.assertTrue(events[0]["confinement_verified"])
        done = events[1]
        self.assertTrue(done["probe_log_verified"])
        self.assertEqual(Path(done["probe_log"]).name,
                         f"agent-probe-20261014T000000Z-{events[0]['pid']}.jsonl")
        for name in ["deny-network.sb", "positive-control.json", "launch-plan.json",
                     "launch-argv.json", "stdout.log", "stderr.log", "confined-probe.json",
                     "app-confinement.json", "terminal.json", "build.json", "probe-log.json"]:
            self.assertTrue((out / name).exists(), name)
        plan = json.loads((out / "launch-plan.json").read_text())
        self.assertEqual(plan["arguments"][:2], ["-AgentProbe", "all"])
        self.assertEqual(plan["environment"], {"PROJ_NETWORK": "OFF"})
        self.assertEqual(plan["bundle_id"], "com.bettercartography.app")
        self.assertEqual(plan["launcher_sha256"], confine.sha(MODULE.__file__))
        build = json.loads((out / "build.json").read_text())
        self.assertEqual((build["bundle_id"], build["version"], build["build"]),
                         ("com.bettercartography.app", "0.2.0", "7"))
        self.assertIn("git_dirty", build)
        summary = json.loads((out / "probe-log.json").read_text())
        self.assertEqual(summary["loopback"], {"errno": "EPERM", "networkDenied": "true"})
        self.assertTrue(summary["qualified"])

    def test_end_to_end_refused_loopback_fails_the_run(self):
        code, out, events = self.execute(probe_log("ECONNREFUSED"))
        self.assertEqual(code, 1)
        self.assertFalse(events[-1]["probe_log_verified"])
        self.assertFalse(json.loads((out / "probe-log.json").read_text())["qualified"])


if __name__ == "__main__":
    unittest.main()
