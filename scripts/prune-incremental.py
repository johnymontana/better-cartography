#!/usr/bin/env python3
"""Keep the newest N incremental-compilation directories, workspace artifact sets per crate and
test or binary executables per name in a Cargo target.

Cargo names them <crate>-<hash>, one per (branch, feature set, profile) that ever built
there; only the current branch's are reused. On a persistent CI runner they were 22 GB of
a 53 GB cache after one day (#832 follow-up), and the integration-test binaries with their
object files another 45 GB of 77 a week later. Usage: prune-incremental.py TARGET --keep N
"""
import argparse
import shutil
import sys
from pathlib import Path


import re

# Workspace crates are rebuilt on every run; only their newest artifact sets are reused.
# External dependencies in deps/ are what keep the second run fast and are never touched.
WORKSPACE = re.compile(r"^(?:lib)?(carto(?:_[a-z0-9]+)?|uniffi_bindgen)-([0-9a-f]{16})(?:[.-].*)?$")
# Test and binary executables of workspace crates (an integration test per tests/*.rs, the
# unit-test binary of every crate, the CLI) are also rebuilt on every run, under a new hash
# per branch, and their names are not crate names. They are the extensionless executables in
# deps/ (external crates never put executables there) plus every companion that shares the
# hash (.d, .dSYM, the .o files kept beside them); on a persistent runner they were 40 GB
# of a 77 GB cache after one day.
HASHED = re.compile(r"^(.+?)-([0-9a-f]{16})(\..*)?$")


def mtime(path: Path) -> float:
    # A file can vanish between listing and stat: a build or another prune in the same
    # target removed it. It then counts as oldest, and removing it again is a no-op.
    try:
        return path.stat().st_mtime
    except OSError:
        return 0.0


def executable_sets(deps: Path) -> dict[str, dict[str, list[Path]]]:
    sets: dict[str, dict[str, list[Path]]] = {}
    for entry in deps.iterdir():
        match = HASHED.match(entry.name)
        if not match or WORKSPACE.match(entry.name):
            continue
        name, digest, _ = match.groups()
        executable = deps / f"{name}-{digest}"
        # Only whole sets with their executable: a companion whose executable is already
        # gone, or the .rmeta and .d that clippy leaves for a test target, is small and is
        # left alone rather than risk a dependency's file.
        try:
            if not (executable.is_file() and executable.stat().st_mode & 0o111):
                continue
        except OSError:
            continue
        sets.setdefault(name, {}).setdefault(digest, []).append(entry)
    return sets


def prune(target: Path, keep: int) -> list[Path]:
    removed = []
    for profile in target.iterdir() if target.is_dir() else []:
        incremental = profile / "incremental"
        if incremental.is_dir():
            by_crate: dict[str, list[Path]] = {}
            for entry in incremental.iterdir():
                if entry.is_dir():
                    by_crate.setdefault(entry.name.rsplit("-", 1)[0], []).append(entry)
            for entries in by_crate.values():
                entries.sort(key=mtime, reverse=True)
                for stale in entries[keep:]:
                    shutil.rmtree(stale, ignore_errors=True)
                    removed.append(stale)
        # Example binaries (the schemas and capabilities generators) are hashed per branch too.
        examples = profile / "examples"
        if examples.is_dir():
            for hashes in executable_sets(examples).values():
                ordered = sorted(hashes.values(), key=lambda files: max(mtime(f) for f in files), reverse=True)
                for files in ordered[keep:]:
                    for stale in files:
                        if stale.is_dir():
                            shutil.rmtree(stale, ignore_errors=True)
                        else:
                            stale.unlink(missing_ok=True)
                        removed.append(stale)
        deps = profile / "deps"
        if deps.is_dir():
            # One artifact set per (crate, metadata hash): the rlib, the test binary, its
            # .d file and every .o kept beside them share the hash.
            sets: dict[str, dict[str, list[Path]]] = {}
            for entry in deps.iterdir():
                match = WORKSPACE.match(entry.name)
                if match:
                    sets.setdefault(match.group(1), {}).setdefault(match.group(2), []).append(entry)
            for name, hashes in executable_sets(deps).items():
                sets.setdefault(f"bin:{name}", {}).update(hashes)
            for hashes in sets.values():
                ordered = sorted(hashes.values(), key=lambda files: max(mtime(f) for f in files), reverse=True)
                for files in ordered[keep:]:
                    for stale in files:
                        if stale.is_dir():
                            shutil.rmtree(stale, ignore_errors=True)
                        else:
                            stale.unlink(missing_ok=True)
                        removed.append(stale)
    return removed


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("target", type=Path)
    parser.add_argument("--keep", type=int, default=3)
    args = parser.parse_args()
    removed = prune(args.target, max(1, args.keep))
    print(f"pruned {len(removed)} stale incremental directories and artifacts under {args.target}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
