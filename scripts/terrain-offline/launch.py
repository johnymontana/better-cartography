#!/usr/bin/env python3
"""Opt-in QA launch with a same-PID network-denial probe; never edits packages.

This establishes process confinement only. Cold recomputation, native inspection,
exports and their equivalence are separate #476 evidence.
"""
import argparse
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sandbox"))
import confine  # noqa: E402  (scripts/sandbox/confine.py, #518)

PROFILE = confine.PROFILE
QA_ID = "com.bettercartography.m2-authoring-qa-3"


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
    confine.require_host()
    info, binary = confine.inspect_bundle(
        args.app, QA_ID,
        identity_error="only the existing disposable QA 3 identity may be launched",
        path_error="QA executable path/hash mismatch")
    if confine.sha(binary) != args.binary_sha256:
        raise ValueError("QA executable path/hash mismatch")
    artifact = args.artifact_receipt.resolve(strict=True)
    # Parse, but do not pretend the declared source/profile metadata is itself
    # proof. The operator reconciles it against the exact build receipts.
    json.loads(artifact.read_text())
    proj_data = str(args.proj_data.resolve(strict=True)) if args.proj_data else None
    if proj_data and info.get("CartoBundledRuntime"):
        raise ValueError("bundled runtime overrides PROJ_DATA; use its private bundle resources")
    confine.refuse_running(binary)
    environment = {"PROJ_NETWORK": "OFF", **({"PROJ_DATA": proj_data} if proj_data else {})}
    confine.launch(confine.LaunchSpec(
        binary=binary, bundle_id=QA_ID, arguments=(), environment=environment,
        out=args.out, entry=Path(__file__).resolve(), event="QA_LAUNCHED",
        extra_plan=dict(proj_data=proj_data, artifact_receipt=str(artifact),
                        artifact_receipt_sha256=confine.sha(artifact))))


if __name__ == "__main__":
    if not confine.main_probe_and_exec(sys.argv):
        main()
