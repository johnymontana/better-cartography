#!/usr/bin/env python3
"""Compare the iOS source pins with the Mac preview and CI bottle (PL-04)."""

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def check(manifest, preview, action):
    parts = manifest["components"]
    mac = {"gdal": preview["gdal"], **preview["homebrew"]}
    different = parts.keys() ^ mac.keys()
    if different:
        raise ValueError(f"components missing from native or preview pins: {sorted(different)}")
    for name, part in parts.items():
        # Homebrew's _N counts rebuilds of the same upstream sources.
        version = re.sub(r"_\d+$", "", mac[name]["version"])
        if part["version"] != version:
            raise ValueError(f"{name}: native {part['version']}, preview {version}")
        if not re.fullmatch(r"[0-9a-f]{64}", part["sha256"]):
            raise ValueError(f"{name}: invalid source SHA-256")
        options = manifest["cmake"] + part["cmake"]
        floors = [s for s in options if s.startswith("CMAKE_OSX_DEPLOYMENT_TARGET")]
        if floors != ["CMAKE_OSX_DEPLOYMENT_TARGET={deployment_target}"]:
            raise ValueError(f"{name}: CMake must use the shared deployment_target")

    # Check the install condition, brew filename and both runtime assertions.
    proj = parts["proj"]["version"]
    for pattern in (
        r'\$\(pkg-config --modversion proj\)" != (\S+)',
        r'/proj--([0-9]+(?:\.[0-9]+)+)\.',
        r'\$\(pkg-config --modversion proj\)" = (\S+)',
        r"PROJ_RUNTIME_VERSION=([^']+)'",
    ):
        if re.findall(pattern, action) != [proj]:
            raise ValueError(f"CI must install and verify PROJ {proj}")
    hashes = re.findall(r"^ *sha=([0-9a-f]{64})$", action, re.MULTILINE)
    if hashes != [manifest["proj_db"]["bottle_sha256"]]:
        raise ValueError("PROJ bottle SHA-256 differs from CI or is missing")


if __name__ == "__main__":
    try:
        check(
            json.loads((ROOT / "deps/native/manifest.json").read_text()),
            json.loads((ROOT / "deps/preview/native-dependencies.json").read_text()),
            (ROOT / ".github/actions/native-dependencies/action.yml").read_text(),
        )
    except (KeyError, OSError, TypeError, ValueError) as error:
        raise SystemExit(f"native pins: {error}")
    print("native pins: preview and CI agree")
