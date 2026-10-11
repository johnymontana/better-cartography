#!/usr/bin/env python3
"""Explicit, bounded acquisition and reference generation for terrain fixtures.

No arguments lists recipes without accessing the network. Verification and
reference generation never download data. All generated files are ignored.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.request

HERE = Path(__file__).resolve().parent
DEFAULT_ROOT = HERE.parent / "downloads" / "terrain"


def digest(path: Path) -> str:
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
    return result.hexdigest()


def verify_bytes(path: Path, size: int, checksum: str) -> None:
    if not path.is_file():
        raise ValueError(f"required fixture is absent: {path}; run --fetch explicitly")
    if path.stat().st_size != size or digest(path) != checksum:
        raise ValueError(f"fixture identity mismatch: {path}; inspect/remove it explicitly")


def download(url: str, destination: Path, size: int, checksum: str,
             maximum: int, opener=urllib.request.urlopen) -> None:
    """Publish only a fully downloaded, size-bounded, checksum-matching file."""
    if not url.startswith("https://") or size <= 0 or size > maximum:
        raise ValueError("download must use HTTPS and fit the declared byte budget")
    if destination.exists():
        verify_bytes(destination, size, checksum)
        return
    destination.parent.mkdir(parents=True, exist_ok=True)
    fd, name = tempfile.mkstemp(prefix=".terrain-", dir=destination.parent)
    temporary = Path(name)
    try:
        with os.fdopen(fd, "wb") as output, opener(url, timeout=60) as response:
            if not response.geturl().startswith("https://"):
                raise ValueError("download redirected away from HTTPS")
            length = response.headers.get("Content-Length")
            if length is not None and int(length) != size:
                raise ValueError("source Content-Length changed")
            count = 0
            while chunk := response.read(min(1024 * 1024, size + 1 - count)):
                count += len(chunk)
                if count > size:
                    raise ValueError("source exceeded its pinned byte budget")
                output.write(chunk)
        verify_bytes(temporary, size, checksum)
        # No concurrent fixture writers are expected. Never overwrite an existing
        # source, including one published by another invocation while downloading.
        os.link(temporary, destination)
    finally:
        temporary.unlink(missing_ok=True)


def run(command: list[str]) -> str:
    return subprocess.check_output(command, text=True, stderr=subprocess.PIPE)


def require_gdal(version: str) -> str:
    installed = run(["gdalinfo", "--version"]).strip()
    if installed.split()[:2] != ["GDAL", version]:
        raise ValueError(f"reference recipes pin GDAL {version}; installed: {installed}")
    return installed


def validate_metadata(info: dict, dimensions: list[int], affine: list[float]) -> None:
    if info["size"] != dimensions or len(info["bands"]) != 1:
        raise ValueError("fixture dimensions or band count changed")
    if len(info["geoTransform"]) != 6 or any(
        not math.isfinite(value) or not math.isclose(value, expected, abs_tol=1e-11, rel_tol=0)
        for value, expected in zip(info["geoTransform"], affine)
    ):
        raise ValueError("fixture affine changed (including pixel-centre alignment)")
    band = info["bands"][0]
    if band["type"] != "Float32" or "noDataValue" in band:
        raise ValueError("fixture scalar type or nodata declaration changed")


def verify_raster(path: Path, size: int, checksum: str,
                  dimensions: list[int], affine: list[float], crs: str) -> None:
    verify_bytes(path, size, checksum)
    validate_metadata(json.loads(run(["gdalinfo", "-json", str(path)])), dimensions, affine)
    if run(["gdalsrsinfo", "-o", "epsg", str(path)]).strip() != crs:
        raise ValueError(f"fixture CRS changed: {path}")


def verify_fixture(recipe: dict, root: Path) -> None:
    verify_raster(root / "sources" / recipe["source_filename"], recipe["source_bytes"],
                  recipe["source_sha256"], recipe["source_dimensions"],
                  recipe["source_affine"], recipe["source_crs"])
    verify_raster(root / recipe["window_filename"], recipe["window_bytes"],
                  recipe["window_sha256"], recipe["srcwin"][2:],
                  recipe["window_affine"], recipe["source_crs"])


def acquire(recipe: dict, manifest: dict, root: Path) -> None:
    require_gdal(manifest["gdal_reference_version"])
    source = root / "sources" / recipe["source_filename"]
    download(recipe["source_url"], source, recipe["source_bytes"], recipe["source_sha256"],
             manifest["maximum_source_bytes"])
    target = root / recipe["window_filename"]
    if not target.exists():
        with tempfile.TemporaryDirectory(prefix=".terrain-window-", dir=root) as directory:
            temporary = Path(directory) / "window.tif"
            run(["gdal_translate", "--config", "GDAL_PAM_ENABLED", "NO", "-of", "GTiff",
                 "-ot", "Float32", "-co", "COMPRESS=NONE", "-co", "TILED=NO", "-srcwin",
                 *map(str, recipe["srcwin"]), str(source), str(temporary)])
            verify_bytes(temporary, recipe["window_bytes"], recipe["window_sha256"])
            os.link(temporary, target)
    verify_fixture(recipe, root)


def reference_commands(recipe: dict, root: Path, output: Path) -> list[list[str]]:
    """Warp references are diagnostic; never an oracle for RasterIO cubic edges."""
    dem = output / "dem.tif"
    common = ["--config", "GDAL_PAM_ENABLED", "NO", "--config", "PROJ_NETWORK", "OFF"]
    return [
        ["gdalwarp", *common, "-overwrite", "-of", "GTiff", "-ot", "Float32", "-r", "cubic",
         "-et", "0", "-ovr", "NONE", "-wm", "64", "-wo", "NUM_THREADS=1",
         "-t_srs", recipe["reference_processing_crs"], "-te", *map(str, recipe["reference_extent"]),
         "-ts", *map(str, recipe["reference_dimensions"]), "-dstnodata", "nan",
         str(root / recipe["window_filename"]), str(dem)],
        # Horn, one light, azimuth clockwise from north. Default edge/nodata
        # handling; deliberately omit -compute_edges and multidirectional mode.
        ["gdaldem", "hillshade", *common, "-of", "GTiff", "-alg", "Horn", "-az", "315",
         "-alt", "45", "-z", "1", "-s", "1", str(dem), str(output / "hillshade.tif")],
        ["gdal_contour", *common, "-f", "GeoJSON", "-i", "100", "-off", "0",
         "-a", "elevation", str(dem), str(output / "contours.geojson")],
    ]


def references(recipe: dict, manifest: dict, root: Path) -> None:
    version = require_gdal(manifest["gdal_reference_version"])
    build = run(["gdalinfo", "--build"])
    expected_proj = f"PROJ_RUNTIME_VERSION={manifest['proj_reference_version']}"
    if expected_proj not in build.splitlines():
        raise ValueError(f"reference recipe requires {expected_proj}")
    verify_fixture(recipe, root)
    target = root / "references" / recipe["id"]
    target.parent.mkdir(parents=True, exist_ok=True)
    if target.exists():
        raise ValueError(f"reference directory already exists; inspect/remove explicitly: {target}")
    with tempfile.TemporaryDirectory(prefix=".terrain-reference-", dir=target.parent) as directory:
        output = Path(directory) / "output"
        output.mkdir()
        commands = reference_commands(recipe, root, output)
        for command in commands:
            run(command)
        record = {"fixture_id": recipe["id"], "gdal": version, "gdal_build": build,
                  "window_sha256": recipe["window_sha256"], "commands": commands,
                  "raster_metadata": json.loads(run(["gdalinfo", "-json", str(output / "dem.tif")])),
                  "files": {p.name: digest(p) for p in sorted(output.iterdir())}}
        (output / "reference.json").write_text(json.dumps(record, indent=2) + "\n")
        output.rename(target)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--fetch", nargs="+", metavar="ID", help="explicit network opt-in; IDs or all")
    mode.add_argument("--verify", nargs="+", metavar="ID", help="required offline identity checks")
    mode.add_argument("--references", nargs="+", metavar="ID", help="offline GDAL diagnostic outputs")
    parser.add_argument("--root", type=Path, default=DEFAULT_ROOT)
    args = parser.parse_args()
    manifest = json.loads((HERE / "sources.json").read_text())
    selected = args.fetch or args.verify or args.references
    if selected is None:
        for recipe in manifest["fixtures"]:
            print(f'{recipe["id"]}: {recipe["region"]} ({recipe["source_bytes"]} source bytes)')
        return
    known = {r["id"]: r for r in manifest["fixtures"]}
    if selected == ["all"]:
        selected = list(known)
    if any(value not in known for value in selected):
        parser.error("use known fixture IDs or 'all' alone")
    try:
        for name in dict.fromkeys(selected):
            recipe = known[name]
            if args.fetch:
                acquire(recipe, manifest, args.root)
            elif args.references:
                references(recipe, manifest, args.root)
            else:
                verify_fixture(recipe, args.root)
            print(f"verified {name}")
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"terrain fixture check failed: {error}\n")


if __name__ == "__main__":
    main()
