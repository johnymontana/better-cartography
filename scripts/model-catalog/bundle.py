#!/usr/bin/env python3
"""Build the offline model bundle (#503) from a local model store; never download.

The bundle is a directory the app's Models window imports (Import Bundle...), laid out as
`OfflineBundleImporter` and `DirectoryTransport` read it:

    <bundle>/model-bundle.json                       {"schema_version": 1, "catalog_pinned_at",
                                                      "entries": [{"id", "repo", "commit",
                                                                   "files": [{"path", "sha256", "bytes"}]}]}
    <bundle>/models--<org>--<name>/<commit>/<path>   every catalog file of every entry
    <bundle>/notices/<entry-id>/LICENSE, NOTICE      deps/preview/model-notices/<entry-id>/
    <bundle>/SHA256SUMS                              "<sha256>  <relative path>" per file

Every catalog file is read from the store's live snapshot,
`<store>/models--<org>--<name>/snapshots/<commit>/<path>` (symlinks into blobs/ resolved),
and must have the catalog's size and SHA-256; any mismatch, missing file, licence outside
the allowlist (Apache-2.0 only, #499) or notice whose SHA-256 differs from its pin refuses
the whole bundle before anything is copied. The bundle is assembled in a sibling
temporary directory and renamed into place, so a refused or interrupted run leaves no
partial bundle at the destination. Copies are hashed again before the rename.

    scripts/model-catalog/bundle.py --output DIR [--models DIR] [--catalog FILE] [--check]

`scripts/package-preview.py --model-bundle` calls `build_model_bundle` after packaging the
app. Weights are never written into the repository.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
CATALOG = ROOT / "app/Packages/CartoAgent/Sources/CartoAgent/Catalog/Resources/model-catalog.json"
NOTICES = ROOT / "deps/preview/model-notices"
NOTICE_PINS = ROOT / "deps/preview/model-notices.json"
DEFAULT_MODELS = Path.home() / "Library/Application Support/Better Cartography/Models"
MANIFEST_NAME = "model-bundle.json"
NOTICE_FILES = ("LICENSE", "NOTICE")
ALLOWED_SPDX = ("Apache-2.0",)


class BundleError(ValueError):
    """The bundle was refused; nothing was written at the destination."""

    def __init__(self, problems):
        self.problems = list(problems)
        super().__init__("; ".join(self.problems))


def sha256(path: Path) -> str:
    """Streamed; no `hashlib.file_digest`, so the macOS system Python (3.9) runs it too."""
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(8 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def repo_directory(repo: str) -> str:
    """`models--<org>--<name>`, as LocalModelStore and DirectoryTransport name it."""
    return "models--" + repo.replace("/", "--")


def safe_path(path: str) -> PurePosixPath:
    relative = PurePosixPath(path)
    if not path or relative.is_absolute() or any(part in ("", ".", "..") for part in path.split("/")):
        raise BundleError([f"unsafe catalog path: {path!r}"])
    return relative


def entry_fields(entry: dict) -> tuple[str, str, str]:
    reference = entry["reference"]
    return entry["id"], reference["repo"], reference["revision"]


def manifest_for(catalog: dict) -> dict:
    """Exactly `OfflineBundleImporter.manifest(for:catalogPinnedAt:)`, snake_case."""
    entries = []
    for entry in catalog["entries"]:
        entry_id, repo, commit = entry_fields(entry)
        entries.append({"id": entry_id, "repo": repo, "commit": commit,
                        "files": [{"path": f["path"], "sha256": f["sha256"], "bytes": f["bytes"]}
                                  for f in entry["files"]]})
    return {"schema_version": 1, "catalog_pinned_at": catalog["pinned_at"], "entries": entries}


def check_sources(catalog: dict, source_store: Path, notices: Path, allowed_spdx, notice_pins) -> tuple[list, list]:
    """Every problem that refuses the bundle, and the (source, relative destination,
    sha256, bytes) of every file it would copy."""
    problems, plan = [], []
    store = source_store.resolve()
    if not catalog.get("entries"):
        problems.append("the catalog has no entries")
    for entry in catalog.get("entries", []):
        entry_id, repo, commit = entry_fields(entry)
        spdx = entry.get("licence", {}).get("spdx")
        if spdx not in allowed_spdx:
            problems.append(f"{entry_id}: licence {spdx!r} is not redistributable (allowed: {', '.join(allowed_spdx)})")
            continue
        snapshot = source_store / repo_directory(repo) / "snapshots" / commit
        destination = PurePosixPath(repo_directory(repo)) / commit
        for file in entry["files"]:
            relative = safe_path(file["path"])
            source = snapshot / relative
            if not source.exists():
                problems.append(f"{entry_id}: {relative} is missing from {snapshot}")
                continue
            resolved = source.resolve()
            if not resolved.is_relative_to(store):
                problems.append(f"{entry_id}: {relative} resolves outside the model store")
                continue
            size = resolved.stat().st_size
            if size != file["bytes"]:
                problems.append(f"{entry_id}: {relative} has {size} bytes, the catalog pins {file['bytes']}")
                continue
            actual = sha256(resolved)
            if actual != file["sha256"]:
                problems.append(f"{entry_id}: {relative} SHA-256 {actual} differs from the catalog's {file['sha256']}")
                continue
            plan.append((resolved, destination / relative, file["sha256"], file["bytes"]))
        pins = notice_pins.get(entry_id) if notice_pins is not None else None
        if notice_pins is not None and pins is None:
            problems.append(f"{entry_id}: no notice pins in model-notices.json")
        for name in NOTICE_FILES:
            source = notices / entry_id / name
            if not source.is_file() or source.is_symlink():
                problems.append(f"{entry_id}: notice {name} is missing from {notices / entry_id}")
                continue
            actual = sha256(source)
            if pins is not None and pins.get(name, {}).get("sha256") != actual:
                problems.append(f"{entry_id}: notice {name} SHA-256 {actual} differs from its pin")
                continue
            plan.append((source, PurePosixPath("notices") / entry_id / name, actual, source.stat().st_size))
    return problems, plan


def copy_file(source: Path, target: Path) -> None:
    """An APFS clone when the volume allows it (no extra space), else a plain copy."""
    target.parent.mkdir(parents=True, exist_ok=True)
    if sys.platform == "darwin" and subprocess.run(["cp", "-c", str(source), str(target)],
                                                   capture_output=True).returncode == 0:
        return
    shutil.copyfile(source, target)


def build_model_bundle(catalog: dict, source_store: Path, destination: Path, notices: Path,
                       allowed_spdx: tuple[str, ...] = ALLOWED_SPDX, *, notice_pins: dict | None = None,
                       check_only: bool = False) -> dict:
    """Write the bundle at `destination` (which must not exist) and return its manifest.

    Raises BundleError, writing nothing at `destination`, when any catalog file is missing
    from the store or differs from its pin, an entry's licence is not in `allowed_spdx`,
    or a notice is missing or (with `notice_pins`) differs from its pin. With
    `check_only`, verifies the same and returns the manifest without writing anything.
    """
    destination = Path(destination)
    if destination.exists() and not check_only:
        raise BundleError([f"refusing to overwrite {destination}; use a new output directory"])
    problems, plan = check_sources(catalog, Path(source_store), Path(notices), tuple(allowed_spdx), notice_pins)
    if problems:
        raise BundleError(problems)
    manifest = manifest_for(catalog)
    if check_only:
        return manifest
    destination.parent.mkdir(parents=True, exist_ok=True)
    staging = Path(tempfile.mkdtemp(prefix=f".{destination.name}.partial-", dir=destination.parent))
    try:
        sums = []
        for source, relative, digest, size in plan:
            target = staging / relative
            copy_file(source, target)
            if target.stat().st_size != size or sha256(target) != digest:
                raise BundleError([f"{relative} changed while it was copied"])
            sums.append((digest, relative.as_posix()))
        manifest_bytes = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode()
        (staging / MANIFEST_NAME).write_bytes(manifest_bytes)
        sums.append((hashlib.sha256(manifest_bytes).hexdigest(), MANIFEST_NAME))
        (staging / "SHA256SUMS").write_text("".join(f"{digest}  {path}\n" for digest, path in sorted(sums, key=lambda s: s[1])))
        os.rename(staging, destination)
    except BaseException:
        shutil.rmtree(staging, ignore_errors=True)
        raise
    return manifest


def bundle_record(name: str, destination: Path, catalog: dict) -> dict:
    """What `release-manifest.json` records about a written bundle (`models_bundle`)."""
    entries = []
    for entry in catalog["entries"]:
        entry_id, repo, commit = entry_fields(entry)
        entries.append({"id": entry_id, "repo": repo, "commit": commit, "bytes": entry["total_bytes"]})
    return {"name": name, "entries": entries, "manifest_sha256": sha256(destination / MANIFEST_NAME),
            "notices": [f"notices/{e['id']}/{n}" for e in entries for n in NOTICE_FILES]}


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--output", type=Path, required=True, help="Bundle directory to create (must not exist)")
    parser.add_argument("--models", type=Path, default=DEFAULT_MODELS, help="Model store holding verified snapshots")
    parser.add_argument("--catalog", type=Path, default=CATALOG)
    parser.add_argument("--notices", type=Path, default=NOTICES)
    parser.add_argument("--notice-pins", type=Path, default=NOTICE_PINS,
                        help="SHA-256 pins of the notices; 'none' skips the pin check (tests)")
    parser.add_argument("--check", action="store_true", help="Verify the store and notices; write nothing")
    args = parser.parse_args(argv)
    pins = None if str(args.notice_pins) == "none" else json.loads(args.notice_pins.read_text())
    try:
        catalog = json.loads(args.catalog.read_text())
        manifest = build_model_bundle(catalog, args.models, args.output, args.notices, notice_pins=pins,
                                      check_only=args.check)
    except BundleError as error:
        for problem in error.problems:
            print(f"refused: {problem}", file=sys.stderr)
        return 1
    except (OSError, KeyError, ValueError) as error:
        print(f"bundle failed: {error}", file=sys.stderr)
        return 1
    files = sum(len(e["files"]) for e in manifest["entries"])
    verb = "verified" if args.check else "wrote"
    print(f"{verb} {len(manifest['entries'])} entries, {files} model files"
          + ("" if args.check else f" -> {args.output}"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
