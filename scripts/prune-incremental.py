#!/usr/bin/env python3
"""Keep the newest N incremental-compilation directories per crate in a Cargo target.

Cargo names them <crate>-<hash>, one per (branch, feature set, profile) that ever built
there; only the current branch's are reused. On a persistent CI runner they were 22 GB of
a 53 GB cache after one day (#832 follow-up). Usage: prune-incremental.py TARGET --keep N
"""
import argparse
import shutil
import sys
from pathlib import Path


def prune(target: Path, keep: int) -> list[Path]:
    removed = []
    for profile in target.iterdir() if target.is_dir() else []:
        incremental = profile / "incremental"
        if not incremental.is_dir():
            continue
        by_crate: dict[str, list[Path]] = {}
        for entry in incremental.iterdir():
            if entry.is_dir():
                by_crate.setdefault(entry.name.rsplit("-", 1)[0], []).append(entry)
        for entries in by_crate.values():
            entries.sort(key=lambda e: e.stat().st_mtime, reverse=True)
            for stale in entries[keep:]:
                shutil.rmtree(stale, ignore_errors=True)
                removed.append(stale)
    return removed


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("target", type=Path)
    parser.add_argument("--keep", type=int, default=3)
    args = parser.parse_args()
    removed = prune(args.target, max(1, args.keep))
    print(f"pruned {len(removed)} stale incremental directories under {args.target}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
