#!/usr/bin/env python3
"""Fixed bounded cancellation receipts using the real Release example. Opt-in only.
No builds, fixture edits, GUI, network or threshold fitting. Import phase gaps remain
NOT_EXERCISED even when its separately reported publication/return barrier succeeds.
"""
import argparse
import json
from pathlib import Path
import platform
import signal
import subprocess
import time
import os

from prepare import inventory, save, sha, require_quiet_receipt

HERE = Path(__file__).resolve().parent
CASES = ("queued", "delivered", "cpu", "metal", "export", "import")
TRIALS = 3
MAX_SECONDS = 120
MAX_LOG_BYTES = 4 * 1024 * 1024
MAX_RECEIPT_BYTES = 64 * 1024


def classify(code, timed_out, record, case):
    if timed_out:
        return "FAIL", ["watchdog_timeout_or_log_limit"]
    if record is None:
        return "FAIL", ["missing_receipt"]
    if not isinstance(record, dict) or not isinstance(record.get("result"), dict):
        return "FAIL", ["malformed_receipt_shape"]
    if record.get("case") != case or not record.get("release") or record.get("gate_ns") != 1_000_000_000:
        return "FAIL", ["receipt_identity_or_build_mismatch"]
    status = record.get("result", {}).get("status")
    if status not in ("PASS", "FAIL", "NOT_EXERCISED"):
        return "FAIL", ["unrecognized_status"]
    if code != 0:
        return "FAIL", ["helper_failed", status]
    if case == "import" and status == "PASS":
        return "FAIL", ["unsupported_native_import_phase_claim"]
    return status, []


def run_attempt(helper, case, input_path, directory):
    directory.mkdir()
    out = directory / "receipt"
    argv = [str(helper), "--execute", case, str(out)]
    if input_path is not None:
        argv.append(str(input_path))
    started = time.monotonic()
    timed_out = False
    stdout = directory / "stdout"
    stderr = directory / "stderr"
    with stdout.open("wb") as so, stderr.open("wb") as se:
        process = subprocess.Popen(argv, stdout=so, stderr=se, start_new_session=True)
        try:
            while process.poll() is None:
                if time.monotonic() - started > MAX_SECONDS or stdout.stat().st_size + stderr.stat().st_size > MAX_LOG_BYTES:
                    timed_out = True
                    break
                time.sleep(0.05)
        finally:
            if process.poll() is None:
                # Only this newly created helper process group; never the app.
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait()
    # A fast exit can happen between polls; still retain oversized output as a failure.
    timed_out |= stdout.stat().st_size + stderr.stat().st_size > MAX_LOG_BYTES
    path = out / "result.json"
    record = None
    decode_error = None
    if path.exists():
        try:
            if path.stat().st_size > MAX_RECEIPT_BYTES:
                raise ValueError("receipt exceeds 64KiB")
            record = json.loads(path.read_text())
        except (ValueError, OSError) as error:
            decode_error = str(error)
    status, reasons = classify(process.returncode, timed_out, record, case)
    if decode_error:
        status = "FAIL"
        reasons.append(decode_error)
    return {"case": case, "status": status, "reasons": reasons, "argv": argv,
            "exit": process.returncode, "watchdog_triggered": timed_out,
            "whole_process_seconds": time.monotonic() - started,
            "raw": record, "artifacts": inventory(directory)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--execute", action="store_true")
    parser.add_argument("--helper", type=Path, required=True)
    parser.add_argument("--helper-sha256", required=True)
    parser.add_argument("--preparation", type=Path, required=True)
    parser.add_argument("--artifact-receipt", type=Path, required=True)
    parser.add_argument("--quiet-receipt", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if not args.execute:
        raise SystemExit("No work executed; --execute requires an authorized slot.")
    if platform.system() != "Darwin":
        raise ValueError("declared actual-Metal cohort requires macOS")
    quiet = require_quiet_receipt(json.loads(args.quiet_receipt.read_text()))
    helper = args.helper.resolve()
    if sha(helper) != args.helper_sha256:
        raise ValueError("helper hash mismatch")
    artifact = json.loads(args.artifact_receipt.read_text())
    if artifact.get("rust_profile") != "Release":
        raise ValueError("verified Release Rust artifact required")
    definition_path = HERE / "cancellation-cases.json"
    definition = json.loads(definition_path.read_text())
    if (definition["cases"] != list(CASES) or definition["trials_per_case"] != TRIALS
            or definition["cancel_gate_ns"] != 1_000_000_000 or definition["watchdog_seconds"] != MAX_SECONDS
            or definition["maximum_log_bytes_per_attempt"] != MAX_LOG_BYTES):
        raise ValueError("frozen cases/limits changed")
    prepared = json.loads(args.preparation.read_text())
    if prepared.get("status") != "PREPARED_NOT_QUALIFIED" or prepared.get("spec_sha256") != sha(HERE / "workloads/manifest.json"):
        raise ValueError("four-map preparation receipt does not match the frozen definition")
    maps = {item["id"]: item for item in prepared["maps"]}
    package = Path(maps[definition["export_workload"]]["package"])
    before_package = inventory(package)
    if before_package != maps[definition["export_workload"]]["inventory"]:
        raise ValueError("export package changed since preparation")
    spec = args.preparation.parent / (definition["import_workload"] + "-import.json")
    if spec.stat().st_size > 1 << 20:
        raise ValueError("import spec exceeds 1MiB")
    import_spec = json.loads(spec.read_text())
    import_workload = maps[definition["import_workload"]]["spec"]
    expected_pipeline = json.loads((HERE / "workloads" / import_workload["pipeline_file"]).read_text())
    if (sha(HERE / "workloads" / import_workload["pipeline_file"]) != import_workload["pipeline_sha256"]
            or import_spec["pipeline"] != expected_pipeline
            or import_spec["processing"] != {"mode": "explicit", "grid": import_workload["processing"]}
            or import_spec["preprocessing"] != import_workload["preprocessing"]
            or import_spec["ownership"] != import_workload["ownership"]
            or import_spec["map_scale_denominator"] != import_workload["map_scale_denominator"]
            or import_spec["parent"] is not None or import_spec["index"] is not None
            or len(import_spec["sources"]) != 1):
        raise ValueError("import graph/grid/settings differ from frozen preparation")
    import_spec_sha256 = sha(spec)
    import_inputs = []
    for source in import_spec["sources"]:
        if source["location"]["type"] != "linked_file" or source.get("expected_revision", {}).get("type") != "sha256":
            raise ValueError("only SHA-pinned local import sources are allowed")
        path = Path(source["location"]["path"])
        actual = sha(path)
        if (actual != source["expected_revision"]["value"] or actual != import_workload["source_sha256"]
                or path.stat().st_size != import_workload["source_bytes"]):
            raise ValueError("import source hash mismatch")
        import_inputs.append({"path": str(path), "bytes": path.stat().st_size, "sha256": actual})
    if not import_inputs:
        raise ValueError("missing actual local import input")
    args.out.mkdir(parents=True, exist_ok=False)
    report = {"status": "RUNNING", "qualification": "PARTIAL RECEIPTS ONLY; native/import phase and final issue gates remain separate",
              "definition": definition, "definition_sha256": sha(definition_path), "runner_sha256": sha(__file__),
              "helper_sha256": sha(helper), "artifact": artifact, "artifact_receipt_sha256": sha(args.artifact_receipt),
              "quiet_receipt": quiet, "quiet_receipt_sha256": sha(args.quiet_receipt), "preparation_sha256": sha(args.preparation),
              "import_spec_sha256": import_spec_sha256, "import_inputs": import_inputs, "attempts": []}
    save(args.out / "report.json", report)
    try:
        for case in CASES:
            for trial in range(TRIALS):
                input_path = package if case == "export" else spec.resolve() if case == "import" else None
                result = run_attempt(helper, case, input_path, args.out / f"{case}-{trial + 1}")
                result["trial"] = trial + 1
                report["attempts"].append(result)
                # Hashing is outside the child's cancellation timing intervals.
                unchanged = inventory(package) == before_package and sha(spec) == import_spec_sha256 and all(
                    Path(item["path"]).stat().st_size == item["bytes"] and sha(item["path"]) == item["sha256"] for item in import_inputs)
                result["source_inputs_unchanged"] = unchanged
                if not unchanged:
                    result["status"] = "FAIL"
                    result["reasons"].append("source_inputs_mutated")
                save(args.out / "report.json", report)
        report["status"] = "RECEIPTS_WITH_UNMET_GATES" if any(a["status"] != "PASS" for a in report["attempts"]) else "RECEIPTS_ONLY"
    except BaseException:
        report["status"] = "ABORTED_WITH_RETAINED_ATTEMPTS"
        save(args.out / "report.json", report)
        raise
    save(args.out / "report.json", report)


if __name__ == "__main__":
    main()
