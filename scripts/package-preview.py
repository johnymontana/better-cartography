#!/usr/bin/env python3
"""Package a verified local Release build without modifying the build product."""

import argparse
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parent.parent


def run(*args, **kwargs):
    return subprocess.run([str(arg) for arg in args], check=True, **kwargs)


def output(*args):
    return subprocess.check_output([str(arg) for arg in args], text=True).strip()


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def preview_readme(version, explicit_path):
    path = (explicit_path or ROOT / f"docs/releases/{version}.md").resolve()
    require(path.is_file(), f"Preview installation guide is missing: {path}")
    return path


def model_bundle_module():
    """scripts/model-catalog/bundle.py (#503), loaded by path: its directory is not a package."""
    spec = importlib.util.spec_from_file_location("model_bundle", ROOT / "scripts/model-catalog/bundle.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def model_bundle_inputs(module):
    """The shipped catalog and the committed notice pins the offline bundle is built from."""
    return json.loads(module.CATALOG.read_text()), json.loads(module.NOTICE_PINS.read_text())


def write_model_bundle(module, catalog, pins, source_store, destination):
    """Build the offline model bundle directory beside the app archive and return its
    `release-manifest.json` record. The bundle is a directory, not a GitHub asset."""
    try:
        module.build_model_bundle(catalog, source_store, destination, module.NOTICES, notice_pins=pins)
    except module.BundleError as error:
        raise ValueError("Offline model bundle refused: " + "; ".join(error.problems)) from error
    return module.bundle_record(destination.name, destination, catalog)


def package(args):
    require(re.fullmatch(r"\d+\.\d+\.\d+-[0-9A-Za-z.-]+", args.version), "Use an explicit prerelease version, e.g. 0.2.0-m2")
    readme = preview_readme(args.version, args.readme)
    require(output("uname", "-m") == "arm64", "Package on an Apple silicon Mac")
    require(not output("git", "-C", ROOT, "status", "--porcelain", "--untracked-files=normal"),
            "Commit source changes before packaging")
    commit = output("git", "-C", ROOT, "rev-parse", "--verify", f"{args.source_commit or 'HEAD'}^{{commit}}")
    run("git", "-C", ROOT, "diff", "--exit-code", commit, "HEAD")
    build = json.loads((ROOT / "app/build/PreviewBuild.json").read_text())
    run("git", "-C", ROOT, "diff", "--exit-code", build["source_commit"], commit, "--", "app", "engine", "vendor")
    require(sha256(ROOT / "engine/Cargo.lock") == build["cargo_lock_sha256"], "Cargo lockfile differs from the Release build")
    resolved = ROOT / "app/BetterCartography.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved"
    require(json.loads(resolved.read_text())["pins"] == build["swift_packages"],
            "Swift package pins differ from the Release build")
    app = args.app.resolve()
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    executable = app / "Contents/MacOS" / info["CFBundleExecutable"]
    require(build["configuration"] == "Release" and build["architecture"] == "arm64", "A Release arm64 build is required")
    require(build["duckdb"]["linked_extensions"] == ["core_functions", "json", "parquet", "spatial"],
            "The engine must be built with DuckDB's extensions linked in (scripts/build-preview.sh)")
    require(sha256(executable) == build["executable_sha256"], "App executable differs from the recorded Release build")
    require(output("lipo", "-archs", executable) == "arm64", "Unexpected app architecture")
    require(info["CFBundleShortVersionString"] == args.version.split("-", 1)[0], "App version and release version differ")
    require(info["LSMinimumSystemVersion"] == "27.0", "Unexpected minimum macOS version")
    destination = args.output.resolve()
    destination.mkdir(parents=True, exist_ok=True)
    basename = f"Better-Cartography-{args.version}-macos-arm64"
    archive = destination / f"{basename}.zip"
    checksum = destination / "SHA256SUMS"
    metadata_path = destination / "release-manifest.json"
    for target in (archive, checksum, metadata_path):
        require(not target.exists(), f"Refusing to overwrite {target}; use a new output directory")
    models = None
    if args.model_bundle:
        # Checked before the app is packaged, so a store without verified weights fails fast.
        module = model_bundle_module()
        catalog, pins = model_bundle_inputs(module)
        bundle_dir = destination / f"Better-Cartography-{args.version}-models"
        require(not bundle_dir.exists(), f"Refusing to overwrite {bundle_dir}; use a new output directory")
        try:
            module.build_model_bundle(catalog, args.models_source, bundle_dir, module.NOTICES,
                                      notice_pins=pins, check_only=True)
        except module.BundleError as error:
            raise ValueError("Offline model bundle refused: " + "; ".join(error.problems)) from error
        models = (module, catalog, pins, bundle_dir)
    with tempfile.TemporaryDirectory(prefix="preview-stage-", dir=destination) as directory:
        staging = Path(directory)
        staged_app = staging / "Better Cartography.app"
        run("ditto", app, staged_app)
        run("python3", ROOT / "scripts/bundle-preview-native.py", "--app", staged_app,
            "--prefix", args.native_prefix.resolve())
        resources = staged_app / "Contents/Resources"
        notices = resources / "licenses"
        notices.mkdir(exist_ok=True)
        for source, name in ((ROOT / "LICENSE", "Engine-APACHE-2.0.txt"),
                             (ROOT / "NOTICE", "Engine-NOTICE.txt"),
                             (ROOT / "app/LICENSE", "Application-LICENSE.txt")):
            shutil.copy2(source, notices / name)
        run("python3", ROOT / "scripts/collect-preview-licenses.py", "--output", notices,
            "--cache", args.notice_cache.resolve())
        shutil.copy2(readme, resources / "Preview-Readme.md")
        info["CartoBundledRuntime"] = True
        (staged_app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
        metadata = dict(version=args.version, tag=f"v{args.version}", source_commit=commit,
                        build_source_commit=build["source_commit"], configuration="Release",
                        application_build=info["CFBundleVersion"],
                        architecture="arm64", minimum_macos="27.0", signing="ad-hoc",
                        notarized=False, built_at=datetime.now(timezone.utc).isoformat(),
                        toolchain=dict(xcode=build["xcode"], rustc=build["rustc"]),
                        swift_packages=build["swift_packages"], cargo_lock_sha256=build["cargo_lock_sha256"],
                        duckdb=build["duckdb"])
        metadata["readme_sha256"] = sha256(resources / "Preview-Readme.md")
        (resources / "ReleaseMetadata.json").write_text(json.dumps(metadata, indent=2) + "\n")
        # Sign individual relocated dylibs before sealing the app; never use
        # codesign --deep to sign.
        for library in sorted((staged_app / "Contents/Frameworks").glob("*.dylib")):
            if not library.is_symlink():
                run("codesign", "--force", "--sign", "-", "--timestamp=none", library)
        # An internal ad-hoc build has no Team ID for hardened runtime's library
        # validation. Production Developer ID signing/notarization is separate.
        run("codesign", "--force", "--sign", "-", "--timestamp=none", staged_app)
        run("codesign", "--verify", "--deep", "--strict", staged_app)
        run("python3", ROOT / "scripts/bundle-preview-native.py", "--app", staged_app, "--verify-only")
        pending_archive = staging / archive.name
        run("ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", staged_app, pending_archive)
        # Re-extract the actual downloadable bytes and validate the sealed bundle.
        extracted = staging / "extracted"
        run("ditto", "-x", "-k", pending_archive, extracted)
        run("codesign", "--verify", "--deep", "--strict", extracted / staged_app.name)
        metadata["asset"] = dict(name=archive.name, bytes=pending_archive.stat().st_size,
                                 sha256=sha256(pending_archive))
        require(metadata["asset"]["bytes"] < 2 * 1024**3, "Asset exceeds GitHub's 2 GiB limit")
        pending_archive.replace(archive)
        if models is not None:
            module, catalog, pins, bundle_dir = models
            metadata["models_bundle"] = write_model_bundle(module, catalog, pins, args.models_source.resolve(), bundle_dir)
        metadata_path.write_text(json.dumps(metadata, indent=2) + "\n")
        checksum.write_text(f"{metadata['asset']['sha256']}  {archive.name}\n")
    print(json.dumps(metadata, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--app", type=Path, default=ROOT / "app/build/Build/Products/Release/Better Cartography.app")
    parser.add_argument("--native-prefix", type=Path, default=ROOT / "deps/native/out/macosx/prefix")
    parser.add_argument("--notice-cache", type=Path, default=ROOT / "deps/downloads/preview/license-sources")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--readme", type=Path,
                        help="Installation guide to embed; defaults to docs/releases/<version>.md")
    parser.add_argument("--source-commit", help="Equivalent integrated commit to identify in release metadata")
    parser.add_argument("--model-bundle", action="store_true",
                        help="Also write the offline model bundle directory (#503) from --models-source")
    parser.add_argument("--models-source", type=Path,
                        default=Path.home() / "Library/Application Support/Better Cartography/Models",
                        help="Model store holding the catalog's verified snapshots (default: the app's)")
    args = parser.parse_args()
    try:
        package(args)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Packaging failed: {error}\n")


if __name__ == "__main__":
    main()
