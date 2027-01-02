#!/usr/bin/env python3
"""Prepare the immutable bundled sample before building/signing the app.

Sample generation requires verified local inputs. Only --fetch-inputs opts into
acquiring the USGS source; the running app never does. Cargo uses the normal
build dependency cache independently of sample-data acquisition.
Generated packages/data stay under app/build, outside Git.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
BUILD = ROOT / "app/build"
DESTINATION = BUILD / "SampleResources/Samples"
INPUTS = ROOT / "testdata/downloads/tetons"


def fixture_helpers():
    spec = importlib.util.spec_from_file_location(
        "beta_tetons_fetch", ROOT / "testdata/tetons/fetch.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def digest(path: Path) -> str:
    value = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            value.update(chunk)
    return value.hexdigest()


def current_outputs() -> bool:
    try:
        hashes = json.loads((DESTINATION / "SHA256SUMS.json").read_text())
        return bool(hashes) and all(digest(DESTINATION / name) == expected
                                    for name, expected in hashes.items())
    except (ValueError, OSError):
        return False


def verify_inputs(fetch) -> None:
    # Content and raster metadata are checked, rather than qualifying the
    # installed GDAL version. Any different derived bytes fail closed.
    # A release build points GDAL_DATA and PROJ_DATA at the app's own data,
    # which the command-line tools used here cannot read if their PROJ is newer.
    release_data = {name: os.environ.pop(name) for name in ("GDAL_DATA", "PROJ_DATA")
                    if name in os.environ}
    try:
        fetch.verify_dem(fetch.manifest()["dem"], INPUTS)
        fetch.check_committed(json.loads(fetch.DERIVED.read_text()))
    finally:
        os.environ.update(release_data)


def fetch_inputs(fetch) -> None:
    pack = fetch.manifest()
    dem = pack["dem"]
    source = INPUTS / "sources" / dem["source_filename"]
    fetch.download(dem["source_url"], source, dem["source_bytes"],
                   dem["source_sha256"], pack["maximum_source_bytes"])
    window = INPUTS / dem["window_filename"]
    if not window.exists():
        with tempfile.TemporaryDirectory(prefix=".beta-dem-", dir=INPUTS) as temp:
            staged = Path(temp) / "window.tif"
            fetch.run(["gdal_translate", "--config", "GDAL_PAM_ENABLED", "NO",
                       "-of", "GTiff", "-ot", "Float32", "-co", "COMPRESS=NONE",
                       "-co", "TILED=NO", "-srcwin", *map(str, dem["srcwin"]),
                       str(source), str(staged)])
            fetch.verify_bytes(staged, dem["window_bytes"], dem["window_sha256"])
            staged.rename(window)
    verify_inputs(fetch)
    print("Pinned USGS sample inputs verified; generation needs no sample-data download.")


def prepare(profile: str, fetch) -> None:
    try:
        verify_inputs(fetch)
    except (ValueError, OSError) as error:
        raise ValueError(f"{error}\nPrepare inputs explicitly with: "
                         "python3 scripts/prepare-beta-sample.py --fetch-inputs") from error
    command = ["cargo", "build", "--manifest-path", str(ROOT / "engine/Cargo.toml"),
               "--workspace", "--example", "tetons_map"]
    if profile == "release":
        command.append("--release")
    # Cargo resolves .cargo/config.toml from its working directory, including
    # this repository's deployment target and native dependency build flags.
    subprocess.run(command, cwd=ROOT / "engine", check=True)
    executable = ROOT / f"engine/target/{profile}/examples/tetons_map"
    dependencies = [executable, Path(__file__), ROOT / "app/Resources/SampleNotices.txt",
                    ROOT / "docs/qa/tetons-fixture/rivers-style.json",
                    *sorted((ROOT / "testdata/tetons").glob("*.json")),
                    *sorted((ROOT / "testdata/tetons").glob("*.geojson"))]
    # macOS can strip DYLD_* as make launches Python. The debug fixture and
    # the test runner must record and load the same PROJ runtime.
    env = os.environ.copy()
    if profile == "debug" and env.get("TEST_RUNNER_DYLD_LIBRARY_PATH"):
        env["DYLD_LIBRARY_PATH"] = env["TEST_RUNNER_DYLD_LIBRARY_PATH"]
    inputs = [digest(path) for path in dependencies]
    inputs.append(env.get("DYLD_LIBRARY_PATH", ""))
    key = hashlib.sha256("\n".join(inputs).encode()).hexdigest()
    stamp = DESTINATION / "build-key.txt"
    if (DESTINATION / "Tetons.bcarto/manifest.json").is_file() and stamp.is_file() and stamp.read_text().strip() == key and current_outputs():
        print("Bundled Tetons sample is current.")
        return
    BUILD.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="beta-sample-", dir=BUILD) as temp:
        staging = Path(temp)
        generated = staging / "generated"
        subprocess.run([str(executable), str(generated)], check=True, env=env)
        samples = staging / "Samples"
        samples.mkdir()
        shutil.move(generated / "tetons.bcarto", samples / "Tetons.bcarto")
        shutil.move(generated / "tetons-relief.png", samples / "Tetons Reference.png")
        shutil.move(generated / "tetons-relief.svg", samples / "Tetons Reference.svg")
        for name in ("sources.json", "derived.json"):
            shutil.copy2(ROOT / "testdata/tetons" / name, samples / name)
        shutil.copy2(ROOT / "app/Resources/SampleNotices.txt", samples / "Notices.txt")
        # Managed source paths must remain relative; a developer's checkout is
        # never a required input on a tester's Mac.
        project = (samples / "Tetons.bcarto/project.json").read_text()
        if str(ROOT) in project or '"linked_file"' in project:
            raise ValueError("bundled sample contains a developer path or linked input")
        hashes = {str(path.relative_to(samples)): digest(path)
                  for path in sorted(samples.rglob("*")) if path.is_file()}
        (samples / "SHA256SUMS.json").write_text(json.dumps(hashes, indent=2) + "\n")
        (samples / "build-key.txt").write_text(key + "\n")
        DESTINATION.parent.mkdir(parents=True, exist_ok=True)
        if DESTINATION.exists():
            shutil.rmtree(DESTINATION)
        samples.rename(DESTINATION)
    print(f"Bundled sample and reference exports prepared: {DESTINATION}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fetch-inputs", action="store_true",
                        help="explicit network opt-in for pinned build-time USGS data")
    parser.add_argument("--profile", choices=("debug", "release"), default="debug")
    args = parser.parse_args()
    try:
        fetch = fixture_helpers()
        if args.fetch_inputs:
            fetch_inputs(fetch)
        else:
            prepare(args.profile, fetch)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Beta sample preparation failed: {error}\n")


if __name__ == "__main__":
    main()
