#!/usr/bin/env python3
"""Opt-in QA launch with a same-PID network-denial probe; never edits packages.

This establishes process confinement only. Cold recomputation, native inspection,
exports and their equivalence are separate #476 evidence.
"""
import argparse
import ctypes
import errno
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import secrets
import socket
import subprocess
import sys
import threading
import time

PROFILE = "(version 1)\n(allow default)\n(deny network*)\n"
QA_ID = "com.bettercartography.m2-authoring-qa-3"


def sha(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def save_new(path, value):
    with Path(path).open("x") as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write("\n")


def probe(port):
    """Use a numeric loopback address: DNS/offline Internet is not denial proof."""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as connection:
            connection.settimeout(2)
            connection.connect(("127.0.0.1", port))
            return {"connected": True, "reply": connection.recv(128).decode("ascii")}
    except OSError as error:
        return {"connected": False, "errno": error.errno, "error": str(error)}


def denied(result):
    return result.get("connected") is False and result.get("errno") in (
        errno.EPERM, errno.EACCES,
    )


def process_path(pid):
    # Public libproc.h API in the installed macOS SDK. This reads identity; it
    # neither controls the GUI nor calls private sandbox inspection interfaces.
    library = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
    function = library.proc_pidpath
    function.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
    function.restype = ctypes.c_int
    buffer = ctypes.create_string_buffer(4096)  # PROC_PIDPATHINFO_MAXSIZE
    count = function(pid, buffer, len(buffer))
    if count <= 0:
        return None
    return os.fsdecode(buffer.value)


def probe_and_exec(plan_path):
    """Executed only beneath sandbox-exec; successful exec preserves this PID."""
    plan = json.loads(Path(plan_path).read_text())
    out = Path(plan_path).parent
    if sha(plan["profile"]) != plan["profile_sha256"]:
        raise ValueError("profile changed before confined probe")
    if sha(plan["binary"]) != plan["binary_sha256"]:
        raise ValueError("QA executable changed before confined probe")
    result = probe(plan["port"])
    result.update(pid=os.getpid(), ppid=os.getppid(), monotonic_ns=time.monotonic_ns(),
                  profile_sha256=plan["profile_sha256"], qualified=denied(result))
    save_new(out / "confined-probe.json", result)
    if not denied(result):
        raise ValueError("probe was not explicitly denied; QA app was not launched")
    # No socket from the probe or listening parent is inherited. Keep the
    # ordinary launch environment; override only this process's PROJ settings.
    environment = dict(os.environ)
    environment["PROJ_NETWORK"] = "OFF"
    if plan["proj_data"]:
        environment["PROJ_DATA"] = plan["proj_data"]
    os.execve(plan["binary"], [plan["binary"]], environment)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True)
    parser.add_argument("--binary-sha256", required=True)
    parser.add_argument("--artifact-receipt", type=Path, required=True)
    parser.add_argument("--proj-data", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--execute", action="store_true")
    args = parser.parse_args()
    if not args.execute:
        raise SystemExit("No launch or probe performed; --execute requires the root QA slot.")
    if platform.system() != "Darwin":
        raise ValueError("macOS sandbox-exec and libproc are required")
    if process_path(os.getpid()) is None:
        raise ValueError("cannot inspect native process identity on this host")
    app = args.app.resolve(strict=True)
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != QA_ID:
        raise ValueError("only the existing disposable QA 3 identity may be launched")
    binary = (app / "Contents/MacOS" / info["CFBundleExecutable"]).resolve(strict=True)
    if binary.parent != app / "Contents/MacOS" or sha(binary) != args.binary_sha256:
        raise ValueError("QA executable path/hash mismatch")
    artifact = args.artifact_receipt.resolve(strict=True)
    # Parse, but do not pretend the declared source/profile metadata is itself
    # proof. The operator reconciles it against the exact build receipts.
    json.loads(artifact.read_text())
    proj_data = str(args.proj_data.resolve(strict=True)) if args.proj_data else None
    if proj_data and info.get("CartoBundledRuntime"):
        raise ValueError("bundled runtime overrides PROJ_DATA; use its private bundle resources")
    # Do not race another instance or route document opens to an unconfined app.
    running = subprocess.run(["/usr/bin/pgrep", "-f", str(binary)],
                             capture_output=True, text=True, check=False)
    if running.returncode not in (0, 1) or running.stdout.strip():
        raise ValueError("a matching QA process may already be running; close it with native UI first")
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    profile = out / "deny-network.sb"
    profile.write_text(PROFILE)
    nonce = secrets.token_hex(16)
    stop = threading.Event()
    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.bind(("127.0.0.1", 0))
    server.listen(4)
    server.settimeout(.2)
    port = server.getsockname()[1]

    def serve():
        while not stop.is_set():
            try:
                connection, _ = server.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            with connection:
                try:
                    connection.sendall(nonce.encode("ascii"))
                except OSError:
                    pass

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    child = None
    try:
        baseline = probe(port)
        baseline["qualified"] = baseline.get("connected") and baseline.get("reply") == nonce
        save_new(out / "positive-control.json", baseline)
        if not baseline["qualified"]:
            raise ValueError("unconfined loopback positive control failed")
        plan = dict(binary=str(binary), binary_sha256=sha(binary), bundle_id=QA_ID,
                    profile=str(profile), profile_sha256=sha(profile), port=port,
                    proj_data=proj_data, artifact_receipt=str(artifact),
                    artifact_receipt_sha256=sha(artifact), launcher_sha256=sha(__file__),
                    python=str(Path(sys.executable).resolve()), platform=platform.platform())
        save_new(out / "launch-plan.json", plan)
        argv = ["/usr/bin/sandbox-exec", "-f", str(profile), sys.executable,
                str(Path(__file__).resolve()), "_probe-and-exec", str(out / "launch-plan.json")]
        save_new(out / "launch-argv.json", argv)
        with (out / "stdout.log").open("xb") as stdout, (out / "stderr.log").open("xb") as stderr:
            child = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr,
                                     close_fds=True, start_new_session=True)
            observed = None
            for _ in range(100):
                if child.poll() is not None:
                    break
                actual = process_path(child.pid)
                if actual and Path(actual).resolve() == binary:
                    observed = actual
                    break
                time.sleep(.1)
            evidence = out / "confined-probe.json"
            result = json.loads(evidence.read_text()) if evidence.exists() else {}
            qualified = bool(observed and result.get("pid") == child.pid and denied(result)
                             and sha(profile) == plan["profile_sha256"]
                             and sha(binary) == plan["binary_sha256"])
            save_new(out / "app-confinement.json", dict(
                pid=child.pid, actual_executable=observed, confined_probe=result,
                qualified=qualified, monotonic_ns=time.monotonic_ns(),
                scope="Same-PID denied socket probe followed by verified QA exec; no offline/render pass."))
            print(json.dumps({"event": "QA_LAUNCHED", "pid": child.pid,
                              "confinement_verified": qualified, "receipt": str(out)}), flush=True)
            stop.set()
            server.close()
            thread.join(timeout=1)
            # Root owns normal CUA interaction/quit. Never relaunch automatically,
            # delete caches, send GUI input, or kill a user's other process.
            code = child.wait()
            save_new(out / "terminal.json", dict(pid=child.pid, exit=code,
                                                  monotonic_ns=time.monotonic_ns()))
            if not qualified or code:
                raise SystemExit(1)
    except BaseException as error:
        save_new(out / "launcher-error.json", dict(
            error=str(error), type=type(error).__name__,
            child_pid=child.pid if child else None,
            child_exit=child.poll() if child else None,
            note="No automatic retry or process termination; root owns the QA process."))
        raise
    finally:
        stop.set()
        server.close()
        thread.join(timeout=1)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "_probe-and-exec":
        probe_and_exec(sys.argv[2])
    else:
        main()
