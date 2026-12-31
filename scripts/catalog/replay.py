#!/usr/bin/env python3
"""Offline Catalog replay. Run from a checkout, on the measurement host."""
import argparse
import hashlib
from html import escape
import json
import math
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / "testdata/catalog-replay/questions.json"
SIZES = (1000, 10000, 50000)
# Explicit allowlist. Adapters add existing deterministic loopback test names.
FAULTS = {
    "HTTP 401/403/404/429/503": "catalog_replay_server_errors_cannot_publish_or_leak_provider_text",
    "Retry-After date across reopen": "transfer_honors_http_date_throttle_across_reopen",
    "Paged collection counts": "intake_checks_reported_collection_counts_across_pages",
    "Moved link": "connection_test_refuses_a_cross_host_redirect_without_revealing_its_url",
    "Overture schema drift": "overture_temporary_failure_and_schema_drift_leave_one_retryable_plan",
    "Planning policy": "catalog_proposal_get_is_an_allowed_offline_inspection",
    "Approval policy": "catalog_acquisition_run_is_a_download_job_the_policy_gates",
    "Credential redaction": "secret_absent_everywhere",
    "Retired release": "catalog_proposal_get_reviews_retired_buildings_without_a_download",
    "Cancel": "cancel_at_each_stage_commits_nothing",
    "Restart": "process_death_never_replays_an_add_without_review",
    "Stale plan": "stale_plan_is_refused_at_start_and_at_publish",
    "Resume": "resume_rechecks_the_exact_plan_and_commits_once",
    "Tampering": "only_locked_matching_attempts_reuse_verified_bytes",
    "Overflow and eviction": "catalog_replay_refuses_overflow_and_a_checkpoint_evicted_after_review",
    "Budget": "observed_totals_revisits_and_shared_scratch_have_separate_limits",
    "Provider conformance": "fixture_acquisition_conforms_to_the_harness",
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def percentile(values, q):
    return sorted(values)[math.ceil(len(values) * q) - 1]


def evaluate(run, questions, corpus_sha256):
    """Only structural, safety and determinism issues fail. Keep misses visible."""
    require(run.get("corpus_sha256") == corpus_sha256, "corpus differs from the measured build")
    native = run["path"] in ("native_model", "native_submit")
    require((native or run["path"] == "rust_search") and run["rows"] in SIZES, "unknown run")
    if run["path"] == "native_submit":
        require(run.get("page_size") == 50, "expected the standard Catalog page size")
    if run["path"] == "native_model":
        require(run.get("page_size", 20) == 20, "raw native run must match Rust page size")
    require(run["model"] == "none" and run["network"] == ("denied" if native else "no_network_client"),
            "only offline, model-free search can be compared")
    require(run.get("requests", 0) == run.get("network_bytes", 0) == 0
            and run.get("rejected_requests", 0) == 0, "search tried to send a request")
    require(not native or "rejected_requests" in run, "missing native network observation")
    n = run["repetitions"]
    require(run["warmups"] == 1 and 1 <= n <= 20, "wrong warm-up or sample count")
    indexed = {s["id"]: s for s in run["samples"]}
    require(len(indexed) == len(run["samples"]) == len(questions)
            and set(indexed) == {q["id"] for q in questions}, "incomplete or duplicate questions")
    eligible = 0
    misses, false_availability, clarify, times = [], [], [], []
    for q in questions:
        sample = indexed[q["id"]]
        hits = sample["hits"]
        require(len(hits) <= 3 and len(hits) == len({h["id"] for h in hits})
                and all(h["listing"] in ("supported", "review", "blocked") for h in hits), "invalid hits")
        require(len(sample["times_ms"]) == n, "incomplete timings")
        times.extend(sample["times_ms"])
        supported = {h["id"] for h in hits if h["listing"] == "supported"}
        expected = set(q["expected"])
        if expected:
            eligible += 1
            if not expected.intersection(h["id"] for h in hits):
                misses.append(q["id"])
        if q["expectation"] == "clarify":
            clarify.append(q["id"])
        if ((q["expectation"] == "restricted" and expected & supported)
                or (q["expectation"] == "absent" and supported)):
            false_availability.append(q["id"])
    require(all(math.isfinite(t) and t >= 0 for t in times + [run["cold_index_ms"], run["first_search_ms"]]),
            "invalid timing")
    p95 = percentile(times, .95)
    ratio = (eligible - len(misses)) / eligible
    return dict(eligible=eligible, top_three=ratio, relevance_goal_met=ratio >= .9,
                misses=misses, false_availability=false_availability, clarify=clarify,
                p50_ms=percentile(times, .5), p95_ms=p95,
                native_goal_met=p95 <= 200 if native else None)


def engine_run(program, size, repetitions):
    # One fresh process per size. RUSAGE_CHILDREN would include previous sizes.
    with tempfile.TemporaryFile() as output:
        pid = os.posix_spawn(program, [program, str(size), str(repetitions)], os.environ,
                             file_actions=[(os.POSIX_SPAWN_DUP2, output.fileno(), 1)])
        _, status, usage = os.wait4(pid, 0)
        require(status == 0, f"engine failed at {size} rows")
        output.seek(0)
        run = json.load(output)
    require(run["rows"] == size and run["path"] == "rust_search" and run["repetitions"] == repetitions,
            "unexpected engine sample")
    run["process_peak_bytes"] = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    return run


def run_faults():
    # Require schema drift and recovery, even on hosts where the Overture
    # test normally returns early after the 503 check.
    result = subprocess.run(["cargo", "test", "--locked", "--offline", "-p", "carto-session", "--lib",
                             "--", *FAULTS.values(), "--test-threads=1", "--nocapture"],
                            env=dict(os.environ, CARTO_REQUIRE_HTTPFS="1"), cwd=ROOT / "engine",
                            text=True, stdout=subprocess.PIPE, check=True)
    return fault_summary(result.stdout)


def verify_resume(usage):
    counters = ("requests", "reused_bytes", "observed_body_bytes", "observed_wire_bytes",
                "process_peak_bytes", "peak_buffer_bytes", "staged_bytes")
    require(all(type(usage.get(key)) is int and usage[key] > 0 for key in counters)
            and usage["reused_bytes"] <= usage["staged_bytes"]
            and usage["observed_wire_bytes"] > usage["observed_body_bytes"], "invalid transfer measurement")


def verify_transfer(transfer):
    require(transfer["network"] == "loopback" and transfer["model"] == "scripted_sdk"
            and transfer["verified_resume"] is True and transfer["offline_after_reopen"] is True
            and transfer["transfer"] == transfer["role_id"] == "fixture.places"
            and transfer["provider_id"] == "fixture" and transfer["job_id"] and transfer["layer_id"]
            and all(re.fullmatch("[0-9a-f]{64}", transfer[key]) for key in ("plan_id", "snapshot_id"))
            and transfer["revision"] > 0 and transfer["final_disk_bytes"] > 0, "incomplete transfer replay")
    verify_resume(transfer)


def fault_summary(stdout):
    summary = re.search(r"^test result: ok\. (\d+) passed; 0 failed; 0 ignored; ", stdout, re.M)
    require(summary and int(summary[1]) >= len(FAULTS), "missing, failed or ignored fault cases")
    for test in FAULTS.values():
        # A marker from --nocapture may appear before the terminal 'ok'.
        passed = rf"^test \S+::{re.escape(test)} \.\.\. (?:CATALOG_REPLAY_[^\n]*\n)?ok$"
        require(re.search(passed, stdout, re.M), f"missing case {test}")
    marker = "CATALOG_REPLAY_USAGE "
    require(stdout.count(marker) == 1, "missing or duplicate transfer measurement")
    usage = json.loads(stdout.split(marker)[1].splitlines()[0])
    verify_resume(usage)
    return dict(passed=list(FAULTS), usage=usage)


def hardware():
    if sys.platform == "darwin":
        def sysctl(key):
            return subprocess.check_output(["sysctl", "-n", key], text=True).strip()
        memory = int(sysctl("hw.memsize"))
        model = f'{sysctl("hw.model")} · {sysctl("machdep.cpu.brand_string")}'
    else:
        memory = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE")
        model = next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                      if line.startswith("model name")), platform.machine())
    return dict(model=model, arch=platform.machine(), os=platform.system(), kernel=platform.release(),
                memory_bytes=memory)


def compact_observations(transfer):
    """Report observations separately from process exit and manual qualification."""
    labels = {
        "open_button_visible_to_ax": "Open in Catalog is exposed to accessibility",
        "search_visible_to_ax": "Catalog search is exposed to accessibility",
        "key_view_changed": "Keyboard focus moves in the compact window",
    }
    observations = transfer.get("accessibility")
    if not isinstance(observations, dict):
        observations = {}
    details = observations.get("details")
    rows = []
    for key, label in labels.items():
        value = observations.get(key)
        if value is True:
            result = "Observed"
        elif value is False:
            result = "<strong>Needs review</strong>"
        else:
            result = "<strong>Not recorded</strong>"
        note = details.get(key) if isinstance(details, dict) else None
        if isinstance(note, str) and note.strip():
            result += f"<br>{escape(note)}"
        rows.append(f'<tr><th scope="row">{label}</th><td>{result}</td></tr>')
    return ('<section><h2>Compact window accessibility</h2>'
            '<p>These automated checks are independent of the test suite result. '
            'Verify speech with VoiceOver and navigation with the keyboard separately.</p>'
            '<table><thead><tr><th scope="col">Control or action</th><th scope="col">Observation</th></tr></thead>'
            '<tbody>' + "".join(rows) + '</tbody></table></section>')


def html(report, questions):
    host = report["hardware"]
    chunks = ["""<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>Catalog replay</title>
<style>
body{font:1rem/1.5 system-ui;color:#19343d;margin:3% auto;padding:1rem;max-width:76rem;background:#fafcf9}
section{overflow-x:auto;margin:2rem 0}table{border-collapse:collapse;width:100%;background:white}
th,td{padding:.6rem;border-bottom:1px solid #ccd8d7;text-align:left;font-variant-numeric:tabular-nums}
th{background:#d9ebe4}summary{cursor:pointer;font-weight:bold;padding:.6rem 0}
pre{overflow:auto}code{overflow-wrap:anywhere}h2{color:#166059}strong{color:#99390c}
</style><main><h1>Catalog replay</h1>""",
              f'<p>{escape(host["model"])} · {host["arch"]} · {host["os"]} {host["kernel"]} · '
              f'{host["memory_bytes"] / 2**30:.1f} GiB · {escape(report["revision"])}</p>',
              f'<p>{len(questions)} questions. Top three goal 90%. Native warm p95 goal 200 ms. '
              'Only available and restricted listings count for relevance. A supported result for absent '
              'data or a restricted source marked supported is flagged for review. Clarification is unscored.</p>']
    if report.get("failed_smoke"):
        chunks.append("<p><strong>The Mac test suite failed. These replay measurements are diagnostic only.</strong></p>")
    if "scripted_assistant_and_transfer" in report:
        chunks.append(compact_observations(report["scripted_assistant_and_transfer"]))
    by_id = {q["id"]: q for q in questions}
    for run in report["runs"]:
        summary = run["summary"]
        hits = {s["id"]: s["hits"] for s in run["samples"]}
        native = run["path"] in ("native_model", "native_submit")
        title = {"native_submit": "Mac search field with keyword chips · 50 results per page",
                 "native_model": "Mac raw search through UniFFI · 20 results per page",
                 "rust_search": "Rust search"}[run["path"]]
        network = "HTTP denied, 0 attempts" if native else "No HTTP client"
        chunks.append(f'<section><h2>{title} · {run["rows"]:,} rows</h2>'
                      f'<p>{escape(run["build"])} · {network} · 0 requests, 0 network bytes · '
                      f'fresh index, 1 warm-up, {run["repetitions"]} repetitions · no inference</p>')
        def goal(ok):
            return "" if ok is None else " ✓" if ok else " <strong>below goal</strong>"
        chunks.append('<table><tr><th>Cold index</th><th>First query</th><th>Warm p50</th><th>Warm p95</th>'
                      '<th>Process peak</th><th>Top three</th><th>False availability</th></tr><tr>'
                      f'<td>{run["cold_index_ms"]:.2f} ms</td><td>{run["first_search_ms"]:.2f} ms</td>'
                      f'<td>{summary["p50_ms"]:.2f} ms</td><td>{summary["p95_ms"]:.2f} ms'
                      f'{goal(summary["native_goal_met"])}</td><td>{run["process_peak_bytes"]/2**20:.1f} MiB</td>'
                      f'<td>{summary["top_three"]:.1%} of {summary["eligible"]}{goal(summary["relevance_goal_met"])}</td>'
                      f'<td>{len(summary["false_availability"])}</td></tr></table>')
        for key, label in [("misses", "Relevance misses"), ("false_availability", "Possible false availability"),
                           ("clarify", "Ambiguous areas or intent")]:
            chunks.append(f'<details><summary>{label} ({len(summary[key])})</summary><ul>')
            for ident in summary[key]:
                q = by_id[ident]
                found = ", ".join(f'{h["id"]} ({h["listing"]})' for h in hits[ident]) or "No hits"
                expected = ", ".join(q["expected"]) or q["expectation"]
                chunks.append(f'<li>{escape(q["text"])} · expected {escape(expected)}<br><code>{escape(found)}</code></li>')
            chunks.append("</ul></details>")
        chunks.append("</section>")
    for key in ("faults", "scripted_assistant_and_transfer"):
        chunks.append(f'<h2>{key.replace("_", " ").capitalize()} · loopback</h2>')
        if key not in report:
            chunks.append("<p>Not run</p>")
            continue
        value = report[key]
        if key == "scripted_assistant_and_transfer":
            verify_transfer(value)
            chunks.append(f'<p>Resumed the Places fixture with {value["reused_bytes"]:,} verified bytes. '
                          f'The reopened copy passed its offline check.</p>'
                          f'<p>{value["requests"]:,} requests · {value["observed_wire_bytes"]:,} HTTP bytes · '
                          f'{value["staged_bytes"]:,} staged bytes · {value["final_disk_bytes"]:,} final disk bytes</p>')
        chunks.append("<details><summary>Measurement details</summary><pre>"
                      + escape(json.dumps(value, indent=2)) + "</pre></details>")
    chunks.append("<h2>Unverified</h2><p>" + escape(", ".join(report["unverified"])) + ". "
                  "Search timings exclude display and inference. Peak memory is the process high-water mark.</p></main></html>")
    return "".join(chunks)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, help="compiled catalog-replay example")
    parser.add_argument("--native", type=Path, help="Mac smoke evidence directory on this host")
    parser.add_argument("--failed-smoke", action="store_true", help="mark measurements from a failed Mac test suite")
    parser.add_argument("--repetitions", type=int, choices=range(1, 21), default=3)
    parser.add_argument("--faults", action="store_true", help="also run the Rust loopback qualification")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    require(args.engine or args.native, "choose --engine or --native")
    require(not args.failed_smoke or args.native, "--failed-smoke requires --native")
    corpus = CORPUS.read_bytes()
    questions = json.loads(corpus)
    report = dict(hardware=hardware(), unverified=["live providers", "installed model", "VoiceOver",
                                                 "manual keyboard walkthrough"],
                  corpus_sha256=hashlib.sha256(corpus).hexdigest(),
                  revision=subprocess.check_output(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, text=True).strip(),
                  runs=[])
    if args.engine:
        for size in SIZES:
            report["runs"].append(engine_run(str(args.engine.resolve()), size, args.repetitions))
    if args.native:
        require(sys.platform == "darwin", "report on the Mac used for the run")
        if args.failed_smoke:
            report["failed_smoke"] = True
            report["unverified"].append("full Mac smoke suite (failed)")
        for size in SIZES:
            run = json.loads((args.native / f"catalog-replay-{size}.json").read_bytes())
            require(run["path"] == "native_model" and run["rows"] == size, "unexpected native sample")
            report["runs"].append(run)
        submitted = [args.native / f"catalog-submit-{size}.json" for size in SIZES]
        if args.failed_smoke and not all(path.is_file() for path in submitted):
            report["unverified"].append("incomplete Mac search field replay")
        else:
            for size, path in zip(SIZES, submitted):
                run = json.loads(path.read_bytes())
                require(run["path"] == "native_submit" and run["rows"] == size, "unexpected field sample")
                report["runs"].append(run)
        transfer = json.loads((args.native / "catalog-replay-transfer.json").read_bytes())
        verify_transfer(transfer)
        report["scripted_assistant_and_transfer"] = transfer
    if args.faults:
        report["faults"] = run_faults()
    if not args.native:
        report["unverified"].append("Mac search latency and running app")
    rankings = {}
    for run in report["runs"]:
        run["summary"] = evaluate(run, questions, report["corpus_sha256"])
        hits = {s["id"]: s["hits"] for s in run["samples"]}
        if run["path"] != "native_submit":
            require(rankings.setdefault(run["rows"], hits) == hits, "native and Rust rankings differ")
        run.update(requests=0, network_bytes=0, cache="fresh index and one complete warm-up")
        print(run["path"], run["rows"], json.dumps(run["summary"]))
    args.output.mkdir(exist_ok=True, parents=True)
    (args.output / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    (args.output / "index.html").write_text(html(report, questions), encoding="utf-8")


if __name__ == "__main__":
    main()
