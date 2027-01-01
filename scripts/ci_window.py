#!/usr/bin/env python3
"""Share one ordered list between hosted admission, the timer and local trains."""
import argparse
import json
import os
from pathlib import Path
import subprocess


WINDOW = 3
REPO = os.environ.get("CARTO_REPO") or os.environ.get(
    "GITHUB_REPOSITORY", "johnymontana/better-cartography")


def window(pulls, train=False):
    # The merge queue lets tooling move independently of issue-* slices.
    # Keep one separate tooling slot so a queue correction can land under load.
    slices, tools = [], []
    for pr in sorted(pulls, key=lambda p: p["number"]):
        labels = {label["name"] for label in pr["labels"]}
        if pr["state"] != "open" or pr["draft"] or "approved" not in labels:
            continue
        if pr["base"]["ref"] != "main":
            continue
        is_slice = pr["head"]["ref"].startswith("issue-")
        if train and is_slice and ("ci-failed" in labels or pr["head"]["repo"] != REPO):
            # Never skip a broken predecessor or execute a fork on the local Mac.
            break
        if "ci-failed" not in labels:
            (slices if is_slice else tools).append((pr["number"], pr["head"]["sha"]))
    return slices[:WINDOW] + ([] if train else tools[:1])


def snapshot(train=False):
    # One JSON line per PR across all pages. Never truncate the oldest
    # entries just because GitHub lists newest first.
    rows = subprocess.check_output([
        "gh", "api", "--paginate", f"repos/{REPO}/pulls?state=open&per_page=100",
        "--jq", ".[] | {number, state, draft, labels, base: {ref: .base.ref}, "
        "head: {sha: .head.sha, ref: .head.ref, repo: .head.repo.full_name}} | @json"
    ], text=True)
    return window((json.loads(line) for line in rows.splitlines()), train)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list", help="print PR numbers and pinned heads for the timer")
    guard = commands.add_parser("guard", help="write a hosted Guard output")
    guard.add_argument("number", type=int)
    guard.add_argument("head")
    commands.add_parser("train", help="run local CI on the oldest reviewed main-bound PRs")
    args = parser.parse_args()
    batch = snapshot(train=args.command == "train")
    if args.command == "guard":
        deferred = "no" if (args.number, args.head) in batch else "yes"
        with open(os.environ["GITHUB_OUTPUT"], "a") as stream:
            print(f"deferred={deferred}", file=stream)
    elif args.command == "list":
        for number, head in batch:
            print(number, head)
    else:
        if not batch:
            raise SystemExit("No eligible approved pull requests")
        # GitHub's open PR list is scoped to main. A PR based on another
        # branch must wait for its parent and be retargeted before selection.
        script = Path(__file__).resolve().with_name("local-ci.sh")
        numbers = [str(number) for number, _ in batch]
        heads = ",".join(head for _, head in batch)
        print("Testing in order:", *numbers, flush=True)
        subprocess.run([str(script), *numbers], check=True,
                       env={**os.environ, "CARTO_TRAIN_HEADS": heads})


if __name__ == "__main__":
    main()
