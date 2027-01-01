"""The iOS engine must participate in the Mac deployment floor (PL-03)."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


class DeploymentTargetTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        for name in (
            "scripts/check-deployment-target.sh",
            "deps/native/manifest.json",
            "engine/.cargo/config.toml",
            "app/project.yml",
            "app/iOS/project.yml",
            "app/Packages/CartoEngine/Package.swift",
            "app/Packages/CartoAgent/Package.swift",
            "app/Packages/CartoResources/Package.swift",
            "deps/triplets/arm64-osx-release.cmake",
        ):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)

    def check(self):
        return subprocess.run(
            ["bash", "scripts/check-deployment-target.sh"],
            cwd=self.root,
            text=True,
            capture_output=True,
            check=False,
        )

    def test_native_manifest_is_required_once_and_equal(self):
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex(result.stdout, r"deps/native/manifest.json +27\.0")
        manifest = self.root / "deps/native/manifest.json"
        original = manifest.read_text()
        setting = '"deployment_target": "27.0",'
        for value in ("", setting + "\n" + setting, setting.replace("27.0", "26.0")):
            with self.subTest(value=value):
                manifest.write_text(original.replace(setting, value))
                self.assertNotEqual(self.check().returncode, 0)

    def test_ios_engine_is_required_once_and_equal(self):
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex(result.stdout, r"engine/.cargo/config.toml \(iOS\) +27\.0")
        config = self.root / "engine/.cargo/config.toml"
        original = config.read_text()
        setting = 'IPHONEOS_DEPLOYMENT_TARGET = "27.0"'
        for value in ("", setting + "\n" + setting, setting.replace("27.0", "26.0")):
            with self.subTest(value=value):
                config.write_text(original.replace(setting, value))
                self.assertNotEqual(self.check().returncode, 0)

    def test_both_apps_inherit_one_matching_ios_floor(self):
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex(result.stdout, r"app/iOS/project.yml +27\.0")
        spec = self.root / "app/iOS/project.yml"
        original = spec.read_text()
        floor = 'iOS: "27.0"'
        for replacement in ("", 'iOS: "26.0"', floor + "\n    " + floor):
            with self.subTest(replacement=replacement):
                spec.write_text(original.replace(floor, replacement))
                self.assertNotEqual(self.check().returncode, 0)
        spec.write_text(original.replace(
            "platform: iOS", 'platform: iOS\n    deploymentTarget: "26.0"', 1
        ))
        self.assertNotEqual(self.check().returncode, 0)

    def test_swift_platforms_must_agree(self):
        package = self.root / "app/Packages/CartoEngine/Package.swift"
        package.write_text('    platforms: [.macOS("27.0"), .iOS("27.0")],\n')
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        package.write_text('    platforms: [.macOS("27.0"), .iOS("26.0")],\n')
        self.assertNotEqual(self.check().returncode, 0)

    def test_resources_requires_both_platforms(self):
        package = self.root / "app/Packages/CartoResources/Package.swift"
        for platforms in ('.macOS("27.0")', '.macOS("27.0"), .iOS("26.0")'):
            with self.subTest(platforms=platforms):
                package.write_text(f'    platforms: [{platforms}],\n')
                self.assertNotEqual(self.check().returncode, 0)
