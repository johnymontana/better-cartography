#!/usr/bin/env python3
"""Verify the compiled terrain Metal payload survives engine packaging.

Both static (app) and dynamic (UniFFI/CLI inspection) libraries must contain the
same complete metallib produced by this Cargo profile. mmap avoids copying the
large static engine archive into Python's heap. No GPU or working-directory
resource lookup is involved.
"""
import argparse
import hashlib
import json
import mmap
from pathlib import Path


def embedded(library: Path, payload: bytes) -> bool:
    with library.open("rb") as source:
        if not library.stat().st_size:
            return False
        with mmap.mmap(source.fileno(), 0, access=mmap.ACCESS_READ) as mapped:
            return mapped.find(payload) >= 0


def verify(target: Path) -> dict:
    libraries = [target / "libcarto_ffi.a", target / "libcarto_ffi.dylib"]
    matches = {}
    for artifact in sorted((target / "build").glob("carto-terrain-*/out/terrain.metallib")):
        payload = artifact.read_bytes()
        if len(payload) <= 1024 or payload[:4] != b"MTLB":
            raise ValueError(f"invalid compiled terrain library: {artifact.name}")
        if all(embedded(library, payload) for library in libraries):
            digest = hashlib.sha256(payload).hexdigest()
            matches[digest] = {"sha256": digest, "bytes": len(payload)}
    if len(matches) != 1:
        raise ValueError(
            "expected one matching terrain metallib embedded in both engine libraries; "
            f"found {len(matches)}. Rebuild this Cargo profile before packaging."
        )
    return next(iter(matches.values()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path, help="Cargo profile directory, e.g. engine/target/debug")
    print(json.dumps(verify(parser.parse_args().target), sort_keys=True))
