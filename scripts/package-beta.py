#!/usr/bin/env python3
"""Create verified internal Beta assets, or run the guarded owner signing workflow.

This never publishes a release, obtains credentials, or changes the official
DuckDB payload. Production remains blocked by that payload's Apple trust state.
"""
import argparse
import ctypes
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
VERSION = "0.5.0-beta.1"
APP_NAME = "Better Cartography.app"
ENTITLEMENTS = ROOT / "app/Release.entitlements"
GUIDE = ROOT / "docs/releases/beta-0.5.md"
PENDING = ["Owner Developer ID certificate and notarization credentials",
           "DuckDB spatial and httpfs Apple-trust distribution path (#71/#72)",
           "Clean-Mac installation, production inference/import and human acceptance"]


class CommandFailure(ValueError):
    def __init__(self, command, result):
        self.stdout = result.stdout
        super().__init__(f"{command[0]} failed ({result.returncode}): {(result.stderr + result.stdout).strip()}")


def module(name, filename):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / filename)
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


PREVIEW = module("beta_preview", "package-preview.py")
NATIVE = module("beta_native", "bundle-preview-native.py")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(*command, timeout=300, combined=False):
    """No shell expansion or credential discovery; bounded external operations."""
    try:
        result = subprocess.run([str(v) for v in command], capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"{command[0]} timed out; no artifact was promoted") from error
    if result.returncode:
        raise CommandFailure(command, result)
    return result.stdout + result.stderr if combined else result.stdout


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def json_write(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def promote(source, destination):
    """Atomic publication without an overwrite race (macOS renamex_np)."""
    library = ctypes.CDLL(None, use_errno=True)
    rename = getattr(library, "renamex_np", None)
    require(rename is not None, "Atomic Beta publication requires macOS renamex_np")
    rename.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
    rename.restype = ctypes.c_int
    if rename(os.fsencode(source), os.fsencode(destination), 0x00000004):  # RENAME_EXCL, sys/stdio.h
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error), str(destination))


def logged_run(path, *command, **kwargs):
    try:
        response = run(*command, **kwargs)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        path.write_text(str(error) + "\n")
        raise
    path.write_text(response)
    return response


def signature(path, team, runtime=False):
    run("codesign", "--verify", "--strict", "--verbose=2", path)
    # codesign deliberately writes its display output to stderr.
    detail = run("codesign", "--display", "--verbose=4", path, timeout=30, combined=True)
    require(f"TeamIdentifier={team}\n" in detail, f"Unexpected signing team: {path.name}")
    authority = re.search(r"^Authority=(Developer ID Application:.+)$", detail, re.M)
    require(authority is not None and "Signature=adhoc" not in detail,
            f"A valid Developer ID Application signature is required: {path.name}")
    require(bool(re.search(r"^Timestamp=.+", detail, re.M)), f"Missing secure timestamp: {path.name}")
    if runtime:
        flags = re.search(r"flags=0x([0-9a-fA-F]+)", detail)
        require(flags is not None and int(flags[1], 16) & 0x10000,
                f"Hardened runtime is required: {path.name}")
    cdhash = re.search(r"^CDHash=(.+)$", detail, re.M)
    require(cdhash is not None, f"Missing code signature hash: {path.name}")
    return {"team_id": team, "authority": authority[1], "cdhash": cdhash[1]}


def official_payloads(extensions):
    """One official extension path or several (spatial, httpfs #340), as a list."""
    return [extensions] if isinstance(extensions, (str, Path)) else list(extensions)


def production_preflight(extensions, args):
    """The exact pins must already be Apple-trusted; signing them is forbidden.

    DuckDB 1.5.6 hashes all bytes except its final 256-byte RSA signature,
    including LC_CODE_SIGNATURE data. Owner credentials alone cannot fix it.
    Both official payloads (spatial and, since #340, httpfs) are checked.
    """
    extensions = official_payloads(extensions)
    for extension in extensions:
        try:
            run("codesign", "--verify", "--strict", "--verbose=2", extension)
        except ValueError as error:
            raise ValueError(f"Production blocked: the exact official DuckDB payload {Path(extension).name} fails "
                             "Apple code validation. Preserve it unchanged; resolve the retained #71/#72 trust "
                             "path. Developer ID credentials are also an owner step, not a fix for this "
                             f"failure. Underlying result: {error}") from error
    require(args.identity and args.identity.startswith("Developer ID Application:")
            and args.team_id and re.fullmatch(r"[A-Z0-9]{10}", args.team_id) and args.keychain_profile,
            "Production requires explicit --identity, --team-id and --keychain-profile from the owner")
    require(plistlib.loads(ENTITLEMENTS.read_bytes()) == {}, "Release entitlements must remain the reviewed empty set")
    # Hardened-runtime library validation also requires the host's own team.
    for extension in extensions:
        signature(extension, args.team_id)


def dependency_order(graph):
    """Deterministic leaves-first order, rejecting unknown nodes and cycles."""
    complete, visiting, result = set(), set(), []

    def visit(node):
        require(node in graph, f"Unknown signing dependency: {node}")
        require(node not in visiting, f"Cyclic signing dependency: {node}")
        if node in complete:
            return
        visiting.add(node)
        for child in sorted(graph[node], key=str):
            visit(child)
        visiting.remove(node)
        complete.add(node)
        result.append(node)

    for node in sorted(graph, key=str):
        visit(node)
    return result


def code_object(binary, app):
    """Map a bundle's main Mach-O to its seal; keep auxiliary tools separate."""
    binary, app = binary.resolve(), app.resolve()
    for parent in binary.parents:
        if parent == app.parent:
            break
        if parent == app or parent.suffix in {".framework", ".app", ".xpc", ".appex", ".bundle"}:
            candidates = [parent / "Contents/Info.plist", parent / "Resources/Info.plist", parent / "Info.plist"]
            for info in candidates:
                if not info.is_file():
                    continue
                executable = plistlib.loads(info.read_bytes()).get("CFBundleExecutable")
                if executable and any(p.resolve() == binary for p in
                                      [parent / "Contents/MacOS" / executable, parent / executable]):
                    return parent
    return binary


def sign_app(app, args, extensions):
    app = app.resolve()
    extensions = [Path(e).resolve() for e in official_payloads(extensions)]
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    main = (app / "Contents/MacOS" / info["CFBundleExecutable"]).resolve()
    audit = NATIVE.audit_macho(app, main)
    validate_code_locations(audit["mach_o_files"], [str(e.relative_to(app)) for e in extensions])
    objects = {name: code_object((app / name).resolve(), app) for name in audit["mach_o_files"]}
    for extension in extensions:
        require(extension in [(app / name).resolve() for name in objects],
                f"Official {extension.name} payload is absent")
    graph = {target: set() for target in objects.values()}
    for name, edges in audit["mach_o_dependencies"].items():
        graph[objects[name]].update(objects[edge] for edge in edges if objects[edge] != objects[name])
    # A containing bundle seals every nested code object after its signature.
    for target in graph:
        graph[target].update(child for child in graph if child != target and child.is_relative_to(target))
    executable_objects = {objects[name] for name in audit["mach_o_executables"]}
    identities = []
    for target in dependency_order(graph):
        if target.resolve() not in extensions:
            command = ["codesign", "--force", "--sign", args.identity, "--timestamp"]
            if target in executable_objects:
                command += ["--options", "runtime", "--entitlements", ENTITLEMENTS]
            run(*command, target)
        identities.append({"path": str(target.relative_to(app)) or ".",
                           **signature(target, args.team_id, target in executable_objects)})
    run("codesign", "--verify", "--deep", "--strict", app)
    return identities


def validate_code_locations(files, official):
    """Mach-O files only where Apple expects code, except the official DuckDB
    extensions (one path or several) under Contents/Resources/duckdb."""
    official = {str(name) for name in official_payloads(official)}
    locations = ("Contents/MacOS/", "Contents/Frameworks/", "Contents/PlugIns/", "Contents/XPCServices/",
                 "Contents/Helpers/", "Contents/Library/Automator/", "Contents/Library/Spotlight/",
                 "Contents/Library/LoginItems/", "Contents/Library/LaunchServices/")
    for name in files:
        require(name in official or name.startswith(locations), f"Unexpected Mach-O code location: {name}")


def notarize(path, label, args, logs):
    response_path = logs / f"{label}-submission.json"
    failure = None
    try:
        response = logged_run(response_path, "xcrun", "notarytool", "submit", path, "--keychain-profile", args.keychain_profile,
                              "--wait", "--timeout", "20m", "--output-format", "json", timeout=1260)
    except CommandFailure as error:
        # Some tool versions return failure with a completed submission JSON.
        # Retrieve that job's diagnostic log too, while still failing closed.
        (logs / f"{label}-submission-error.txt").write_text(str(error) + "\n")
        response, failure = error.stdout, error
        response_path.write_text(response)
    receipt = json.loads(response)
    submission = receipt.get("id")
    require(isinstance(submission, str) and re.fullmatch(r"[0-9a-fA-F-]{36}", submission),
            "Notary response did not contain a submission ID")
    log = logged_run(logs / f"{label}-notary-log.json", "xcrun", "notarytool", "log", submission,
                     "--keychain-profile", args.keychain_profile)
    if failure is not None:
        raise failure
    require(receipt.get("status") == "Accepted", f"Notarization {receipt.get('status', 'unknown')}; see retained logs")
    parsed_log = json.loads(log)
    require(parsed_log.get("status") == "Accepted" and parsed_log.get("statusCode") == 0,
            "Notary log did not confirm acceptance; see retained logs")
    return {"submission_id": submission, "status": "Accepted"}


def tree_contents(root):
    """Content identity for ZIP/DMG round trips; do not follow resource symlinks."""
    result = {}
    for path in sorted(root.rglob("*")):
        name = str(path.relative_to(root))
        if path.is_symlink():
            require(path.resolve().is_relative_to(root.resolve()), f"App symlink escapes its bundle: {name}")
            result[name] = {"symlink": os.readlink(path)}
        elif path.is_file():
            result[name] = {"sha256": sha256(path)}
    return result


def verify_app(app):
    run("codesign", "--verify", "--deep", "--strict", app)
    audit = NATIVE.verify_app(app)
    duckdb = app / "Contents/Resources/duckdb" / f"v{PREVIEW.DUCKDB_VERSION}" / "osx_arm64"
    require(sha256(duckdb / "spatial.duckdb_extension") == PREVIEW.SPATIAL_SHA256,
            "Packaging changed the official DuckDB spatial bytes")
    require(sha256(duckdb / "httpfs.duckdb_extension") == PREVIEW.HTTPFS_SHA256,
            "Packaging changed the official DuckDB httpfs bytes")
    return audit


def verify_zip(archive, parent, expected, production=False):
    extracted = parent / "zip-check"
    extracted.mkdir()
    run("ditto", "-x", "-k", archive, extracted)
    app = extracted / APP_NAME
    verify_app(app)
    require(tree_contents(app) == expected, "ZIP round trip changed the signed app")
    if production:
        run("xcrun", "stapler", "validate", app)
        run("spctl", "--assess", "--type", "execute", "--verbose=2", app)


def verify_dmg(image, parent, expected, guide, production=False):
    # Keep the mountpoint outside the recursively cleaned staging tree. A
    # failed detach must never lead cleanup to traverse a mounted filesystem.
    mount = Path(tempfile.mkdtemp(prefix=".beta-mount-", dir=parent))
    attached = False
    try:
        response = run("hdiutil", "attach", image, "-readonly", "-nobrowse", "-noautoopen",
                       "-mountpoint", mount, "-plist")
        attached = True
        entities = plistlib.loads(response.encode())["system-entities"]
        # hdiutil canonicalizes /tmp to /private/tmp. Match the actual filesystem
        # object, retaining rejection of a different mount rather than trusting text.
        require(any(row.get("mount-point") and os.path.samefile(row["mount-point"], mount)
                    for row in entities), "DMG mounted at an unexpected location")
        require((mount / "Applications").is_symlink() and os.readlink(mount / "Applications") == "/Applications",
                "DMG is missing its Applications link")
        require((mount / "Install Guide.md").read_bytes() == guide.read_bytes(), "DMG guide changed")
        verify_app(mount / APP_NAME)
        require(tree_contents(mount / APP_NAME) == expected, "Mounted DMG differs from the verified signed app")
        if production:
            run("xcrun", "stapler", "validate", mount / APP_NAME)
            run("spctl", "--assess", "--type", "execute", "--verbose=2", mount / APP_NAME)
    finally:
        if attached or os.path.ismount(mount):
            run("hdiutil", "detach", mount)
        mount.rmdir()


def stage_preview(args, staging, logs):
    # Detect modified build resources before the legacy staging/signing step
    # could accidentally replace their original build seal with a fresh one.
    logged_run(logs / "input-app-verification.log", "codesign", "--verify", "--deep", "--strict", args.app)
    private = staging / "preview"
    command = [sys.executable, ROOT / "scripts/package-preview.py", "--version", args.version,
               "--readme", GUIDE, "--app", args.app, "--output", private,
               "--native-prefix", args.native_prefix, "--native-archives", args.native_archives,
               "--notice-cache", args.notice_cache, "--spatial-extension", args.spatial_extension,
               "--httpfs-extension", args.httpfs_extension]
    logged_run(logs / "preview-package.log", *command, timeout=900)
    metadata = json.loads((private / "release-manifest.json").read_text())
    archive = private / metadata["asset"]["name"]
    require(sha256(archive) == metadata["asset"]["sha256"], "Private preview archive checksum mismatch")
    image_root = staging / "image-root"
    image_root.mkdir()
    run("ditto", "-x", "-k", archive, image_root)
    app = image_root / APP_NAME
    verify_app(app)
    return app.resolve(), image_root.resolve(), metadata


def package(args):
    require(args.version == VERSION, f"This reviewed release configuration requires --version {VERSION}")
    output = args.output.absolute()
    require(not output.exists() and not output.is_symlink(), f"Refusing to overwrite {output}")
    require(args.mode == "internal" or args.mode == "production", "An explicit distribution mode is required")
    args.spatial_extension = PREVIEW.spatial_extension(args.spatial_extension)
    args.httpfs_extension = PREVIEW.httpfs_extension(getattr(args, "httpfs_extension", None))
    if args.mode == "production":
        production_preflight([args.spatial_extension, args.httpfs_extension], args)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".beta-package-", dir=output.parent) as directory:
        staging = Path(directory)
        artifacts = staging / "artifacts"
        artifacts.mkdir()
        logs = artifacts / "logs"
        logs.mkdir()
        try:
            app, image_root, metadata = stage_preview(args, staging, logs)
            info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
            require(info["CFBundleShortVersionString"] == "0.5.0" and info["CFBundleVersion"] == "5",
                    "App version/build differs from the declarative Beta configuration")
            require((app / "Contents/Resources/Samples/Tetons.bcarto/project.json").is_file(),
                    "The integrated Beta bundled sample is absent; refresh main and rebuild")
            metadata.pop("asset", None)
            metadata.update(distribution=args.mode, signing="ad-hoc" if args.mode == "internal" else "Developer ID",
                            notarized=False, pending=PENDING if args.mode == "internal" else [])
            # Actual notary results live in the external manifest/ticket. Do not
            # mutate an app's sealed metadata after signing or claim acceptance early.
            embedded = dict(metadata)
            if args.mode == "production":
                embedded.pop("notarized")
                embedded["notarization"] = "Required; verify the stapled ticket and external release manifest"
            json_write(app / "Contents/Resources/ReleaseMetadata.json", embedded)
            if args.mode == "internal":
                run("codesign", "--force", "--sign", "-", "--timestamp=none", app)
            else:
                duckdb = app / "Contents/Resources/duckdb" / f"v{PREVIEW.DUCKDB_VERSION}" / "osx_arm64"
                metadata["signatures"] = sign_app(app, args, [duckdb / "spatial.duckdb_extension",
                                                              duckdb / "httpfs.duckdb_extension"])
                submission = staging / "notary-app.zip"
                run("ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, submission)
                metadata["app_notarization"] = notarize(submission, "app", args, logs)
                run("xcrun", "stapler", "staple", app)
                run("xcrun", "stapler", "validate", app)
                run("spctl", "--assess", "--type", "execute", "--verbose=2", app)
            verify_app(app)
            expected = tree_contents(app)
            label = "INTERNAL AD-HOC — NOT NOTARIZED" if args.mode == "internal" else f"Better Cartography {args.version}"
            basename = f"Better-Cartography-{args.version}-{'internal-' if args.mode == 'internal' else ''}macos-arm64"
            archive, image = artifacts / f"{basename}.zip", artifacts / f"{basename}.dmg"
            run("ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, archive)
            verify_zip(archive, staging, expected, args.mode == "production")
            (image_root / "Applications").symlink_to("/Applications")
            shutil.copy2(GUIDE, image_root / "Install Guide.md")
            run("hdiutil", "create", "-format", "UDZO", "-fs", "APFS", "-volname", label,
                "-srcfolder", image_root, image, timeout=600)
            if args.mode == "production":
                run("codesign", "--sign", args.identity, "--timestamp", image)
                signature(image, args.team_id)
                metadata["dmg_notarization"] = notarize(image, "dmg", args, logs)
                run("xcrun", "stapler", "staple", image)
                run("xcrun", "stapler", "validate", image)
                run("spctl", "--assess", "--type", "open", "--context", "context:primary-signature", "--verbose=2", image)
                metadata["notarized"] = True
            verify_dmg(image, output.parent, expected, GUIDE, args.mode == "production")
            metadata.update(label=label, packaged_at=datetime.now(timezone.utc).isoformat(),
                            assets=[{"name": p.name, "bytes": p.stat().st_size, "sha256": sha256(p)} for p in (archive, image)],
                            verification={"zip_round_trip": True, "readonly_dmg_round_trip": True,
                                          "official_spatial_unchanged": True,
                                          "official_httpfs_unchanged": True,
                                          "clean_mac_gatekeeper_install": "pending", "production_runtime_journey": "pending"})
            manifest = artifacts / "release-manifest.json"
            json_write(manifest, metadata)
            (artifacts / "SHA256SUMS").write_text("".join(f"{sha256(p)}  {p.name}\n" for p in (archive, image, manifest)))
            require(not output.exists() and not output.is_symlink(), f"Refusing to overwrite {output}")
            promote(artifacts, output)
            print(json.dumps({"output": str(output), "label": label, "notarized": metadata["notarized"],
                              "pending": metadata["pending"]}, indent=2))
        except BaseException:
            # Keep diagnostic text, never partial ZIP/DMG/app assets. Logs are
            # generated artifacts, not per-issue repository evidence documents.
            retained = Path(tempfile.mkdtemp(prefix=f".{output.name}-failed-", dir=output.parent))
            for path in logs.iterdir():
                if path.is_file():
                    shutil.copy2(path, retained / path.name)
            print(f"No artifacts promoted. Diagnostic logs: {retained}", file=sys.stderr)
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=["internal", "production"], required=True)
    parser.add_argument("--version", default=VERSION)
    parser.add_argument("--app", type=Path, default=ROOT / "app/build/Build/Products/Release" / APP_NAME)
    parser.add_argument("--output", type=Path, required=True, help="New directory; promoted only after every check succeeds")
    parser.add_argument("--native-prefix", type=Path, default=ROOT / "deps/downloads/preview/install")
    parser.add_argument("--native-archives", type=Path, default=ROOT / "deps/downloads/preview")
    parser.add_argument("--notice-cache", type=Path, default=ROOT / "deps/downloads/preview/license-sources")
    parser.add_argument("--spatial-extension", type=Path,
                        default=ROOT / "deps/downloads" / f"duckdb-{PREVIEW.DUCKDB_VERSION}/extensions/spatial.duckdb_extension",
                        help="Existing exact pinned official payload; this wrapper never downloads it")
    parser.add_argument("--httpfs-extension", type=Path,
                        default=ROOT / "deps/downloads" / f"duckdb-{PREVIEW.DUCKDB_VERSION}/extensions/httpfs.duckdb_extension",
                        help="Existing exact pinned official httpfs payload (#340); never downloaded here")
    parser.add_argument("--identity", help="Owner's explicit Developer ID Application signing identity")
    parser.add_argument("--team-id", help="Owner's explicit ten-character Team ID")
    parser.add_argument("--keychain-profile", help="Owner-prepared notarytool profile; never a password or private key")
    try:
        package(parser.parse_args())
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, plistlib.InvalidFileException) as error:
        parser.exit(1, f"Beta packaging failed: {error}\n")


if __name__ == "__main__":
    main()
