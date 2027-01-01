#!/usr/bin/env python3
"""Run the hostless Swift tests alongside the explicit-mock evals.

Build the app for testing, the runner and the CLI first. Only one Xcode process
uses DerivedData. Only one eval uses the CLI (the sandbox checks this with pgrep).
"""
import argparse
import asyncio
import os
from pathlib import Path
import shutil
import signal
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
RUNNER = ROOT / "app/build/Build/Products/Debug/carto-agent-runner"


def eval_commands(carto, out):
    tasks = ROOT / "evals"
    controls = ROOT / "scripts"
    common = ["--root", ROOT, "--runner", RUNNER]
    cli = [carto, "eval", "run", *common]
    python = [*common, "--carto", carto]
    feedback = tasks / "regressions/fast-feedback"
    integrity = tasks / "integrity"
    yield "skills", [sys.executable, controls / "skill_catalog.py", "--products", RUNNER.parent]
    yield "smoke", [*cli, "--task", tasks / "smoke/headless-reproject.yaml",
                    "--runner-arg=--configuration", f"--runner-arg={tasks}/smoke/headless-reproject.mock.json",
                    "--out", out / "smoke"]
    yield "runner", [sys.executable, controls / "test-headless-runner.py", *python]
    yield "assertions", [sys.executable, controls / "test-headless-assertions.py", *python]
    yield "fast-feedback", [*cli, feedback, "--mock-config-dir", feedback / "mocks", "--out", out / "fast-feedback"]
    yield "import", [*cli, "--task", tasks / "tasks/001-import-and-style.yaml",
                     "--runner-arg=--configuration", f"--runner-arg={tasks}/mocks/001-import-and-style.mock.json",
                     "--out", out / "fast-feedback-001"]
    yield "feedback-controls", [sys.executable, controls / "test-fast-feedback.py", *python,
                                "--artifacts-dir", out / "fast-feedback-controls"]
    yield "m5", [sys.executable, controls / "test-m5-evals.py", *python, "--out", out / "m5"]
    yield "skill-evals", [sys.executable, controls / "test-skill-evals.py", *python, "--out", out / "skills"]
    suite = [integrity, "--mock-config-dir", integrity / "mocks"]
    yield "integrity", [*cli, *suite, "--out", out / "integrity"]
    yield "integrity-controls", [sys.executable, controls / "test-integrity.py", *python,
                                 "--out", out / "integrity-controls"]
    yield "confined", [sys.executable, controls / "agent-offline/launch.py", "exec", "--binary", carto,
                       "--out", out / "integrity-confinement", "--log-dir", out / "integrity-private-logs",
                       "--execute", "--", *cli[1:], *suite, "--out", out / "integrity-confined-suite"]


async def run_checks(commands, cwd, journal):
    for name, argv in commands:
        start = time.monotonic()
        print(f"[{name}] starting", flush=True)
        child = await asyncio.create_subprocess_exec(
            *argv, cwd=cwd, env={**os.environ, "CARTO_JOB_JOURNAL_DIR": str(journal)},
            stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.STDOUT, start_new_session=True, limit=4 * 1024 * 1024)
        try:
            async for line in child.stdout:
                # Prefix every line and escape control bytes and legacy Actions
                # commands, including text supplied by test fixtures.
                line = line.decode("utf-8", "replace").rstrip("\n").replace("##[", "##\\x5b")
                print(f"[{name}] " + "".join(c if c.isprintable() else ascii(c)[1:-1] for c in line), flush=True)
            status = await child.wait()
        finally:
            if child.returncode is None:
                try:
                    os.killpg(child.pid, signal.SIGTERM)
                    await asyncio.wait_for(child.communicate(), timeout=5)
                except asyncio.TimeoutError:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                await child.wait()
        print(f"[{name}] exit {status} in {time.monotonic() - start:.1f}s", flush=True)
        if status:
            return False
    return True


async def main(profile):
    if not os.environ.get("RUNNER_TEMP"):
        sys.exit("RUNNER_TEMP is required")
    temp = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    out = Path(tempfile.mkdtemp(prefix="app-evals-", dir=temp))
    bundle = temp / "app-tests.xcresult"
    if bundle.is_symlink() or bundle.is_file():
        bundle.unlink()
    elif bundle.is_dir():
        shutil.rmtree(bundle)
    carto = ROOT / "engine/target" / profile / "carto"
    tests = ["xcodebuild", "-project", "BetterCartography.xcodeproj", "-scheme", "BetterCartography",
             "-destination", "platform=macOS", "-configuration", "Debug", "-derivedDataPath", "build",
             "CODE_SIGNING_ALLOWED=NO", "-resultBundlePath", bundle, "test-without-building"]
    for sig in (signal.SIGINT, signal.SIGTERM):
        asyncio.get_running_loop().add_signal_handler(sig, asyncio.current_task().cancel)
    try:
        if os.environ.get("CARTO_LOCAL_CI_BASE_SHA"):
            # A concurrent local Engine job may relink its CLI in the same target.
            carto = Path(shutil.copy2(carto, out / "carto"))
        checks = (
            ([("swift", tests), ("resources", ["make", "-C", ROOT, "resource-test"])],
             ROOT / "app", out / "swift-jobs"),
            (eval_commands(carto, out), ROOT / "engine", out / "eval-jobs"),
        )
        jobs = (run_checks(*check) for check in checks)
        if os.environ.get("CARTO_LOCAL_CI_SERIAL") or os.environ.get("CARTO_APP_CHECKS_SERIAL") == "1":
            passed = [await job for job in jobs]
        else:
            # Wait for both process groups on cancellation. gather can return
            # after just one lane exits, so asyncio.run cancels the other a
            # second time while it is still reaping its child.
            runs = [asyncio.create_task(job) for job in jobs]
            try:
                passed = await asyncio.gather(*runs)
            except asyncio.CancelledError:
                await asyncio.gather(*runs, return_exceptions=True)
                raise
    finally:
        (out / "carto").unlink(missing_ok=True)
    print(f"Swift tests passed={passed[0]}, explicit-mock evals passed={passed[1]}")
    return 0 if all(passed) else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=("debug", "release"))
    try:
        sys.exit(asyncio.run(main(parser.parse_args().profile)))
    except asyncio.CancelledError:
        sys.exit("App checks cancelled")
