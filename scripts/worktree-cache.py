#!/usr/bin/env python3
"""Publish and seed immutable APFS build-cache snapshots; run CI serially."""

import contextlib
import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


REPO = Path(subprocess.check_output(
    ["git", "-C", str(Path(__file__).parent), "rev-parse",
     "--path-format=absolute", "--git-common-dir"], text=True
).strip()).parent
CACHE = REPO / ".claude/cache/worktree-build"
PARTS = (Path("engine/target"), Path("app/build"))


def note(message):
    print(f"build cache: {message}", file=sys.stderr, flush=True)


@contextlib.contextmanager
def lock(name):
    CACHE.mkdir(parents=True, exist_ok=True)
    with (CACHE / name).open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        yield


def clone(source, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    # No hard links or shared target directories: each builder owns its files.
    subprocess.run(["/bin/cp", "-c", "-R", str(source), str(destination)],
                   check=True, capture_output=True, text=True)


# Every profile a snapshot may carry: the dev profile from `make engine`/`make
# test` and the release profile from `scripts/build-engine.sh release`.
PROFILES = ((), ("--release",))


def invalidate_local_artifacts(checkout, target):
    # An older checkout may have source mtimes before the cloned outputs.
    # Cargo's workspace artifacts must never be trusted across checkouts, and
    # `cargo clean` only touches one profile per call: a release build-script
    # output left behind (carto-terrain's Metal module cache, whose
    # precompiled header is bound to the source checkout's absolute path)
    # breaks the first release build in the clone (#524).
    manifest = checkout / "engine/Cargo.toml"
    for profile in PROFILES:
        subprocess.run(["cargo", "clean", "--manifest-path", str(manifest),
                        "--target-dir", str(target), "--offline", "--locked",
                        "--workspace", *profile],
                       check=True, capture_output=True, text=True)
        # This patched path dependency is outside the workspace, but also
        # changes with Git. Registry/git dependencies remain warm.
        subprocess.run(["cargo", "clean", "--manifest-path", str(manifest),
                        "--target-dir", str(target), "--offline", "--locked",
                        "--package", "skia-bindings", *profile],
                       check=True, capture_output=True, text=True)


def publish(source):
    """Call only after this checkout's builds finish (local CI holds ci.lock)."""
    with lock("snapshot.lock"), contextlib.ExitStack() as locks:
        # Cargo honors these flock locks too. A build that starts during the
        # clone waits; an already-running build makes publication fail soft.
        for profile in ("debug", "release"):
            path = source / "engine/target" / profile / ".cargo-lock"
            if path.exists():
                handle = locks.enter_context(path.open("a"))
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        with tempfile.TemporaryDirectory(prefix="publish-", dir=CACHE) as temp:
            staged = Path(temp) / "snapshot"
            copied = []
            for part in PARTS:
                if (source / part).is_dir():
                    clone(source / part, staged / part)
                    if part == Path("engine/target"):
                        # Prune at publish time: workspace artifacts, incremental
                        # state and test binaries are never reused by a seeded
                        # checkout (seed invalidates them anyway), yet they were
                        # 57 of the snapshot's 70 GB. Only dependency artifacts
                        # are worth keeping warm.
                        invalidate_local_artifacts(source, staged / part)
                    copied.append(str(part))
            if not copied:
                note(f"no warm caches in {source}; retaining previous snapshot")
                return
            (staged / "source.txt").write_text(str(source) + "\n")
            current, previous = CACHE / "current", CACHE / "previous"
            if previous.exists():
                shutil.rmtree(previous)
            if current.exists():
                current.rename(previous)
            staged.rename(current)
            if previous.exists():
                shutil.rmtree(previous)
            note("published immutable " + ", ".join(copied))


# Builders share the Mac with the CI runners and other worktrees: cap this
# worktree's cargo parallelism so eight implementers do not each spawn sixteen
# rustc jobs. CARTO_WORKTREE_CARGO_JOBS sets the cap; "all" writes nothing.
CARGO_JOBS = os.environ.get("CARTO_WORKTREE_CARGO_JOBS", "6")


def write_build_config(destination):
    if CARGO_JOBS == "all":
        return
    config = destination / ".cargo/config.toml"
    if config.exists():
        note(f"keeping existing {config}")
        return
    config.parent.mkdir(parents=True, exist_ok=True)
    config.write_text(
        "# Written by scripts/worktree-cache.py seed (gitignored): this worktree\n"
        "# shares the Mac with the CI runners and other builders.\n"
        f"[build]\njobs = {int(CARGO_JOBS)}\n"
    )
    note(f"wrote {config} (cargo jobs {int(CARGO_JOBS)})")


def seed(destination):
    write_build_config(destination)
    with lock("snapshot.lock"):
        for part in PARTS:
            source, target = CACHE / "current" / part, destination / part
            if target.exists() or target.is_symlink():
                note(f"keeping existing {target}")
                continue
            if not source.is_dir():
                note(f"no snapshot for {part}; {destination} will build it cold")
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            # Stage beside the destination for an atomic rename. A failed clone
            # removes only this temporary tree; it cannot leave a partial cache.
            with tempfile.TemporaryDirectory(prefix=".seed-", dir=target.parent) as temp:
                staged = Path(temp) / "cache"
                clone(source, staged)
                if part == Path("engine/target"):
                    # Cheap after publish-time pruning; kept so an older or
                    # hand-published snapshot can never leak workspace code.
                    invalidate_local_artifacts(destination, staged)
                staged.rename(target)
            note(f"seeded {target}")


def main():
    if len(sys.argv) < 3 or sys.argv[1] not in ("publish", "seed", "run-ci"):
        sys.exit("usage: worktree-cache.py publish|seed CHECKOUT | run-ci SCRIPT PR")
    if sys.argv[1] == "run-ci":
        with lock("ci.lock"):
            env = dict(os.environ, CARTO_LOCAL_CI_LOCKED="1")
            return subprocess.call(["/bin/bash", *sys.argv[2:]], env=env)
    try:
        destination = Path(sys.argv[2]).resolve()
        if not destination.is_dir():
            raise ValueError(f"checkout does not exist: {destination}")
        (publish if sys.argv[1] == "publish" else seed)(destination)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        note(f"{sys.argv[1]} skipped ({error}); use the existing cache or build cold")
    return 0


if __name__ == "__main__":
    sys.exit(main())
