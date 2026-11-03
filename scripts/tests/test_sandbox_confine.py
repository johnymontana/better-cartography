import contextlib
import errno
import importlib.util
import io
import json
import os
from pathlib import Path
import plistlib
import stat
import tempfile
import unittest
from unittest import mock


SPEC = importlib.util.spec_from_file_location(
    "confine", Path(__file__).parents[1] / "sandbox/confine.py"
)
confine = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(confine)

RECEIPT = ["deny-network.sb", "positive-control.json", "launch-plan.json", "launch-argv.json",
           "stdout.log", "stderr.log", "confined-probe.json", "app-confinement.json"]


def make_bundle(root, bundle_id="com.example.foo", name="Foo"):
    """A minimal Foo.app: Info.plist and an executable under Contents/MacOS."""
    app = Path(root) / f"{name}.app"
    (app / "Contents/MacOS").mkdir(parents=True)
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": bundle_id, "CFBundleExecutable": name,
        "CFBundleShortVersionString": "0.2.0", "CFBundleVersion": "7",
    }))
    binary = app / "Contents/MacOS" / name
    binary.write_text("#!/bin/sh\nexit 0\n")
    binary.chmod(0o755)
    return app, binary.resolve()


def fake_sandbox_exec(root, pid="$$", extra=""):
    """Stands in for sandbox-exec: writes a denied same-PID probe, then lingers.

    argv is `-f <profile> <python> <entry> _probe-and-exec <plan>`, so the plan is $6.
    """
    script = Path(root) / "fake-sandbox-exec"
    script.write_text(
        "#!/bin/sh\n"
        'out=$(dirname "$6")\n'
        # The mocked process path becomes visible when the final receipt exists.
        # The real child closes its receipt before replacing itself with the app.
        f'printf \'{{"connected": false, "errno": 1, "pid": %s}}\' {pid} > "$out/confined-probe.json.part"\n'
        'mv "$out/confined-probe.json.part" "$out/confined-probe.json"\n'
        f"{extra}"
        "sleep 0.5\n"
        "exit 0\n")
    script.chmod(script.stat().st_mode | stat.S_IXUSR)
    return script


class ProbeAndExecTests(unittest.TestCase):
    def plan(self, directory, **overrides):
        directory = Path(directory)
        profile = directory / "deny-network.sb"
        profile.write_text(confine.PROFILE)
        binary = directory / "tool"
        binary.write_text("binary")
        plan = dict(binary=str(binary), binary_sha256=confine.sha(binary),
                    profile=str(profile), profile_sha256=confine.sha(profile), port=9,
                    arguments=["-AgentProbe", "all", "/tmp/map.bcarto"],
                    environment={"PROJ_NETWORK": "OFF"})
        plan.update(overrides)
        path = directory / "launch-plan.json"
        path.write_text(json.dumps(plan))
        return path, binary

    def test_denied_probe_execs_with_plan_arguments_and_environment(self):
        with tempfile.TemporaryDirectory() as directory:
            path, binary = self.plan(directory)
            denied = {"connected": False, "errno": errno.EPERM, "error": "denied"}
            with mock.patch.object(confine, "probe", return_value=denied), \
                    mock.patch.object(confine.os, "execve") as execve, \
                    mock.patch.dict(os.environ, {"KEEP": "1", "PROJ_NETWORK": "ON"}):
                confine.probe_and_exec(str(path))
            executable, argv, environment = execve.call_args.args
            self.assertEqual(executable, str(binary))
            self.assertEqual(argv, [str(binary), "-AgentProbe", "all", "/tmp/map.bcarto"])
            self.assertEqual(environment["PROJ_NETWORK"], "OFF")
            self.assertEqual(environment["KEEP"], "1")
            record = json.loads((Path(directory) / "confined-probe.json").read_text())
            self.assertTrue(record["qualified"])
            self.assertEqual(record["pid"], os.getpid())

    def test_refused_connection_is_not_denial_and_nothing_is_executed(self):
        with tempfile.TemporaryDirectory() as directory:
            path, _ = self.plan(directory)
            refused = {"connected": False, "errno": errno.ECONNREFUSED, "error": "refused"}
            with mock.patch.object(confine, "probe", return_value=refused), \
                    mock.patch.object(confine.os, "execve") as execve:
                with self.assertRaisesRegex(ValueError, "not explicitly denied"):
                    confine.probe_and_exec(str(path))
            execve.assert_not_called()
            record = json.loads((Path(directory) / "confined-probe.json").read_text())
            self.assertFalse(record["qualified"])

    def test_changed_binary_is_refused_before_probing(self):
        with tempfile.TemporaryDirectory() as directory:
            path, binary = self.plan(directory)
            binary.write_text("swapped")
            with mock.patch.object(confine, "probe") as probe, \
                    mock.patch.object(confine.os, "execve") as execve:
                with self.assertRaisesRegex(ValueError, "changed before confined probe"):
                    confine.probe_and_exec(str(path))
            probe.assert_not_called()
            execve.assert_not_called()

    def test_dispatch_only_on_the_probe_and_exec_form(self):
        with mock.patch.object(confine, "probe_and_exec") as run:
            self.assertFalse(confine.main_probe_and_exec(["launch.py", "--execute"]))
            self.assertFalse(confine.main_probe_and_exec(["launch.py", "_probe-and-exec"]))
            run.assert_not_called()
            self.assertTrue(confine.main_probe_and_exec(["launch.py", "_probe-and-exec", "p"]))
            run.assert_called_once_with("p")


class BundleAndHostTests(unittest.TestCase):
    def test_inspect_bundle_checks_identity_and_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            app, binary = make_bundle(directory)
            info, found = confine.inspect_bundle(app, "com.example.foo", identity_error="no")
            self.assertEqual(found, binary)
            self.assertEqual(info["CFBundleVersion"], "7")
            with self.assertRaisesRegex(ValueError, "^wrong identity$"):
                confine.inspect_bundle(app, "com.example.bar", identity_error="wrong identity")

    def test_inspect_bundle_refuses_an_executable_outside_the_bundle(self):
        with tempfile.TemporaryDirectory() as directory:
            app, binary = make_bundle(directory)
            outside = Path(directory) / "elsewhere"
            outside.write_text("x")
            binary.unlink()
            binary.symlink_to(outside)
            with self.assertRaisesRegex(ValueError, "^moved$"):
                confine.inspect_bundle(app, "com.example.foo", identity_error="no",
                                       path_error="moved")

    def test_refuse_running_ignores_this_process(self):
        def pgrep(stdout, code=0):
            return mock.Mock(returncode=code, stdout=stdout)

        with mock.patch.object(confine.subprocess, "run",
                               return_value=pgrep(f"{os.getpid()}\n")):
            confine.refuse_running(Path("/x/Foo"))
        with mock.patch.object(confine.subprocess, "run", return_value=pgrep("", 1)):
            confine.refuse_running(Path("/x/Foo"))
        with mock.patch.object(confine.subprocess, "run",
                               return_value=pgrep(f"{os.getpid()}\n4242\n")):
            with self.assertRaisesRegex(ValueError, "already be running"):
                confine.refuse_running(Path("/x/Foo"))
        with mock.patch.object(confine.subprocess, "run", return_value=pgrep("", 2)):
            with self.assertRaises(ValueError):
                confine.refuse_running(Path("/x/Foo"))

    def test_require_host_needs_darwin(self):
        with mock.patch.object(confine.platform, "system", return_value="Linux"):
            with self.assertRaisesRegex(ValueError, "sandbox-exec and libproc"):
                confine.require_host()


class LaunchTests(unittest.TestCase):
    def spec(self, directory, binary, **overrides):
        values = dict(binary=binary, bundle_id="com.example.foo",
                      arguments=("-AgentProbe", "all"), environment={"PROJ_NETWORK": "OFF"},
                      out=Path(directory) / "receipt", entry=Path(confine.__file__),
                      event="TEST_LAUNCHED", extra_plan={"note": "extra"})
        values.update(overrides)
        return confine.LaunchSpec(**values)

    def run_launch(self, spec, sandbox):
        printed = io.StringIO()
        # Like proc_pidpath: the child becomes the binary only after its probe (exec).
        def process_path(pid):
            probe = Path(spec.out).resolve() / "confined-probe.json"
            return str(spec.binary) if probe.exists() else None

        with mock.patch.object(confine, "SANDBOX_EXEC", str(sandbox)), \
                mock.patch.object(confine, "process_path", side_effect=process_path), \
                contextlib.redirect_stdout(printed):
            try:
                return confine.launch(spec), printed.getvalue()
            except SystemExit as error:
                error.printed = printed.getvalue()
                raise

    def test_qualified_launch_writes_the_whole_receipt(self):
        with tempfile.TemporaryDirectory() as directory:
            _, binary = make_bundle(directory)
            spec = self.spec(directory, binary)
            sandbox = fake_sandbox_exec(directory)
            pid, printed = self.run_launch(spec, sandbox)
            out = spec.out.resolve()
            for name in RECEIPT + ["terminal.json"]:
                self.assertTrue((out / name).exists(), name)
            self.assertFalse((out / "launcher-error.json").exists())
            self.assertEqual((out / "deny-network.sb").read_text(), confine.PROFILE)
            plan = json.loads((out / "launch-plan.json").read_text())
            self.assertEqual(set(plan), {
                "binary", "binary_sha256", "bundle_id", "arguments", "environment", "profile",
                "profile_sha256", "port", "launcher_sha256", "confine_sha256", "python",
                "platform", "note"})
            self.assertEqual(plan["arguments"], ["-AgentProbe", "all"])
            self.assertEqual(plan["binary_sha256"], confine.sha(binary))
            self.assertEqual(plan["confine_sha256"], confine.sha(confine.__file__))
            argv = json.loads((out / "launch-argv.json").read_text())
            self.assertEqual(argv[0], str(sandbox))
            self.assertEqual(argv[1:3], ["-f", str(out / "deny-network.sb")])
            self.assertEqual(argv[4:], [str(spec.entry), "_probe-and-exec",
                                        str(out / "launch-plan.json")])
            self.assertTrue(json.loads((out / "positive-control.json").read_text())["qualified"])
            confinement = json.loads((out / "app-confinement.json").read_text())
            self.assertTrue(confinement["qualified"])
            self.assertEqual(confinement["pid"], pid)
            self.assertEqual(json.loads((out / "terminal.json").read_text())["exit"], 0)
            event = json.loads(printed.strip().splitlines()[-1])
            self.assertEqual(event, {"event": "TEST_LAUNCHED", "pid": pid,
                                     "confinement_verified": True, "receipt": str(out)})

    def test_probe_from_another_pid_is_unqualified(self):
        with tempfile.TemporaryDirectory() as directory:
            _, binary = make_bundle(directory)
            spec = self.spec(directory, binary)
            with self.assertRaises(SystemExit) as raised:
                self.run_launch(spec, fake_sandbox_exec(directory, pid="1"))
            self.assertEqual(raised.exception.code, 1)
            out = spec.out.resolve()
            self.assertFalse(json.loads((out / "app-confinement.json").read_text())["qualified"])
            error = json.loads((out / "launcher-error.json").read_text())
            self.assertEqual(error["type"], "SystemExit")

    def test_receipt_directory_must_be_new(self):
        with tempfile.TemporaryDirectory() as directory:
            _, binary = make_bundle(directory)
            spec = self.spec(directory, binary)
            spec.out.mkdir()
            with self.assertRaises(FileExistsError):
                confine.launch(spec)


if __name__ == "__main__":
    unittest.main()
