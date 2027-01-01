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


IOS = {"path": "app/iOS/Reader/App.swift", "changeType": "ADDED"}


def ios_run():
    gate = jobs("skipped")
    gate[1]["conclusion"] = "skipped"
    gate[0]["steps"] = [{"name": "iOS-only changes", "conclusion": "success"}]
    return {**run_record(1), "jobs": gate}


class MergeQueueTests(unittest.TestCase):
    def queue(self, runs, selected=None, app_needed=False, older=None, env=None, branch=None,
              files=None, pages=None, checked_head=HEAD, base="main", slots=None):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / ".git").mkdir()
            (root / ".claude").mkdir()
            scripts = root / "scripts"
            scripts.mkdir()
            shutil.copy2(SCRIPT, scripts / SCRIPT.name)
            shutil.copy2(SCRIPT.with_name("local_ci_plan.py"), scripts / "local_ci_plan.py")
            shutil.copy2(SCRIPT.with_name("ci_window.py"), scripts / "ci_window.py")
            binary = root / "bin"
            binary.mkdir()
            git = binary / "git"
            git.write_text("#!/usr/bin/env python3\nimport os\nprint(os.environ['QUEUE_TEST_ROOT'] + '/.git')\n")
            git.chmod(0o755)
            if files is None:
                files = [{"path": "app/New.swift" if app_needed else "engine/src/lib.rs", "changeType": "MODIFIED"}]
            fixture = {"runs": runs, "selected": selected, "older": older, "branch": branch,
                       "files": files, "pages": pages, "checked_head": checked_head,
                       "base": base, "slots": slots}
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
        print(json.dumps({"number":700,"isDraft":False,"baseRefName":"main","mergeable":"MERGEABLE","headRefName":older.get("branch") or "issue-700-slice",
            "headRefOid":"b"*40,"labels":labels,"changedFiles":1,"files":[older.get("file", {"path":"engine/src/lib.rs","changeType":"MODIFIED"})]}))
    elif args[-1] == "headRefOid,updatedAt":
        print(json.dumps({"headRefOid":fixture["checked_head"], "updatedAt":"2026-11-01T00:00:00Z"}))
    else:
        print(json.dumps({"number":756,"isDraft":False,"baseRefName":fixture["base"],"mergeable":"MERGEABLE","headRefName":fixture.get("branch") or "issue-756-slice",
            "headRefOid":"a"*40,"labels":[{"name":"approved"}],"files":fixture["files"],
            "changedFiles":len(fixture["files"]), "updatedAt":"2026-11-01T00:00:00Z"}))
elif args[0] == "api" and fixture["slots"] is not None and "/files?" in args[2]:
    print(json.dumps({"filename":"engine/src/lib.rs","status":"modified"}))
elif args[0] == "api" and fixture["slots"] is not None:
    assert "--paginate" in args
    for n, sha in fixture["slots"]:
        print(json.dumps({"number":n,"state":"open","draft":False,"labels":[{"name":"approved"}],
            "head":{"sha":sha,"ref":"issue-test"},"base":{"ref":"main"}}))
elif args[0] == "api":
    assert "--paginate" in args and args[-1].endswith("/pulls/756/files?per_page=100")
    for page in fixture["pages"]:
        print(json.dumps(page))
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
elif args[:2] in (["pr", "merge"], ["pr", "edit"], ["pr", "comment"], ["run", "rerun"]):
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

    def test_app_rename_into_docs_cannot_bypass_ci_or_skip_app(self):
        files = [{"path": "docs/retired.md", "changeType": "RENAMED"}]
        pages = [[{"filename": "docs/retired.md", "previous_filename": "app/Old.swift", "status": "renamed"}]]
        calls = self.queue([], files=files, pages=pages)
        self.assert_not_merged(calls)
        self.assertTrue(any("--commit" in call for call in calls))
        for conclusion in ("skipped", "success"):
            calls = self.queue([run_record(1)], {**run_record(1), "jobs": jobs(conclusion)}, files=files, pages=pages)
            self.assertEqual(any(call[:2] == ["pr", "merge"] for call in calls), conclusion == "success")

    def test_ordinary_docs_skip_without_an_api_call_and_only_docs_renames_still_skip(self):
        files = [{"path": "docs/new.md", "changeType": "MODIFIED"}]
        calls = self.queue([], files=files)
        self.assertFalse(any(call[0] == "api" for call in calls))
        self.assertTrue(any(call[:2] == ["pr", "merge"] for call in calls))
        files = [{"path": "docs/new.md"}]  # older gh omits changeType
        page = [{"filename": "docs/new.md", "previous_filename": "docs/old.md", "status": "renamed"}]
        self.assertTrue(any(call[:2] == ["pr", "merge"] for call in self.queue([], files=files, pages=[page])))
        self.assert_not_merged(self.queue([], files=files, pages=[page], checked_head="c"*40))
        self.assert_not_merged(self.queue([], files=files, pages=[[]]))
        self.assert_not_merged(self.queue([], files=files, pages=[[{"filename": "docs/new.md", "status": "renamed"}]]))

    def test_rename_beyond_file_300_is_checked(self):
        files = [{"path": f"docs/{i}.md", "changeType": "MODIFIED"} for i in range(300)]
        pages = [[{"filename": f["path"], "status": "modified"} for f in files[i:i+100]] for i in range(0, 300, 100)]
        files.append({"path": "docs/replaced.md", "changeType": "RENAMED"})
        pages.append([{"filename": "docs/replaced.md", "previous_filename": "docs/m3-status.md", "status": "renamed"}])
        calls = self.queue([], files=files, pages=pages)
        self.assert_not_merged(calls)
        self.assertTrue(any("--commit" in call for call in calls))
        pages[-1][0]["previous_filename"] = "docs/old.md"
        self.assertTrue(any(call[:2] == ["pr", "merge"] for call in self.queue([], files=files, pages=pages)))

    def test_a_tooling_pull_request_is_not_held_behind_slices(self):
        green = run_record(1); green["jobs"] = jobs()
        pending = run_record(2, conclusion=None, status="in_progress", head="b" * 40)
        pending["jobs"] = [{"name": "Engine (Rust)", "status": "in_progress", "conclusion": None,
                            "url": "https://example.invalid/jobs/9"}]
        calls = self.queue([green], selected=green, older={"runs": [pending], "selected": pending}, branch="merge-queue-tweak")
        self.assertTrue(any(call[:3] == ["pr", "merge", "756"] for call in calls), calls)

    def test_ios_only_merges_on_explicit_guard_even_while_older_mac_pr_waits(self):
        pending = run_record(2, conclusion=None, status="in_progress", head="b"*40)
        gate = ios_run()
        for jobs_seen in [gate["jobs"], gate["jobs"][:1]]:
            files = [IOS, {"path": "changelog.d/1.md", "changeType": "ADDED"}]
            calls = self.queue([gate], {**gate, "jobs": jobs_seen}, files=files,
                               older={"runs": [pending], "selected": pending})
            merge = next(call for call in calls if call[:3] == ["pr", "merge", "756"])
            self.assertEqual(merge[merge.index("--match-head-commit") + 1], HEAD)

    def test_ios_only_cannot_hold_a_mac_slice_even_during_repair(self):
        green = {**run_record(1), "jobs": jobs()}
        for labels in [["approved"], ["approved", "ci-failed"]]:
            calls = self.queue([green], green, older={"file": IOS, "runs": [], "labels": labels})
            self.assertTrue(any(call[:3] == ["pr", "merge", "756"] for call in calls), calls)

    def test_ios_only_requires_its_own_marker_and_current_head(self):
        self.assert_not_merged(self.queue([], files=[IOS]))
        for steps in [[], [{"name": "iOS-only changes", "conclusion": "skipped"}],
                      [{"name": "Defer Mac jobs", "conclusion": "success"}]]:
            gate = ios_run()
            gate["jobs"][0]["steps"] = steps
            self.assert_not_merged(self.queue([gate], gate, files=[IOS]))
        gate = ios_run()
        self.assert_not_merged(self.queue([gate], {**gate, "headSha": "c"*40}, files=[IOS]))

    def test_ios_marker_never_waives_mac_gate_for_mixed_files_or_rename(self):
        gate = ios_run()
        for other in ["app/Sources/X.swift", "engine/x.rs", "docs/m3-status.md"]:
            files = [IOS, {"path": other, "changeType": "DELETED"}]
            self.assert_not_merged(self.queue([gate], gate, files=files))
            files = [{**IOS, "changeType": "RENAMED"}]
            pages = [[{"filename": IOS["path"], "status": "renamed", "previous_filename": other}]]
            self.assert_not_merged(self.queue([gate], gate, files=files, pages=pages))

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

    def test_stacked_pr_waits_for_main_even_when_green(self):
        green = {**run_record(1), "jobs": jobs()}
        self.assert_not_merged(self.queue([green], green, base="issue-parent"))

    def test_only_explicitly_deferred_run_and_current_head_can_be_promoted(self):
        deferred = {**run_record(1), "jobs": jobs("skipped")}
        deferred["jobs"][1]["conclusion"] = "skipped"
        step = {"name": "Defer Mac jobs", "conclusion": "success"}
        deferred["jobs"][0]["steps"] = [step]
        for slots, expected in [
            ([(756, HEAD)], True),
            ([(756, "f" * 40)], False),
            ([(756, HEAD), (704, HEAD), (708, HEAD), (710, HEAD)], False),
        ]:
            calls = self.queue([deferred], deferred, slots=slots)
            self.assert_not_merged(calls)
            self.assertEqual(any(c[:3] == ["run", "rerun", "1"] for c in calls), expected)
        step["conclusion"] = "skipped"
        calls = self.queue([deferred], deferred, slots=[(756, HEAD)])
        self.assert_not_merged(calls)
        self.assertFalse(any(c[:2] == ["run", "rerun"] for c in calls))

    def test_queued_over_two_hours_is_not_cancelled_or_bypassed(self):
        queued = {**run_record(4, None, "queued", "b"*40), "createdAt": "2026-01-01T00:00:00Z"}
        green = {**run_record(5), "jobs": jobs()}
        calls = self.queue([green], green, older={"runs":[queued], "selected":queued})
        self.assert_not_merged(calls)
        self.assertFalse(any(c[:2] in (["run", "rerun"], ["run", "cancel"], ["pr", "edit"]) for c in calls))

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
