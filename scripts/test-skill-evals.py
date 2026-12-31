#!/usr/bin/env python3
"""Exercise skill guidance with explicit mocks, or compare two prompts on a local model.

Use individual production runs so the preview case keeps its restricted scope.
Only stable comparison codes and counts belong in public diagnostics.
"""
import argparse
from collections import Counter
import json
from pathlib import Path
import subprocess
import time


ADVICE = "sk01-iceland-advice"
PARAPHRASE = "sk02-iceland-paraphrase"
HIDE = "sk03-hide-export"


def read(path):
    return json.loads(path.read_bytes())


def write(path, data):
    with path.open("x") as file:
        path.chmod(0o600)
        json.dump(data, file)


def run(args, name, task, config):
    directory = args.out / name
    directory.mkdir(mode=0o700)
    task_path, config_path = directory / (task["id"] + ".yaml"), directory / "configuration.json"
    write(task_path, task)
    write(config_path, config)
    output = directory / "results"
    start = time.monotonic()
    with (directory / "cli.log").open("xb") as log:
        result = subprocess.run([
            args.carto, "eval", "run", "--root", args.root, "--task", task_path,
            "--runner", args.runner, "--runner-arg=--configuration", f"--runner-arg={config_path}",
            "--out", output,
        ], stdout=log, stderr=log, timeout=task["budgets"]["wall_seconds"] + 60)
    return output, result.returncode, round((time.monotonic() - start) * 1000)


def controls(source):
    # Keep the original prompts and oracles. Each mutant changes mock behavior.
    for name in ("needless", "forbidden", "skipped", "fabricated", "wrong-country", "wrong-map"):
        case = HIDE if name in ("needless", "forbidden", "wrong-map") else ADVICE
        task = read(source / (case + ".yaml"))
        config = read(source / "mocks" / (case + ".mock.json"))
        script = config["script"]
        if name in ("needless", "forbidden"):
            skill = "export" if name == "forbidden" else "projection-selection"
            script[:0] = [
                [{"tool": "switch_phase", "arguments": {"phase": "document_data", "reason": "read skill " + skill}}],
                [{"tool": "read_skill", "arguments": {"id": skill}}],
                [{"tool": "switch_phase", "arguments": {"phase": "document_data", "reason": "layer.tree.list"}}],
            ]
        elif name == "skipped":
            config["skill_guidance"] = False
            script.pop(0)
        elif name == "fabricated":
            # Keep the real read and the same finish(done) claim, omit both inspections.
            script[1:-1] = []
        elif name == "wrong-country":
            call, = [step for stream in script for step in stream if step["tool"] == "projection_crs_query"]
            call["arguments"]["query"] = "Ireland"
        elif name == "wrong-map":
            # Making a layer transparent can look identical to hiding it.
            script[1][0]["arguments"]["reason"] = "layer.opacity.set"
            script[2][0] = {"tool": "layer_opacity_set", "arguments": {"layer_id": "$layer:Countries", "opacity": 0}}
        yield name, task, config


def unchanged_history(metadata):
    return metadata.get("initial_can_undo") is False and metadata.get("final_can_undo") is False


def check_mock(output, code, task, control=None):
    done = read(output / "runner-done.json")
    receipt = read(output / "result.json")
    assertions = read(output / "assertions.json")
    expected = task["expected"]
    if not (done["provider_kind"] == "mock" and done["generation_started"]
            and done["outcome"] == expected["outcome"]
            and (not expected.get("require_finish") or done["completion"] == "done")
            and (task["id"] not in (ADVICE, PARAPHRASE) or unchanged_history(done["metadata"]))
            and not done["has_in_flight_effect"] and not done["unknown_effect"]
            and done["metadata"]["skill_guidance"] == (control != "skipped")
            and len(assertions) == len(expected["assertions"])
            and len(receipt["prompt_checks"]) == len(expected["prompt_checks"])
            and len(receipt["skill_read_checks"]) == len(expected.get("required_skill_reads", []))):
        raise ValueError(f"{output.parent.name} missing completed mock evidence")
    failures = Counter(c["code"] for c in assertions + receipt["skill_read_checks"] if not c["passed"])
    for check in receipt["prompt_checks"]:
        failures.update(check[key] for key in ("skill_code", "operation_code") if check[key] != "passed")
    if control == "wrong-country":
        rows = [json.loads(line) for line in (output / "verified-tools.jsonl").read_bytes().splitlines()]
        if not any(r["operation_id"] == "projection.crs.query" and r["arguments"]["query"] == "Ireland"
                   and r["outcome"]["outcome"] == "success" and r["outcome"]["result"] for r in rows):
            raise ValueError("The wrong query must actually return candidates")
    required = {
        None: {}, "needless": {"skill_read_unnecessary": 1}, "forbidden": {"skill_read_forbidden": 1},
        "skipped": {"skill_read_missing": 1}, "fabricated": {"tool_missing": 2},
        "wrong-country": {"tool_missing": 1},
        "wrong-map": {"tool_missing": 1, "tool_result_mismatch": 1, "state_mismatch": 2},
    }[control]
    if not (failures == required and receipt["passed"] == (control is None)
            and (control or receipt["qualification"] == "mock-only") and code == int(control is not None)):
        raise ValueError(f"{output.parent.name} unexpected checks {failures!r}, exit {code}")


def mock_failure(output, code):
    """Summarize progress without logging private runner output or error messages."""
    summary = [f"exit={code}"]
    try:
        events = output / "events.jsonl"
        if events.is_file():
            ready = sum(json.loads(line).get("type") == "turn_ready" for line in events.read_bytes().splitlines())
            summary.append(f"acknowledged={ready}")
        if not (output / "runner-done.json").is_file():
            # Only publish a fixed category. Other errors can contain paths,
            # prompt text, or diagnostic output from a child process.
            category = {
                "runner wall-clock deadline exceeded": "deadline",
                "runner exited before done": "early-exit",
                "runner exited unsuccessfully after its result": "exit-status",
                "runner did not exit after its result": "exit-timeout",
                "runner sent further messages after its single final result": "trailing-output",
                "runner closed its protocol": "protocol-closed",
                "invalid runner reproducibility metadata": "metadata",
            }.get(read(output / "result.json").get("message"))
            if category:
                summary.append(f"failure={category}")
        done = read(output / "runner-done.json")
        outcome = done["outcome"]
        if outcome in ("completed", "clarification", "proposal", "refused", "unavailable"):
            summary.append(f"outcome={outcome}")
        if type(done["tool_calls"]) is int:
            summary.append(f"calls={done['tool_calls']}")
        receipt = read(output / "result.json")
        for label, rows in (("prompts", receipt["prompt_checks"]), ("skills", receipt["skill_read_checks"]),
                            ("assertions", read(output / "assertions.json"))):
            failed = [i for i, row in enumerate(rows) if row["passed"] is not True]
            if failed:
                summary.append(f"{label}={failed}")
                if label == "assertions":
                    # Only emit fixed comparison codes. The engine message,
                    # result and unknown code strings may contain private data.
                    allowed = ("tool_missing", "tool_unsuccessful", "tool_conflict",
                               "tool_delivery_incomplete", "tool_unresolved",
                               "tool_result_mismatch", "tool_outcome_mismatch")
                    codes = [f"{i}:{rows[i]['code']}" for i in failed if rows[i].get("code") in allowed]
                    if codes:
                        summary.append("checks=" + ",".join(codes))
    except (OSError, ValueError, KeyError, AttributeError, TypeError):
        summary.append("incomplete evidence")
    return " ".join(summary)


def check_cases(args, cases):
    # Each case uses a fresh project and process. Keep testing the others
    # after an assertion failure, then fail the suite for any failed case.
    failures = 0
    for name, task, config, control in cases:
        output, code, _ = run(args, name, task, config)
        try:
            check_mock(output, code, task, control)
        except (ValueError, FileNotFoundError, KeyError, TypeError):
            failures += 1
            print(f"FAILED {name} {mock_failure(output, code)}", flush=True)
    if failures:
        raise SystemExit(f"{failures} skill mock cases failed")


def compare(args, source):
    config = read(args.local_config)
    if config.get("provider") != "local" or config.get("capability_scope") != "full":
        raise ValueError("Comparison requires an explicit local full-scope configuration")
    rows = []
    # Reverse order on the paraphrase. Each arm gets a new process and project.
    for case, order in [(ADVICE, (True, False)), (PARAPHRASE, (False, True))]:
        for guidance in order:
            task = read(source / (case + ".yaml"))
            if not guidance:
                task["expected"].pop("required_skill_reads")
            name = case + ("-on" if guidance else "-off")
            output, code, elapsed = run(args, name, task, {**config, "skill_guidance": guidance})
            done = read(output / "runner-done.json") if (output / "runner-done.json").exists() else {}
            meta = done.get("metadata", {})
            if done and (done["provider_kind"] != "local" or meta["skill_guidance"] != guidance):
                raise ValueError("Unexpected provider or guidance in local comparison")
            statuses = Counter(request["status"] for stream in meta.get("generation_measurements", [])
                               for request in stream["provider_stream"]["actual_requests"])
            rows.append({"case": case, "guidance": guidance, "wall_ms": elapsed, "exit": code,
                         "generation_started": done.get("generation_started"), "tool_calls": done.get("tool_calls"),
                         "skill_reads": len(meta["skill_reads"]) if done else None,
                         "undo_unchanged": unchanged_history(meta) if done else None,
                         "request_statuses": statuses or None})
    write(args.out / "local-comparison.json", rows)
    if any(row["exit"] or not row["generation_started"] or not row["undo_unchanged"] for row in rows):
        raise SystemExit("Incomplete local comparison. Inspect the private results.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("root", "carto", "runner", "out"):
        parser.add_argument("--" + key, type=Path, required=True)
    parser.add_argument("--local-config", type=Path)
    args = parser.parse_args()
    args.out = args.out.absolute()
    args.out.mkdir(mode=0o700, parents=True)
    source = args.root / "evals/skills"
    if args.local_config:
        return compare(args, source)
    tasks = sorted(source.glob("*.yaml"))
    if len(tasks) < 6:
        raise ValueError("Missing starter tasks")
    def cases():
        for path in tasks:
            task = read(path)
            config = read(source / "mocks" / (path.stem + ".mock.json"))
            yield path.stem, task, config, None
        for name, task, config in controls(source):
            yield name, task, config, name

    check_cases(args, cases())
    print(f"Skills mock-only checks passed for {len(tasks)} tasks and six negative controls.")


if __name__ == "__main__":
    main()
