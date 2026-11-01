"""Exercise the real merge queue with controlled GitHub responses, never a merge."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "merge-queue.sh"
HEAD = "a" * 40


def run_record(number, conclusion="success", status="completed", head=HEAD):
    return {"databaseId": number, "headSha": head, "status": status,
            "conclusion": conclusion, "url": f"https://example.invalid/runs/{number}"}


def jobs(app="success"):
    return [{"name": name, "status": "completed", "conclusion": conclusion,
             "url": f"https://example.invalid/jobs/{index}"}
            for index, (name, conclusion) in enumerate([
                ("Guard (Linux)", "success"), ("Engine (Rust)", "success"), ("App (Xcode)", app)])]


class MergeQueueTests(unittest.TestCase):
    def queue(self, runs, selected=None, app_needed=False, older=None, env=None, branch=None):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / ".git").mkdir()
            (root / ".claude").mkdir()
            scripts = root / "scripts"
            scripts.mkdir()
            shutil.copy2(SCRIPT, scripts / SCRIPT.name)
            # The fake plan tool must drain its stdin: the queue pipes `jq` into it, and a
            # fake that exits first gives jq a broken pipe, which pipefail turns into exit
            # 141 for the whole script (seen on a loaded CI runner).
            (scripts / "local_ci_plan.py").write_text(
                "import sys\nsys.stdin.read()\nprint('yes' if sys.argv[1] == 'ci-needed' else "
                + repr("yes" if app_needed else "no") + ")\n")
            binary = root / "bin"
            binary.mkdir()
            git = binary / "git"
            git.write_text("#!/usr/bin/env python3\nimport os\nprint(os.environ['QUEUE_TEST_ROOT'] + '/.git')\n")
            git.chmod(0o755)
            fixture = {"runs": runs, "selected": selected, "older": older, "branch": branch}
            (root / "fixture.json").write_text(json.dumps(fixture))
            gh = binary / "gh"
            gh.write_text('''#!/usr/bin/env python3
import json, os, pathlib, sys
root = pathlib.Path(os.environ["QUEUE_TEST_ROOT"])
args = sys.argv[1:]
with (root / "calls.jsonl").open("a") as stream:
    stream.write(json.dumps(args) + "\\n")
fixture = json.loads((root / "fixture.json").read_text())
older = fixture.get("older")  # an older approved pull request (#700, head "b"*40) and its CI runs
if args[:2] == ["pr", "list"]:
    if older: print(700)
    print(756)
elif args[:2] == ["pr", "view"]:
    if args[2] == "700":
        labels = [{"name": n} for n in (older.get("labels") or ["approved"])]
        print(json.dumps({"number":700,"isDraft":False,"mergeable":"MERGEABLE","headRefName":older.get("branch") or "issue-700-slice",
            "headRefOid":"b"*40,"labels":labels,"files":[{"path":"engine/src/lib.rs"}]}))
    else:
        print(json.dumps({"number":756,"isDraft":False,"mergeable":"MERGEABLE","headRefName":fixture.get("branch") or "issue-756-slice",
            "headRefOid":"a"*40,"labels":[{"name":"approved"}],"files":[{"path":"engine/src/lib.rs"}]}))
elif args[:2] == ["run", "list"]:
    if "--branch" in args:
        print("")
    elif args[args.index("--commit")+1] == "b"*40:
        print(json.dumps(older["runs"]))
    else:
        assert args[args.index("--commit")+1] == "a"*40
        assert args[args.index("--workflow")+1] == "ci.yml"
        assert args[args.index("--event")+1] == "pull_request"
        print(json.dumps(fixture["runs"]))
elif args[:2] == ["run", "view"]:
    if older and older.get("selected") and int(args[2]) == older["selected"]["databaseId"]:
        print(json.dumps(older["selected"]))
    else:
        assert int(args[2]) == fixture["selected"]["databaseId"]
        print(json.dumps(fixture["selected"]))
elif args[:2] in (["pr", "merge"], ["pr", "edit"], ["pr", "comment"]):
    pass
else:
    raise AssertionError(args)
''')
            gh.chmod(0o755)
            result = subprocess.run(["bash", str(scripts / SCRIPT.name)], text=True,
                capture_output=True, env={**os.environ, "QUEUE_TEST_ROOT": str(root),
                "PATH": str(binary) + os.pathsep + os.environ["PATH"], **(env or {})})
            calls = [json.loads(line) for line in (root / "calls.jsonl").read_text().splitlines()]
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            return calls

    def test_a_tooling_pull_request_is_not_held_behind_slices(self):
        green = run_record(1); green["jobs"] = jobs()
        pending = run_record(2, conclusion=None, status="in_progress", head="b" * 40)
        pending["jobs"] = [{"name": "Engine (Rust)", "status": "in_progress", "conclusion": None,
                            "url": "https://example.invalid/jobs/9"}]
        calls = self.queue([green], selected=green, older={"runs": [pending], "selected": pending}, branch="merge-queue-tweak")
        self.assertTrue(any(call[:3] == ["pr", "merge", "756"] for call in calls), calls)

    def test_a_pending_tooling_pull_request_does_not_hold_slices(self):
        green = run_record(1); green["jobs"] = jobs()
        pending = run_record(2, conclusion=None, status="in_progress", head="b" * 40)
        pending["jobs"] = [{"name": "Engine (Rust)", "status": "in_progress", "conclusion": None,
                            "url": "https://example.invalid/jobs/9"}]
        calls = self.queue([green], selected=green, older={"runs": [pending], "selected": pending, "branch": "prune-tweak"})
        self.assertTrue(any(call[:3] == ["pr", "merge", "756"] for call in calls), calls)

    def test_green_pull_request_waits_for_an_older_ci_failed_one_within_its_repair_window(self):
        green = run_record(1); green["jobs"] = jobs()
        calls = self.queue([green], selected=green, older={"labels": ["approved", "ci-failed"], "runs": [], "selected": None})
        self.assert_not_merged(calls)
        # After the window the older one no longer holds the queue.
        calls = self.queue([green], selected=green, older={"labels": ["approved", "ci-failed"], "runs": [], "selected": None},
                           env={"REPAIR_WINDOW_MIN": "0"})
        self.assertTrue(any(call[:3] == ["pr", "merge", "756"] for call in calls), calls)

    def test_green_pull_request_waits_for_an_older_one_whose_ci_is_pending(self):
        green = run_record(1); green["jobs"] = jobs()
        pending = run_record(2, conclusion=None, status="in_progress", head="b" * 40)
        pending["jobs"] = [{"name": "Engine (Rust)", "status": "in_progress", "conclusion": None,
                            "url": "https://example.invalid/jobs/9"}]
        calls = self.queue([green], selected=green, older={"runs": [pending], "selected": pending})
        self.assert_not_merged(calls)
        # Once the older one is green it merges first, in number order.
        older_green = run_record(3, head="b" * 40); older_green["jobs"] = jobs()
        calls = self.queue([green], selected=green, older={"runs": [older_green], "selected": older_green})
        merged = [call[2] for call in calls if call[:2] == ["pr", "merge"]]
        self.assertEqual(merged, ["700", "756"], calls)

    def assert_not_merged(self, calls):
        self.assertFalse(any(call[:2] == ["pr", "merge"] for call in calls), calls)

    def test_later_all_skipped_run_cannot_hide_coherent_green_run(self):
        good = {**run_record(1), "jobs": jobs()}
        calls = self.queue([run_record(2, "skipped"), run_record(1)], good)
        merge = next(call for call in calls if call[:2] == ["pr", "merge"])
        self.assertEqual(merge[merge.index("--match-head-commit") + 1], HEAD)

    def test_newer_real_pending_run_never_falls_back_to_old_success(self):
        pending = {**run_record(2, "", "in_progress"), "jobs": []}
        self.assert_not_merged(self.queue([run_record(2, "", "in_progress"), run_record(1)], pending))

    def test_newer_real_failure_blocks_old_success_and_marks_failed(self):
        failure = {**run_record(2, "failure"), "jobs": jobs("failure")}
        calls = self.queue([run_record(2, "failure"), run_record(1)], failure)
        self.assert_not_merged(calls)
        self.assertTrue(any(call[:2] == ["pr", "edit"] and "ci-failed" in call for call in calls))

    def test_successful_run_still_requires_all_expected_jobs(self):
        for missing in ["Guard (Linux)", "Engine (Rust)", "App (Xcode)"]:
            with self.subTest(missing=missing):
                selected = {**run_record(1), "jobs": [job for job in jobs() if job["name"] != missing]}
                self.assert_not_merged(self.queue([run_record(1)], selected))

    def test_only_skipped_or_other_head_results_do_not_authorize_merge(self):
        self.assert_not_merged(self.queue([run_record(2, "skipped"), run_record(1, head="b" * 40)]))

    def test_rerun_or_head_change_between_list_and_view_prevents_merge(self):
        for selected in [{**run_record(1, "", "in_progress"), "jobs": []},
                         {**run_record(1, head="b" * 40), "jobs": jobs()}]:
            with self.subTest(selected=selected):
                self.assert_not_merged(self.queue([run_record(1)], selected))

    def test_app_failure_blocks_even_an_inconsistent_successful_summary(self):
        self.assert_not_merged(self.queue([run_record(1)], {**run_record(1), "jobs": jobs("failure")}))

    def test_app_pending_or_invalid_result_never_authorizes_merge(self):
        for status, conclusion in [("queued", ""), ("in_progress", "success"),
                                   ("completed", ""), ("completed", None),
                                   ("completed", "neutral"), ("completed", "cancelled")]:
            with self.subTest(status=status, conclusion=conclusion):
                selected_jobs = jobs()
                selected_jobs[-1].update(status=status, conclusion=conclusion)
                self.assert_not_merged(self.queue([run_record(1)],
                    {**run_record(1), "jobs": selected_jobs}))

    def test_path_filtered_app_skip_retains_required_guard_and_engine(self):
        calls = self.queue([run_record(1)], {**run_record(1), "jobs": jobs("skipped")})
        self.assertTrue(any(call[:2] == ["pr", "merge"] for call in calls))

    def test_app_affecting_paths_require_app_success(self):
        for conclusion in ["skipped", "success"]:
            with self.subTest(conclusion=conclusion):
                calls = self.queue([run_record(1)], {**run_record(1), "jobs": jobs(conclusion)}, app_needed=True)
                merged = any(call[:2] == ["pr", "merge"] for call in calls)
                self.assertEqual(merged, conclusion == "success")


if __name__ == "__main__":
    unittest.main()
