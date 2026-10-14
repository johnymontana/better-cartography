import contextlib
import importlib.util
import io
import json
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest
from unittest import mock


SPEC = importlib.util.spec_from_file_location(
    "terrain_offline_launch", Path(__file__).parents[1] / "terrain-offline/launch.py"
)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
confine = MODULE.confine  # the module object the wrapper calls


def qa_bundle(root, bundle_id=MODULE.QA_ID, bundled_runtime=False):
    app = Path(root) / "Better Cartography M2 Authoring QA 3.app"
    (app / "Contents/MacOS").mkdir(parents=True)
    info = {"CFBundleIdentifier": bundle_id, "CFBundleExecutable": "Better Cartography"}
    if bundled_runtime:
        info["CartoBundledRuntime"] = True
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
    binary = app / "Contents/MacOS/Better Cartography"
    binary.write_text("#!/bin/sh\nexit 0\n")
    binary.chmod(0o755)
    receipt = Path(root) / "artifact.json"
    receipt.write_text('{"source": "qa"}')
    return app, binary.resolve(), receipt


class TerrainOfflineLaunchTests(unittest.TestCase):
    def run_main(self, argv):
        with mock.patch.object(sys, "argv", ["launch.py", *argv]):
            return MODULE.main()

    def args(self, app, binary, receipt, out, *extra):
        return ["--app", str(app), "--binary-sha256", confine.sha(binary),
                "--artifact-receipt", str(receipt), "--out", str(out), "--execute", *extra]

    def test_m2_constants_are_unchanged(self):
        self.assertEqual(MODULE.PROFILE, "(version 1)\n(allow default)\n(deny network*)\n")
        self.assertEqual(MODULE.QA_ID, "com.bettercartography.m2-authoring-qa-3")

    def test_execute_is_still_mandatory(self):
        with tempfile.TemporaryDirectory() as directory:
            app, binary, receipt = qa_bundle(directory)
            argv = self.args(app, binary, receipt, Path(directory) / "out")[:-1]
            with mock.patch.object(confine, "launch") as launch:
                with self.assertRaisesRegex(SystemExit, "No launch or probe performed"):
                    self.run_main(argv)
            launch.assert_not_called()

    def test_required_arguments_are_unchanged(self):
        with contextlib.redirect_stderr(io.StringIO()) as stderr:
            with self.assertRaises(SystemExit):
                self.run_main([])
        self.assertIn("--app, --binary-sha256, --artifact-receipt, --out", stderr.getvalue())

    def test_launch_spec_keeps_the_m2_contract(self):
        with tempfile.TemporaryDirectory() as directory:
            app, binary, receipt = qa_bundle(directory)
            proj = Path(directory) / "proj"
            proj.mkdir()
            out = Path(directory) / "out"
            with mock.patch.object(confine, "require_host"), \
                    mock.patch.object(confine, "refuse_running") as refuse, \
                    mock.patch.object(confine, "launch") as launch:
                self.run_main(self.args(app, binary, receipt, out, "--proj-data", str(proj)))
            refuse.assert_called_once_with(binary)
            spec = launch.call_args.args[0]
            self.assertEqual(spec.event, "QA_LAUNCHED")
            self.assertEqual(spec.bundle_id, MODULE.QA_ID)
            self.assertEqual(spec.binary, binary)
            self.assertEqual(spec.arguments, ())
            self.assertEqual(spec.environment,
                             {"PROJ_NETWORK": "OFF", "PROJ_DATA": str(proj.resolve())})
            self.assertEqual(spec.entry, Path(MODULE.__file__).resolve())
            self.assertEqual(spec.out, out)
            self.assertEqual(spec.extra_plan, {
                "proj_data": str(proj.resolve()), "artifact_receipt": str(receipt.resolve()),
                "artifact_receipt_sha256": confine.sha(receipt)})

    def test_without_proj_data_only_proj_network_is_set(self):
        with tempfile.TemporaryDirectory() as directory:
            app, binary, receipt = qa_bundle(directory)
            with mock.patch.object(confine, "require_host"), \
                    mock.patch.object(confine, "refuse_running"), \
                    mock.patch.object(confine, "launch") as launch:
                self.run_main(self.args(app, binary, receipt, Path(directory) / "out"))
            spec = launch.call_args.args[0]
            self.assertEqual(spec.environment, {"PROJ_NETWORK": "OFF"})
            self.assertIsNone(spec.extra_plan["proj_data"])

    def test_refusals_keep_their_m2_messages(self):
        cases = [
            (dict(bundle_id="com.bettercartography.app"), {},
             "only the existing disposable QA 3 identity may be launched"),
            (dict(), {"--binary-sha256": "0" * 64}, "QA executable path/hash mismatch"),
            (dict(bundled_runtime=True), {"--proj-data": None},
             "bundled runtime overrides PROJ_DATA"),
        ]
        for bundle, overrides, message in cases:
            with self.subTest(message=message), tempfile.TemporaryDirectory() as directory:
                app, binary, receipt = qa_bundle(directory, **bundle)
                argv = self.args(app, binary, receipt, Path(directory) / "out")
                for flag, value in overrides.items():
                    if value is None:
                        argv += [flag, directory]
                    else:
                        argv[argv.index(flag) + 1] = value
                with mock.patch.object(confine, "require_host"), \
                        mock.patch.object(confine, "refuse_running"), \
                        mock.patch.object(confine, "launch") as launch:
                    with self.assertRaisesRegex(ValueError, message):
                        self.run_main(argv)
                launch.assert_not_called()


if __name__ == "__main__":
    unittest.main()
