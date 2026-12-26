#!/usr/bin/env python3
"""Run the M5 cases twice through carto and the production headless host.

The second pass edits one tool call per mock, never a task or validator.
A refusal, crash, missing proof or failing inspection is not a negative pass.
"""
import argparse
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import runpy
import struct
import subprocess
import tempfile
import threading
import zlib


ASSERTION_FAILURE = "one or more frozen state/file/image/verified-tool assertions failed"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def make_controls(evals, destination):
    ids = sorted(path.stem for path in (evals / "tasks").glob("m5-*.yaml"))
    controls = read(evals / "mocks/m5-wrong-states.json")
    require(len(ids) >= 30 and sorted(controls) == ids, "Each M5 task needs exactly one wrong state")
    destination.mkdir(mode=0o700)
    for name in ids:
        require(re.fullmatch(r"m5-[a-z0-9-]+", name), "Invalid M5 task ID")
        filename = name + ".mock.json"
        config = read(evals / "mocks" / filename)
        change = controls[name]
        calls = [step for stream in config["script"] for step in stream
                 if step.get("tool") == change["tool"]]
        require(len(calls) == 1, f"{name} must change one call")
        arguments = calls[0]["arguments"]
        require(arguments != {**arguments, **change["replace"]}, f"{name} control is a no-op")
        arguments.update(change["replace"])
        (destination / filename).write_text(json.dumps(config))
    return ids


@contextmanager
def fixture_port(root):
    # Reuse the range/ETag server from local catalog QA. Bind only loopback,
    # expose only this pinned synthetic file and let the OS choose the port.
    handler = runpy.run_path(str(root / "scripts/catalog-fixture-serve.py"))["handler"]

    class Places(handler(1000000, None)):
        def resolve(self):
            if self.path != "/vector/places-v1.geojson":
                self.send_error(404)
                return None
            return super().resolve()

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Places) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield str(server.server_port)
        finally:
            server.shutdown()
            thread.join()


def check_files(evals, results, negative):
    # Check the actual produced files as well as the authenticated tool results.
    png = (results / "m5-29-raster/front.png").read_bytes()
    require(png.startswith(b"\x89PNG\r\n\x1a\n"), "Missing PNG signature")
    size = (144, 72) if negative else (288, 144)
    require(struct.unpack(">II", png[16:24]) == size, "Unexpected raster dimensions")
    pdf = (results / "m5-30-pdfx/front.pdf").read_bytes()
    require(pdf.startswith(b"%PDF-1.6") and b"PDF/X-4" in pdf, "Missing PDF/X-4 version")
    # The product writer emits a direct reference to an ICC stream. This
    # checks the selected profile, not arbitrary embedded source profiles.
    ref = re.search(rb"/DestOutputProfile\s+(\d+)\s+0\s+R", pdf)
    require(ref, "Missing output intent")
    obj = re.search(rb"(?m)^" + ref[1] + rb"\s+0\s+obj\s*<<(.*?)>>\s*stream\r?\n", pdf, re.S)
    require(obj, "Missing destination profile stream")
    length = re.search(rb"/Length\s+(\d+)", obj[1])
    require(length, "Missing ICC stream length")
    stream = pdf[obj.end():obj.end() + int(length[1])]
    if b"/FlateDecode" in obj[1]:
        stream = zlib.decompress(stream)
    expected = "m5-proof.icc" if negative else "m5-press.icc"
    require(stream == (evals / "fixtures/press" / expected).read_bytes(), "Wrong embedded output intent")


def receipt_summary(folder):
    # Only stable tool identifiers and outcome codes belong in CI logs. Never
    # copy arguments, user content, source locations or raw error text.
    def token(value):
        return value if isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_.-]{1,80}", value) else "?"

    archive = folder / "verified-tools.jsonl"
    rows = []
    if archive.is_file():
        for line in archive.read_bytes().splitlines()[:20]:
            record = json.loads(line)
            result = record["outcome"]
            tags = [token(record["operation_id"]), token(result["outcome"])]
            tags += [token(err["code"]) for err in result.get("errors", [])[:2]]
            rows.append("/".join(tags))
    return ", ".join(rows) or "none"


def check_run(results, ids, negative):
    report = read(results / "suite-result.json")
    require(report["task_count"] == len(ids) and [r["task_id"] for r in report["results"]] == ids,
            "Expected one sorted result for every M5 task")
    errors = []
    for row in report["results"]:
        name = row["task_id"]
        folder = results / name
        actual = folder / "assertions.json"
        checks = read(actual) if actual.exists() else []
        failed = [(c["index"], c["code"]) for c in checks if not c["passed"]]
        ok = row["provider_kind"] == "mock" and row["generation_started"] is True and checks
        if negative:
            # Every task places its primary semantic comparison first. Also
            # require the runner to have completed the expected disposition.
            ok = (ok and row["passed"] is False and failed and failed[0][0] == 0
                  and all(code in {"state_mismatch", "tool_result_mismatch"} for _, code in failed)
                  and read(folder / "result.json")["message"] == ASSERTION_FAILURE)
        else:
            ok = ok and row["passed"] is True and row["qualification"] == "mock-only" and not failed
        if not ok:
            errors.append(f"{name}: outcome {row['outcome']!r}, failed comparisons {failed!r}, "
                          f"receipts {receipt_summary(folder)}")
    require(not errors, "\n".join(errors))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--carto", type=Path, required=True)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--out", type=Path, help="New directory for private artifacts")
    args = parser.parse_args()
    root = args.root.resolve()
    evals = root / "evals"
    out = args.out or Path(tempfile.mkdtemp(prefix="carto-m5-")) / "results"
    out.mkdir(mode=0o700, parents=True)
    wrong = out / "wrong-mocks"
    ids = make_controls(evals, wrong)
    command = [args.carto, "eval"]
    subprocess.run([*command, "check", "--root", root], check=True)
    with fixture_port(root) as port:
        for negative in (False, True):
            results = out / ("wrong" if negative else "correct")
            run = subprocess.run([
                *command, "run", evals / "tasks", "--filter", "m5-", "--root", root,
                "--runner", args.runner, "--mock-config-dir", wrong if negative else evals / "mocks",
                "--out", results,
            ], env={**os.environ, "CARTO_EVAL_MOCK_CATALOG_PORT": port})
            check_run(results, ids, negative)
            require(run.returncode == int(negative), "Unexpected suite exit code")
            check_files(evals, results, negative)
    print(f"M5 mock-only: {len(ids)} passed, {len(ids)} wrong states rejected. Private results in {out}")


if __name__ == "__main__":
    main()
