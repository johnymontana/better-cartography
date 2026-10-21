"""Boundary/orchestration tests; these do not qualify Apple signing/notarization."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("package_beta", ROOT / "scripts/package-beta.py")
BETA = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BETA)


def staged_preview_fixture(args, staging, logs):
    image_root = staging / "image-root"
    app = image_root / BETA.APP_NAME
    (app / "Contents/Resources/Samples/Tetons.bcarto").mkdir(parents=True)
    (app / "Contents/Resources/Samples/Tetons.bcarto/project.json").write_text("{}")
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleShortVersionString": "0.5.0", "CFBundleVersion": "5"}))
    return app, image_root, {}


class SigningBoundaries(unittest.TestCase):
    def test_dependency_and_containment_order_and_unknown_cycle_rejection(self):
        graph = {"app": {"framework", "helper"}, "helper": {"framework"}, "framework": {"leaf"}, "leaf": set()}
        order = BETA.dependency_order(graph)
        for parent, children in graph.items():
            for child in children:
                self.assertLess(order.index(child), order.index(parent))
        with self.assertRaisesRegex(ValueError, "Unknown"):
            BETA.dependency_order({"app": {"missing"}})
        with self.assertRaisesRegex(ValueError, "Cyclic"):
            BETA.dependency_order({"app": {"library"}, "library": {"app"}})

    def test_framework_seal_and_auxiliary_tool_are_separate_signing_objects(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory).resolve() / BETA.APP_NAME
            framework = app / "Contents/Frameworks/Example.framework"
            (framework / "Resources").mkdir(parents=True)
            (framework / "Resources/Info.plist").write_bytes(plistlib.dumps({"CFBundleExecutable": "Example"}))
            binary = framework / "Example"
            helper = framework / "Helper"
            binary.touch()
            helper.touch()
            self.assertEqual(BETA.code_object(binary, app), framework)
            self.assertEqual(BETA.code_object(helper, app), helper)

    def test_invalid_official_apple_signature_stops_before_credentials_or_signing(self):
        calls = []

        def reject(*command, **kwargs):
            calls.append(command)
            raise ValueError("main executable failed strict validation")

        args = argparse.Namespace(identity=None, team_id=None, keychain_profile=None)
        with patch.object(BETA, "run", side_effect=reject):
            with self.assertRaisesRegex(ValueError, "Production blocked.*#71/#72"):
                BETA.production_preflight(Path("spatial.duckdb_extension"), args)
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0][:3], ("codesign", "--verify", "--strict"))
        self.assertNotIn("--sign", calls[0])

    def test_wrong_team_adhoc_or_missing_timestamp_is_rejected(self):
        good = ("TeamIdentifier=ABCDEFGHIJ\nAuthority=Developer ID Application: Test\n"
                "Timestamp=Oct 16, 2026\nCDHash=abc123\nCodeDirectory flags=0x10000(runtime)\n")
        for detail in [good.replace("ABCDEFGHIJ", "OTHERTEAM1"),
                       good + "Signature=adhoc\n", good.replace("Timestamp=Oct 16, 2026\n", "")]:
            with self.subTest(detail=detail), patch.object(BETA, "run", side_effect=["", detail]):
                with self.assertRaises(ValueError):
                    BETA.signature(Path("Example"), "ABCDEFGHIJ", runtime=True)

    def test_entitlement_exception_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            entitlements = Path(directory) / "Release.entitlements"
            entitlements.write_bytes(plistlib.dumps({"com.apple.security.cs.disable-library-validation": True}))
            args = argparse.Namespace(identity="Developer ID Application: Test", team_id="ABCDEFGHIJ", keychain_profile="owner")
            with patch.object(BETA, "ENTITLEMENTS", entitlements), patch.object(BETA, "run", return_value="") as run:
                with self.assertRaisesRegex(ValueError, "reviewed empty set"):
                    BETA.production_preflight(Path("spatial.duckdb_extension"), args)
                self.assertEqual(run.call_count, 1)

    def test_unexpected_resource_code_cannot_be_silently_signed(self):
        spatial = "Contents/Resources/duckdb/v1.5.6/osx_arm64/spatial.duckdb_extension"
        httpfs = "Contents/Resources/duckdb/v1.5.6/osx_arm64/httpfs.duckdb_extension"
        BETA.validate_code_locations([spatial, "Contents/Frameworks/Example.framework/Example",
                                      "Contents/PlugIns/Preview.appex/Contents/MacOS/Preview"], spatial)
        BETA.validate_code_locations([spatial, httpfs], [spatial, httpfs])
        with self.assertRaisesRegex(ValueError, "Unexpected Mach-O"):
            BETA.validate_code_locations(["Contents/Resources/unexpected.dylib"], spatial)
        # httpfs is official only where it is listed as such (#340).
        with self.assertRaisesRegex(ValueError, "Unexpected Mach-O"):
            BETA.validate_code_locations([spatial, httpfs], spatial)

    def test_preflight_checks_both_official_payloads_before_credentials(self):
        calls = []

        def verify(*command, **kwargs):
            calls.append(command)
            if str(command[-1]).endswith("httpfs.duckdb_extension"):
                raise ValueError("httpfs failed strict validation")
            return ""

        args = argparse.Namespace(identity=None, team_id=None, keychain_profile=None)
        with patch.object(BETA, "run", side_effect=verify):
            with self.assertRaisesRegex(ValueError, "Production blocked.*httpfs.duckdb_extension.*#71/#72"):
                BETA.production_preflight([Path("spatial.duckdb_extension"),
                                           Path("httpfs.duckdb_extension")], args)
        self.assertEqual([c[-1].name for c in calls], ["spatial.duckdb_extension", "httpfs.duckdb_extension"])
        self.assertTrue(all("--sign" not in c for c in calls))


class NativeInputBoundaries(unittest.TestCase):
    def test_explicit_native_archive_root_stays_pinned_and_read_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            archive = root / "geos-source.tar.bz2"
            archive.write_bytes(b"pinned source archive")
            pin = {"source_url": "https://example.invalid/geos-source.tar.bz2",
                   "source_sha256": hashlib.sha256(archive.read_bytes()).hexdigest()}
            with patch.object(BETA.NATIVE, "PINS", {"homebrew": {"geos": pin}}):
                self.assertEqual(list(BETA.NATIVE.source_archives(root)), [("geos", archive)])
                self.assertEqual(archive.read_bytes(), b"pinned source archive")
                archive.write_bytes(b"changed source archive")
                with self.assertRaisesRegex(ValueError, "Missing or changed"):
                    list(BETA.NATIVE.source_archives(root))

    def test_changed_spatial_bytes_are_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            payload = Path(directory) / "spatial.duckdb_extension"
            payload.write_bytes(b"modified extension")
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                BETA.PREVIEW.spatial_extension(payload)
            self.assertEqual(payload.read_bytes(), b"modified extension")

    def test_changed_httpfs_bytes_are_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            payload = Path(directory) / "httpfs.duckdb_extension"
            payload.write_bytes(b"modified extension")
            with self.assertRaisesRegex(ValueError, "httpfs extension checksum mismatch"):
                BETA.PREVIEW.httpfs_extension(payload)
            self.assertEqual(payload.read_bytes(), b"modified extension")
        self.assertEqual(set(BETA.PREVIEW.EXTENSIONS), {"spatial", "httpfs"})
        self.assertTrue(BETA.PREVIEW.HTTPFS_URL.endswith("/v1.5.6/osx_arm64/httpfs.duckdb_extension.gz"))

    def test_build_receipt_rejects_changed_executable_and_lockfile(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            build = root / "app/build"
            build.mkdir(parents=True)
            (root / "engine").mkdir()
            (root / "engine/Cargo.lock").write_bytes(b"actual lock")
            app = root / BETA.APP_NAME
            (app / "Contents/MacOS").mkdir(parents=True)
            (app / "Contents/Info.plist").write_bytes(plistlib.dumps({
                "CFBundleExecutable": "Example", "CFBundleShortVersionString": "0.5.0", "LSMinimumSystemVersion": "27.0"}))
            exe = app / "Contents/MacOS/Example"
            exe.write_bytes(b"actual executable")
            resolved = root / "app/BetterCartography.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved"
            resolved.parent.mkdir(parents=True)
            resolved.write_text(json.dumps({"pins": []}))
            guide = root / "guide.md"
            guide.write_text("test guide")
            args = argparse.Namespace(version=BETA.VERSION, readme=guide, source_commit=None, app=app)
            receipt = {"source_commit": "a" * 40, "configuration": "Release", "architecture": "arm64",
                       "cargo_lock_sha256": BETA.sha256(root / "engine/Cargo.lock"), "swift_packages": [],
                       "executable_sha256": hashlib.sha256(b"older executable").hexdigest()}

            def output(*command):
                if command[0] == "uname":
                    return "arm64"
                if "status" in command:
                    return ""
                return "a" * 40

            for key, message in [("executable_sha256", "App executable differs"), ("cargo_lock_sha256", "Cargo lockfile differs")]:
                changed = dict(receipt)
                if key == "cargo_lock_sha256":
                    changed[key] = "0" * 64
                (build / "PreviewBuild.json").write_text(json.dumps(changed))
                with self.subTest(key=key), patch.object(BETA.PREVIEW, "ROOT", root), \
                     patch.object(BETA.PREVIEW, "output", side_effect=output), patch.object(BETA.PREVIEW, "run"):
                    with self.assertRaisesRegex(ValueError, message):
                        BETA.PREVIEW.package(args)


class DmgMountBoundaries(unittest.TestCase):
    def test_mount_accepts_a_physical_alias_and_refuses_a_different_directory(self):
        # Real filesystem identity; hdiutil/native verification remain stubs.
        for matching in [True, False]:
            with self.subTest(matching=matching), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                guide = root / "guide.md"
                guide.write_text("Internal guide")
                reported = root / "reported-mount"
                if not matching:
                    reported.mkdir()

                def run(*command, **kwargs):
                    if command[:2] == ("hdiutil", "attach"):
                        self.assertIn("-readonly", command)
                        mount = Path(command[command.index("-mountpoint") + 1])
                        (mount / BETA.APP_NAME).mkdir()
                        (mount / "Applications").symlink_to("/Applications")
                        (mount / "Install Guide.md").write_bytes(guide.read_bytes())
                        if matching:
                            reported.symlink_to(mount, target_is_directory=True)
                        return plistlib.dumps({"system-entities": [{"mount-point": str(reported)}]}).decode()
                    if command[:2] == ("hdiutil", "detach"):
                        mount = Path(command[2])
                        (mount / BETA.APP_NAME).rmdir()
                        (mount / "Applications").unlink()
                        (mount / "Install Guide.md").unlink()
                        return ""
                    self.fail(f"Unexpected command: {command}")

                with patch.object(BETA, "run", side_effect=run), patch.object(BETA, "verify_app") as verify:
                    if matching:
                        BETA.verify_dmg(root / "test.dmg", root, {}, guide)
                        verify.assert_called_once()
                    else:
                        with self.assertRaisesRegex(ValueError, "unexpected location"):
                            BETA.verify_dmg(root / "test.dmg", root, {}, guide)
                        verify.assert_not_called()


class PromotionBoundaries(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "darwin", "macOS atomic directory publication")
    def test_atomic_publication_refuses_even_an_empty_destination_created_late(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            private, public = root / "private", root / "public"
            private.mkdir()
            (private / "complete").write_bytes(b"verified assets")
            public.mkdir()
            with self.assertRaises(FileExistsError):
                BETA.promote(private, public)
            self.assertEqual(list(public.iterdir()), [])
            self.assertEqual((private / "complete").read_bytes(), b"verified assets")
            public.rmdir()
            BETA.promote(private, public)
            self.assertFalse(private.exists())
            self.assertEqual((public / "complete").read_bytes(), b"verified assets")

    def test_tampered_input_resources_refuse_before_resealing(self):
        with tempfile.TemporaryDirectory() as directory:
            staging = Path(directory)
            args = argparse.Namespace(app=staging / BETA.APP_NAME)
            with patch.object(BETA, "run", side_effect=ValueError("a sealed resource is missing or invalid")) as run:
                with self.assertRaisesRegex(ValueError, "sealed resource"):
                    BETA.stage_preview(args, staging, staging)
                self.assertEqual(run.call_count, 1)
                self.assertEqual(run.call_args.args[:4], ("codesign", "--verify", "--deep", "--strict"))
                self.assertIn("sealed resource", (staging / "input-app-verification.log").read_text())

    def test_existing_output_is_not_changed(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "release"
            output.mkdir()
            marker = output / "keep"
            marker.write_bytes(b"existing release")
            with self.assertRaisesRegex(ValueError, "Refusing to overwrite"):
                BETA.package(argparse.Namespace(version=BETA.VERSION, output=output, mode="internal"))
            self.assertEqual(marker.read_bytes(), b"existing release")

    def test_failed_dmg_verification_does_not_promote_either_archive(self):
        # Command stubs exercise failure orchestration only, not Apple acceptance.
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "candidate"
            guide = Path(directory) / "guide.md"
            guide.write_text("Internal test guide; no release qualification")
            args = argparse.Namespace(version=BETA.VERSION, output=output, mode="internal", spatial_extension=Path("pin"))

            def run(*command, **kwargs):
                if command[0] == "ditto" or (command[0] == "hdiutil" and command[1] == "create"):
                    Path(command[-1]).write_bytes(b"unverified test archive")
                return ""

            with patch.object(BETA.PREVIEW, "spatial_extension", return_value=Path("pin")), \
                 patch.object(BETA.PREVIEW, "httpfs_extension", return_value=Path("httpfs-pin")), \
                 patch.object(BETA, "GUIDE", guide), \
                 patch.object(BETA, "stage_preview", side_effect=staged_preview_fixture), patch.object(BETA, "verify_app"), \
                 patch.object(BETA, "verify_zip"), patch.object(BETA, "run", side_effect=run), \
                 patch.object(BETA, "verify_dmg", side_effect=ValueError("mounted app changed")):
                with self.assertRaisesRegex(ValueError, "mounted app changed"):
                    BETA.package(args)
            self.assertFalse(output.exists())
            self.assertFalse(list(Path(directory).rglob("*.zip")))
            self.assertFalse(list(Path(directory).rglob("*.dmg")))

    def test_sign_notary_staple_and_assessment_failures_never_promote(self):
        for failure in ["sign", "notary", "staple", "assessment"]:
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                output = Path(directory) / "production"
                args = argparse.Namespace(version=BETA.VERSION, output=output, mode="production",
                                          spatial_extension=Path("pin"), identity="test identity")

                def run(*command, **kwargs):
                    if failure == "staple" and command[:3] == ("xcrun", "stapler", "staple"):
                        raise ValueError("test staple failure")
                    if failure == "assessment" and command[0] == "spctl":
                        raise ValueError("test assessment failure")
                    if command[0] == "ditto":
                        Path(command[-1]).write_bytes(b"unverified notary submission")
                    return ""

                with patch.object(BETA.PREVIEW, "spatial_extension", return_value=Path("pin")), \
                     patch.object(BETA.PREVIEW, "httpfs_extension", return_value=Path("httpfs-pin")), \
                     patch.object(BETA, "production_preflight"), \
                     patch.object(BETA, "stage_preview", side_effect=staged_preview_fixture), \
                     patch.object(BETA, "sign_app", side_effect=ValueError("test sign failure") if failure == "sign" else None), \
                     patch.object(BETA, "notarize", side_effect=ValueError("test notary failure") if failure == "notary" else None), \
                     patch.object(BETA, "run", side_effect=run):
                    with self.assertRaisesRegex(ValueError, f"test {failure} failure"):
                        BETA.package(args)
                self.assertFalse(output.exists())
                self.assertFalse(list(Path(directory).rglob("*.zip")))
                self.assertFalse(list(Path(directory).rglob("*.dmg")))

    def test_notary_rejection_and_malformed_acceptance_keep_logs_and_fail(self):
        args = argparse.Namespace(keychain_profile="owner-prepared-test-profile")
        for status, log in [("Invalid", "{}"), ("Accepted", "truncated")]:
            with self.subTest(status=status), tempfile.TemporaryDirectory() as directory:
                logs = Path(directory)
                response = json.dumps({"id": "11111111-2222-3333-4444-555555555555", "status": status})
                with patch.object(BETA, "run", side_effect=[response, log]):
                    with self.assertRaises(ValueError):
                        BETA.notarize(Path("test.zip"), "app", args, logs)
                self.assertEqual((logs / "app-submission.json").read_text(), response)
                self.assertEqual((logs / "app-notary-log.json").read_text(), log)

    def test_failed_submit_with_job_id_still_collects_the_notary_log(self):
        import subprocess
        with tempfile.TemporaryDirectory() as directory:
            logs = Path(directory)
            response = json.dumps({"id": "11111111-2222-3333-4444-555555555555", "status": "Invalid"})
            error = BETA.CommandFailure(["xcrun"], subprocess.CompletedProcess([], 1, response, "rejected"))
            with patch.object(BETA, "run", side_effect=[error, '{"status":"Invalid","statusCode":4000}']):
                with self.assertRaises(BETA.CommandFailure):
                    BETA.notarize(Path("test.zip"), "app", argparse.Namespace(keychain_profile="owner"), logs)
            self.assertEqual((logs / "app-submission.json").read_text(), response)
            self.assertIn("4000", (logs / "app-notary-log.json").read_text())


if __name__ == "__main__":
    unittest.main()
