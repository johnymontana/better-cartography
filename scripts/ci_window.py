#!/usr/bin/env python3
"""Share one ordered list between hosted admission, the timer and local trains."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from local_ci_plan import ios_only


WINDOW = 3
REPO = os.environ.get("CARTO_REPO") or os.environ.get(
    "GITHUB_REPOSITORY", "johnymontana/better-cartography")


def github_ios_only(pr):
    # The open-PR list has no file inventory. REST includes rename sources,
    # which GitHub's GraphQL path field omits. Only waive a slot for a
    # complete list from the same head (REST truncates at 3,000 files).
    number = str(pr["number"])
    rows = subprocess.check_output([
        "gh", "api", "--paginate", f"repos/{REPO}/pulls/{number}/files?per_page=100",
        "--jq", ".[] | {filename, previous_filename, status} | @json"
    ], text=True)
    files = [json.loads(line) for line in rows.splitlines()]
    paths = []
    for file in files:
        paths.append(file["filename"])
        if file["status"] == "renamed":
            paths.append(file.get("previous_filename"))
        elif file["status"] not in {"added", "modified", "changed", "removed", "copied"}:
            return False
    if not all(paths) or not ios_only(paths):
        return False
    current = json.loads(subprocess.check_output([
        "gh", "pr", "view", number, "--repo", REPO, "--json", "headRefOid,changedFiles"
    ], text=True))
    return (current["headRefOid"] == pr["head"]["sha"]
            and current["changedFiles"] == len(files) == len({f["filename"] for f in files}))


def window(pulls, train=False, *, is_ios_only=None):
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
        # Bound the number of file queries once each lane is filled.
        if (is_slice and len(slices) == WINDOW) or (not is_slice and (train or tools)):
            continue
        if "ci-failed" in labels and not train:
            continue
        if is_ios_only and is_ios_only(pr):
            continue
        if train and is_slice and ("ci-failed" in labels or pr["head"]["repo"] != REPO):
            # Never skip a broken predecessor or execute a fork on the local Mac.
            break
        (slices if is_slice else tools).append((pr["number"], pr["head"]["sha"]))
    return slices + tools


def snapshot(train=False):
    # One JSON line per PR across all pages. Never truncate the oldest
    # entries just because GitHub lists newest first.
    rows = subprocess.check_output([
        "gh", "api", "--paginate", f"repos/{REPO}/pulls?state=open&per_page=100",
        "--jq", ".[] | {number, state, draft, labels, base: {ref: .base.ref}, "
        "head: {sha: .head.sha, ref: .head.ref, repo: .head.repo.full_name}} | @json"
    ], text=True)
    return window((json.loads(line) for line in rows.splitlines()), train, is_ios_only=github_ios_only)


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
