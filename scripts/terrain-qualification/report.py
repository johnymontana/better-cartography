#!/usr/bin/env python3
"""Reduce bounded native receipts. Never render, launch, repair or discard outliers.
A frozen cohort manifest assigns observed originating request IDs to cold/warm
attempts. Missing/failed attempts are retained and make the cohort incomplete.
"""
import argparse
import json
import math
from pathlib import Path

MAX_BYTES = 16 * 1024 * 1024 + 1024
MAX_LINES = 4096
MAX_SAMPLES = 256

def summary(values):
    if not values:
        return None
    values = sorted(values)
    n = len(values)
    return {"count": n, "p50_seconds": (values[(n - 1) // 2] + values[n // 2]) / 2,
            "p95_seconds": values[math.ceil(0.95 * n) - 1], "max_seconds": values[-1]}

def reduce(records, manifest):
    cohorts = []
    terminal = [record for record in records if record.get("event") in ("recording_stopped", "draw_failed")]
    expected_total = sum(len(cohort["samples"]) for cohort in manifest["cohorts"])
    if expected_total > MAX_SAMPLES:
        raise ValueError("cohort manifest exceeds 256 attempt cap")
    seen_attempts = set()
    for cohort in manifest["cohorts"]:
        outcomes = []
        if not cohort["samples"]:
            raise ValueError("empty cohort")
        for attempt in cohort["samples"]:
            request = attempt["origin_request_id"]
            if attempt["kind"] not in ("cold", "warm"):
                raise ValueError("attempt kind must be cold or warm")
            if request is not None and not isinstance(request, str):
                raise ValueError("originating request must be a string or null")
            attempted = attempt.get("attempted", bool(request))
            if not isinstance(attempted, bool):
                raise ValueError("attempted must be a boolean")
            if not request:
                # A real edit may never create a request. Preserve that failed
                # attempt without inventing an ID; untouched template slots are
                # separately pending and can never complete a cohort either.
                outcomes.append({"attempt": attempt, "status": "UNMET",
                    "attempt_state": "attempted" if attempted else "not_attempted",
                    "reason": "no_originating_request" if attempted else "attempt_not_recorded",
                    "first_presentation": None, "additional_presentations": [], "unqualified_records": []})
                continue
            if not attempted:
                raise ValueError("an unattempted slot cannot have an originating request")
            key = (cohort["renderer_id"], request)
            if key in seen_attempts:
                raise ValueError("repeated originating request cannot count as another recomputation")
            seen_attempts.add(key)
            matches = []
            rejected = []
            for record in records:
                for image in record.get("images", []):
                    if image.get("origin_request_id") != request:
                        continue
                    reasons = list(record.get("unqualified_reasons", [])) + list(image.get("unqualified_reasons", []))
                    if record.get("renderer_id") != cohort["renderer_id"]:
                        reasons.append("different_renderer")
                    if image.get("requested_quality") != "final" or image.get("image_quality") != "final":
                        reasons.append("not_final")
                    if image.get("cpu_nodes", 0) + image.get("metal_nodes", 0) <= 0:
                        reasons.append("no_numeric_execution")
                    if image.get("stage") != "ready" or image.get("origin_request_id") != image.get("current_request_id"):
                        reasons.append("not_current_ready_image")
                    if record.get("event") != "presented":
                        reasons.append("not_a_presentation")
                    if (record.get("target_width"), record.get("target_height")) != (cohort["width"], cohort["height"]):
                        reasons.append("wrong_backing_size")
                    if (image.get("width"), image.get("height")) != (cohort["width"], cohort["height"]):
                        reasons.append("image_not_native_output_size")
                    interval = (image.get("request_to_present_lower_seconds"), image.get("request_to_present_upper_seconds"))
                    if not all(isinstance(v, (float, int)) and math.isfinite(v) and v >= 0 for v in interval):
                        reasons.append("missing_or_invalid_interval")
                    elif interval[1] < interval[0]:
                        reasons.append("reversed_interval")
                    if reasons:
                        rejected.append({"frame": record.get("frame"), "event": record.get("event"), "reasons": sorted(set(reasons))})
                    else:
                        matches.append({"frame": record["frame"], "presented_time": record["presented_time"],
                                        "image_id": image["image_id"], "lower_seconds": interval[0], "upper_seconds": interval[1],
                                        "cpu_nodes": image["cpu_nodes"], "metal_nodes": image["metal_nodes"], "cache_hits": image["cache_hits"]})
            matches.sort(key=lambda item: item["presented_time"])
            outcomes.append({"attempt": attempt, "attempt_state": "attempted",
                             "status": "presented" if matches else "UNMET",
                             "first_presentation": matches[0] if matches else None,
                             "additional_presentations": matches[1:], "unqualified_records": rejected})
        warm = [item for item in outcomes if item["attempt"]["kind"] == "warm"]
        cold = [item for item in outcomes if item["attempt"]["kind"] == "cold"]
        complete = len(warm) >= 10 and len(cold) >= 1 and all(item["status"] == "presented" for item in outcomes) and not terminal
        warm_summary = summary([item["first_presentation"]["upper_seconds"] for item in warm if item["first_presentation"]])
        cohorts.append({"name": cohort["name"], "complete": complete, "outcomes": outcomes,
                        "warm_upper_bound": warm_summary,
                        "target_status": ("NOT_APPLICABLE_512" if max(cohort["width"], cohort["height"]) != 2048
                                          else "PASS" if complete and warm_summary["p95_seconds"] <= 2 else "UNMET"),
                        "limitations": "Internal terrain request to actual drawable; not user-keystroke latency. Warm cache/source state requires independent manifest proof."})
    return {"cohorts": cohorts, "terminal_records": terminal, "all_raw_records_retained": len(records),
            "qualification": "PARTIAL RECEIPT ONLY; source/integrity/cancel/RSS/export/human gates remain separately required"}

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", required=True, type=Path)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists():
        raise ValueError("refusing to overwrite a report")
    if args.log.stat().st_size > MAX_BYTES or args.manifest.stat().st_size > 1024 * 1024:
        raise ValueError("input exceeds declared report bound")
    lines = args.log.read_text().splitlines()
    if len(lines) > MAX_LINES:
        raise ValueError("too many JSONL records")
    records = [json.loads(line) for line in lines]
    report = reduce(records, json.loads(args.manifest.read_text()))
    args.out.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")

if __name__ == "__main__":
    main()
