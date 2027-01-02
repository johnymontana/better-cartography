#!/usr/bin/env python3
"""Check the native source pins, and that CI tests the PROJ the apps ship (PL-04)."""

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def check(manifest, action):
    parts = manifest["components"]
    mac = manifest["macos"]
    different = parts.keys() ^ mac["components"].keys()
    if different:
        raise ValueError(f"components without macOS or iOS options: {sorted(different)}")
    for name, part in parts.items():
        if not re.fullmatch(r"[0-9a-f]{64}", part["sha256"]):
            raise ValueError(f"{name}: invalid source SHA-256")
        for options in (manifest["cmake"] + part["cmake"], mac["cmake"] + mac["components"][name]):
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
            (ROOT / ".github/actions/native-dependencies/action.yml").read_text(),
        )
    except (KeyError, OSError, TypeError, ValueError) as error:
        raise SystemExit(f"native pins: {error}")
    print("native pins: sources and CI agree")
