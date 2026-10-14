#!/usr/bin/env python3
"""Network-denied agent runs (#518): the debug app's -AgentProbe, or a given executable.

    launch.py probe --app <.app> --which <selection> --package <.bcarto> [--models DIR] --execute
    launch.py exec  (--app <.app> | --binary PATH) --execute -- <args...>

Confinement is ``scripts/sandbox/confine.py`` (the M2 terrain launcher's core): a
loopback positive control, an explicit denied connect from the confined PID, then
exec into the verified executable without changing PID. The receipt directory
(default ``<log-dir>/agent-launch-<UTC stamp>``) sits beside the probe log, whose
``network.loopback`` entry must also say ``EPERM`` and which must reach
``probe.done``. Without ``--execute`` nothing is launched or written: the child
argv is printed as JSON.
"""
import argparse
import datetime
import glob
import json
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sandbox"))
import confine  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
DEFAULT_APP = REPO / "app/build/Build/Products/Debug/Better Cartography.app"
DEFAULT_BUNDLE_ID = "com.bettercartography.app"
# ProbeLog.defaultDirectory in app/Packages/CartoAgent/Sources/CartoAgent/Probe/ProbeLog.swift.
DEFAULT_LOG_DIR = Path.home() / "Library/Application Support/Better Cartography/Diagnostics"
EVENT = "AGENT_LAUNCHED"


def parser():
    root = argparse.ArgumentParser(description=__doc__,
                                   formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = root.add_subparsers(dest="command", required=True)

    def common(command, binary_allowed):
        if binary_allowed:
            target = command.add_mutually_exclusive_group()
            target.add_argument("--app", type=Path)
            target.add_argument("--binary", type=Path,
                                help="an executable outside an app bundle; no Info.plist check")
        else:
            command.add_argument("--app", type=Path)
        command.add_argument("--bundle-id", default=DEFAULT_BUNDLE_ID)
        command.add_argument("--binary-sha256", help="verified when given; always recorded")
        command.add_argument("--log-dir", type=Path, default=DEFAULT_LOG_DIR)
        command.add_argument("--out", type=Path, help="new receipt directory")
        command.add_argument("--execute", action="store_true")

    probe = commands.add_parser("probe", help="the debug app's -AgentProbe <which>")
    common(probe, binary_allowed=False)
    probe.add_argument("--which", required=True, type=selection, help="any selection; the probe log judges it")
    probe.add_argument("--package", type=Path, required=True)
    probe.add_argument("--models", type=Path, help="-AgentProbeModels store root")

    run = commands.add_parser("exec", help="any executable with arguments after --")
    common(run, binary_allowed=True)
    run.add_argument("arguments", nargs=argparse.REMAINDER)
    return root


def selection(value):
    if not value.strip():
        raise argparse.ArgumentTypeError("an -AgentProbe selection must not be empty")
    return value


def stamp(now=None):
    now = now or datetime.datetime.now(datetime.timezone.utc)
    return now.strftime("%Y%m%dT%H%M%SZ")


def resolve_target(args):
    """Return ``(binary, bundle_id, info)``; ``info`` is None for ``--binary``."""
    if getattr(args, "binary", None) is not None:
        binary = args.binary.resolve(strict=True)
        if not os.access(binary, os.X_OK):
            raise ValueError(f"not an executable: {binary}")
        bundle_id, info = None, None
    else:
        app = args.app or DEFAULT_APP
        info, binary = confine.inspect_bundle(
            app, args.bundle_id,
            identity_error=f"bundle identifier is not {args.bundle_id}")
        bundle_id = args.bundle_id
    if args.binary_sha256 and confine.sha(binary) != args.binary_sha256:
        raise ValueError("executable hash mismatch")
    return binary, bundle_id, info


def child_arguments(args):
    if args.command == "probe":
        package = str(args.package.resolve(strict=True))
        models = ("-AgentProbeModels", str(args.models.resolve(strict=True))) if args.models else ()
        return ("-AgentProbe", args.which, *models, "-AgentProbeExit", "YES", package)
    arguments = list(args.arguments)
    if arguments[:1] == ["--"]:
        arguments = arguments[1:]
    return tuple(arguments)


def build_info(bundle_id, info, repo=REPO):
    def git(*command):
        result = subprocess.run(["git", "-C", str(repo), *command],
                                capture_output=True, text=True, check=False)
        return result.stdout.strip() if result.returncode == 0 else None

    head = git("rev-parse", "HEAD")
    status = git("status", "--porcelain")
    return dict(bundle_id=bundle_id,
                version=info.get("CFBundleShortVersionString") if info else None,
                build=info.get("CFBundleVersion") if info else None,
                git_head=head, git_dirty=None if status is None else bool(status))


def find_probe_log(log_dir, pid):
    """The exec'd app keeps the launcher child's PID, which names its log."""
    pattern = os.path.join(glob.escape(str(log_dir)), f"agent-probe-*-{int(pid)}.jsonl")
    matches = sorted(glob.glob(pattern), key=os.path.getmtime)
    return Path(matches[-1]) if matches else None


def summarize_probe_log(path):
    path = Path(path)
    lines, loopback, done = 0, None, False
    for raw in path.read_text().splitlines():
        if not raw.strip():
            continue
        lines += 1
        entry = json.loads(raw)
        if entry.get("event") == "network.loopback" and loopback is None:
            detail = entry.get("detail") or {}
            loopback = {"errno": detail.get("errno"), "networkDenied": detail.get("networkDenied")}
        elif entry.get("event") == "probe.done":
            done = True
    loopback = loopback or {"errno": None, "networkDenied": None}
    qualified = (loopback["errno"] == "EPERM" and loopback["networkDenied"] == "true" and done)
    return dict(path=str(path), sha256=confine.sha(path), lines=lines, loopback=loopback,
                done=done, qualified=qualified)


def launched_pid(out):
    for name in ("app-confinement.json", "launcher-error.json"):
        try:
            record = json.loads((out / name).read_text())
        except (OSError, ValueError):
            continue
        pid = record.get("pid", record.get("child_pid"))
        if pid:
            return pid
    return None


def main(argv=None):
    args = parser().parse_args(argv)
    if args.command == "exec" and args.app is None and args.binary is None:
        args.app = DEFAULT_APP
    binary, bundle_id, info = resolve_target(args)
    arguments = child_arguments(args)
    log_dir = args.log_dir.expanduser()
    out = (args.out or log_dir / f"agent-launch-{stamp()}").expanduser().resolve()
    if not args.execute:
        print(json.dumps({"argv": [str(binary), *arguments], "bundle_id": bundle_id,
                          "out": str(out)}))
        return 0
    confine.require_host()
    confine.refuse_running(binary)
    build = build_info(bundle_id, info)
    spec = confine.LaunchSpec(
        binary=binary, bundle_id=bundle_id, arguments=arguments,
        environment={"PROJ_NETWORK": "OFF"}, out=out, entry=Path(__file__).resolve(),
        event=EVENT, extra_plan=dict(command=args.command, log_dir=str(log_dir)))
    pid, failure = None, None
    try:
        pid = confine.launch(spec)
    except SystemExit as error:
        failure = error
        pid = launched_pid(out)
    if not (out / "launch-plan.json").exists():
        raise failure or SystemExit(1)  # nothing of ours to add a receipt to
    confine.save_new(out / "build.json", build)
    log = find_probe_log(log_dir, pid) if pid else None
    summary = summarize_probe_log(log) if log else None
    if summary:
        confine.save_new(out / "probe-log.json", summary)
    try:
        confined = json.loads((out / "app-confinement.json").read_text()).get("qualified") is True
    except (OSError, ValueError):
        confined = False
    # A probe run needs its log; another executable qualifies on confinement and,
    # if it wrote a probe log, on that log too.
    log_verified = summary["qualified"] if summary else (False if args.command == "probe" else None)
    print(json.dumps({"event": "AGENT_DONE", "pid": pid, "confinement_verified": confined,
                      "probe_log": str(log) if log else None, "probe_log_verified": log_verified,
                      "receipt": str(out)}), flush=True)
    if failure is not None or log_verified is False:
        raise SystemExit(1)
    return 0


if __name__ == "__main__":
    if not confine.main_probe_and_exec(sys.argv):
        sys.exit(main())
