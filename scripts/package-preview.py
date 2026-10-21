#!/usr/bin/env python3
"""Package a verified local Release build without modifying the build product."""

import argparse
from datetime import datetime, timezone
import gzip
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
DUCKDB_VERSION = "1.5.6"
DUCKDB_CRATE_VERSION = "1.10506.0"
SPATIAL_GZ_SHA256 = "a5f5ee0e73379ce7dcc7a8745cf199a0aea56726f82998af4386132fd1147249"
SPATIAL_SHA256 = "e326286e0ff4651680bfa2918fb22990fed50cb7d27d79dd21143ac7e74b0da9"
SPATIAL_URL = f"https://extensions.duckdb.org/v{DUCKDB_VERSION}/osx_arm64/spatial.duckdb_extension.gz"
# httpfs is loaded only by the isolated catalog provider connection (#340).
HTTPFS_GZ_SHA256 = "b9f9ca8e64d913a80d6666a370e0e518ee4cc8ecb9990a2b9d2273204d8caad4"
HTTPFS_SHA256 = "0cde1f5acd1970bfd414b11f5e945a1eddd8425e96e273f6411538d8fe3d951d"
HTTPFS_URL = f"https://extensions.duckdb.org/v{DUCKDB_VERSION}/osx_arm64/httpfs.duckdb_extension.gz"
# The official extensions the bundle ships, byte-identical: name -> (url, gz sha256, sha256).
EXTENSIONS = {
    "spatial": (SPATIAL_URL, SPATIAL_GZ_SHA256, SPATIAL_SHA256),
    "httpfs": (HTTPFS_URL, HTTPFS_GZ_SHA256, HTTPFS_SHA256),
}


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
    guides = {"0.1.0-m1": "m1-preview.md", "0.2.0-m2": "m2-preview.md"}
    require(explicit_path is not None or version in guides,
            "Use --readme to select the installation guide for this prerelease")
    path = (explicit_path if explicit_path is not None else ROOT / "docs/releases" / guides[version]).resolve()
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


def official_extension(name, existing=None):
    """Pin the official bytes of extension `name` (spatial, httpfs),
    including DuckDB's own extension signature."""
    import tomllib
    url, gz_sha256, expected = EXTENSIONS[name]
    lock = tomllib.loads((ROOT / "engine/Cargo.lock").read_text())
    actual = next(p["version"] for p in lock["package"] if p["name"] == "libduckdb-sys")
    require(actual == DUCKDB_CRATE_VERSION, f"Update and validate the {name} extension pin for this DuckDB version")
    if existing is not None:
        require(existing.is_file() and sha256(existing) == expected,
                f"Supplied {name} extension checksum mismatch")
        return existing.resolve()
    cache = ROOT / "deps/downloads" / f"duckdb-{DUCKDB_VERSION}" / "extensions"
    cache.mkdir(parents=True, exist_ok=True)
    extension = cache / f"{name}.duckdb_extension"
    if extension.exists():
        require(sha256(extension) == expected, f"Cached {name} extension checksum mismatch")
        return extension
    with tempfile.TemporaryDirectory(prefix=f"{name}-", dir=cache) as directory:
        archive = Path(directory) / f"{name}.gz"
        run("curl", "--fail", "--location", "--retry", "3", url, "--output", archive)
        require(sha256(archive) == gz_sha256, f"Downloaded {name} extension checksum mismatch")
        expanded = Path(directory) / f"{name}.duckdb_extension"
        with gzip.open(archive, "rb") as source, expanded.open("wb") as target:
            shutil.copyfileobj(source, target)
        require(sha256(expanded) == expected, f"Expanded {name} extension checksum mismatch")
        expanded.replace(extension)
    return extension


def spatial_extension(existing=None):
    return official_extension("spatial", existing)


def httpfs_extension(existing=None):
    return official_extension("httpfs", existing)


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
            "--prefix", args.native_prefix.resolve(), "--archives", args.native_archives.resolve())
        resources = staged_app / "Contents/Resources"
        duckdb = resources / "duckdb" / f"v{DUCKDB_VERSION}" / "osx_arm64"
        duckdb.mkdir(parents=True)
        bundled_extension = duckdb / "spatial.duckdb_extension"
        shutil.copy2(spatial_extension(args.spatial_extension), bundled_extension)
        bundled_httpfs = duckdb / "httpfs.duckdb_extension"
        shutil.copy2(httpfs_extension(args.httpfs_extension), bundled_httpfs)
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
                        spatial=dict(version=DUCKDB_VERSION, url=SPATIAL_URL, sha256=SPATIAL_SHA256),
                        httpfs=dict(version=DUCKDB_VERSION, url=HTTPFS_URL, sha256=HTTPFS_SHA256))
        metadata["readme_sha256"] = sha256(resources / "Preview-Readme.md")
        (resources / "ReleaseMetadata.json").write_text(json.dumps(metadata, indent=2) + "\n")
        # Sign individual relocated dylibs before sealing the app. The official
        # DuckDB extensions stay byte-identical; never use codesign --deep to sign.
        for library in sorted((staged_app / "Contents/Frameworks").glob("*.dylib")):
            if not library.is_symlink():
                run("codesign", "--force", "--sign", "-", "--timestamp=none", library)
        # An internal ad-hoc build has no Team ID for hardened runtime's library
        # validation. Production Developer ID signing/notarization is separate.
        run("codesign", "--force", "--sign", "-", "--timestamp=none", staged_app)
        run("codesign", "--verify", "--deep", "--strict", staged_app)
        require(sha256(bundled_extension) == SPATIAL_SHA256, "Packaging changed DuckDB's signed extension")
        require(sha256(bundled_httpfs) == HTTPFS_SHA256, "Packaging changed DuckDB's signed httpfs extension")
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
    parser.add_argument("--version", default="0.2.0-m2")
    parser.add_argument("--app", type=Path, default=ROOT / "app/build/Build/Products/Release/Better Cartography.app")
    parser.add_argument("--native-prefix", type=Path, default=ROOT / "deps/downloads/preview/install")
    parser.add_argument("--native-archives", type=Path, default=ROOT / "deps/downloads/preview",
                        help="Read-only manifest-pinned native notice archives")
    parser.add_argument("--notice-cache", type=Path, default=ROOT / "deps/downloads/preview/license-sources")
    parser.add_argument("--spatial-extension", type=Path,
                        help="Use existing exact official bytes without downloading or changing their cache")
    parser.add_argument("--httpfs-extension", type=Path,
                        help="Use existing exact official httpfs bytes without downloading")
    parser.add_argument("--output", type=Path, default=ROOT / "dist/0.2.0-m2")
    parser.add_argument("--readme", type=Path,
                        help="Installation guide to embed; defaults to the matching M1 or M2 guide")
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
