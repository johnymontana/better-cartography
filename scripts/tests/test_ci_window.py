"""Exercise queue selection without running a build or touching GitHub."""
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch


SPEC = importlib.util.spec_from_file_location(
    "ci_window", Path(__file__).parents[1] / "ci_window.py")
ci = importlib.util.module_from_spec(SPEC)
with patch.object(sys, "path", [str(Path(__file__).parents[1]), *sys.path]):
    SPEC.loader.exec_module(ci)


def pr(n, branch="issue-test", base="main", labels=("approved",), repo=ci.REPO, **kw):
    return {"number": n, "state": "open", "draft": False,
            "labels": [{"name": name} for name in labels], "base": {"ref": base},
            "head": {"sha": str(n), "ref": branch, "repo": repo}, **kw}


class AdmissionTests(unittest.TestCase):
    def test_ios_slices_and_tools_use_no_slot_or_train_position(self):
        rows = [pr(1), pr(2, branch="ios/fix"), pr(3, labels=["approved", "ci-failed"]),
                pr(4), pr(5), pr(6, branch="ci/fix"), pr(7), pr(8)]
        lookup = lambda p: p["number"] in (1, 2, 3)
        slices = [(4, "4"), (5, "5"), (7, "7")]
        self.assertEqual(ci.window(rows, is_ios_only=lookup), slices + [(6, "6")])
        self.assertEqual(ci.window(rows, train=True, is_ios_only=lookup), slices)

    def test_only_complete_paths_on_the_listed_head_exempt_a_pr(self):
        change = {"filename": "app/iOS/x.swift", "status": "renamed",
                  "previous_filename": "scripts/ios/old.swift"}
        docs = {"filename": "changelog.d/1.md", "status": "added"}
        for files, head, expected in [
            ([change, docs], "1", True),
            ([change, docs], "old", False),
            ([change], "1", False),
            ([change, change], "1", False),
            ([{**change, "previous_filename": None}, docs], "1", False),
            ([{**change, "previous_filename": "app/Sources/old.swift"}, docs], "1", False),
        ]:
            with self.subTest(files=files, head=head), patch.object(
                    ci.subprocess, "check_output", side_effect=[
                        "\n".join(map(json.dumps, files)),
                        json.dumps({"headRefOid": head, "changedFiles": 2})]) as gh:
                self.assertEqual(ci.github_ios_only(pr(1)), expected)
                self.assertIn("--paginate", gh.call_args_list[0].args[0])

    def test_oldest_three_and_one_tooling_slot(self):
        rows = [pr(5), pr(4), pr(3), pr(2), pr(1, branch="ci/a"), pr(6, branch="ci/b")]
        self.assertEqual(ci.window(rows), [(2, "2"), (3, "3"), (4, "4"), (1, "1")])
        self.assertEqual(ci.window(rows, train=True), [(2, "2"), (3, "3"), (4, "4")])

    def test_wait_for_parent_and_current_review(self):
        rows = [pr(1, draft=True), pr(2, labels=[]), pr(3, state="closed"),
                pr(4, base="issue-2"), pr(5)]
        self.assertEqual(ci.window(rows), [(5, "5")])
        self.assertEqual(ci.window(rows, train=True), [(5, "5")])

    def test_local_train_stops_at_first_failed_or_external_slice(self):
        for blocked in (pr(3, repo="someone/fork"), pr(3, labels=["approved", "ci-failed"])):
            self.assertEqual(ci.window([pr(4), blocked, pr(1)], train=True), [(1, "1")])

    def test_guard_matches_number_and_head_together(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "output"
            with patch.dict(os.environ, GITHUB_OUTPUT=str(output)), \
                 patch.object(ci, "snapshot", return_value=[(1, "same")]):
                for number, head in (("1", "same"), ("2", "same"), ("1", "old")):
                    with patch.object(sys, "argv", ["script", "guard", number, head]):
                        ci.main()
            self.assertEqual(output.read_text().splitlines(),
                             ["deferred=no", "deferred=yes", "deferred=yes"])

    def test_pin_in_review_order_and_never_launch_an_empty_train(self):
        with patch.object(sys, "argv", ["script", "train"]), \
             patch.object(ci, "snapshot", return_value=[]) as select, \
             patch.object(ci.subprocess, "run") as run:
            with self.assertRaises(SystemExit):
                ci.main()
            run.assert_not_called()
            select.return_value = [(1173, "abc"), (1353, "def")]
            ci.main()
            select.assert_called_with(train=True)
            self.assertEqual(run.call_args.args[0][1:], ["1173", "1353"])
            self.assertEqual(run.call_args.kwargs["env"]["CARTO_TRAIN_HEADS"], "abc,def")
