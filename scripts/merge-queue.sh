#!/bin/bash
# Merges the pull requests that are ready, without a person in the loop (docs/beta-0.5.md
# rule 6, #732). Run it on a timer (`/loop 10m scripts/merge-queue.sh`, or launchd).
#
# A pull request is ready when it carries the `approved` label, is not a draft, is not
# labelled `ci-failed`, merges cleanly, and either
#   - hosted CI (.github/workflows/ci.yml) has passed on its head commit, or
#   - it changes only paths hosted CI ignores (scripts/local_ci_plan.py CI_IGNORED), so
#     no run exists and none is needed.
# Newer green slice pull requests (issue-* branches) wait while the oldest approved slice's CI
# result is not in yet, or for up to REPAIR_WINDOW_MIN (90) minutes while it is labelled
# ci-failed and being repaired; tooling and iOS-only pull requests neither wait nor hold.
# Ready pull requests merge in number order with a merge commit, pinned to the head commit
# the checks ran on, and the branch is deleted. A pull request whose checks failed, or that
# does not merge cleanly, gets the `ci-failed` label and a comment saying why; remove the
# label after fixing it. A pull request whose checks are still running is left for the
# next pass. Each decision is printed and appended to .claude/merge-queue.log.
#
# CARTO_MERGE_QUEUE_DRY_RUN=1 prints the decisions and changes nothing.
set -euo pipefail
REPO=${CARTO_REPO:-johnymontana/better-cartography}
ROOT=$(cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.." && pwd)
PLAN_TOOL=$(dirname "$0")/local_ci_plan.py
LOG=$ROOT/.claude/merge-queue.log
DRY=${CARTO_MERGE_QUEUE_DRY_RUN:-}
mkdir -p "$(dirname "$LOG")"

say() { echo "merge-queue $(date -u +%FT%TZ): $*" | tee -a "$LOG"; }
act() { if [ -n "$DRY" ]; then echo "  (dry run) $*"; else "$@"; fi; }

# Another instance must not merge the same pull request. macOS has no flock; a directory
# is created atomically and removed when this process ends. Remove a stale one by hand.
LOCK=$ROOT/.claude/merge-queue.lock
mkdir "$LOCK" 2>/dev/null || { say "another merge queue is running (or $LOCK is stale)"; exit 0; }
trap 'rmdir "$LOCK"' EXIT

prs=$(gh pr list --repo "$REPO" --label approved --state open --limit 1000 \
  --json number --jq 'sort_by(.number)[].number')
[ -n "$prs" ] || { say "nothing approved"; exit 0; }

# Oldest first: while an older approved pull request is mergeable and waiting for its CI
# run, newer ones do not merge ahead of it. Otherwise every merge conflicts the oldest
# one again (every M5 slice touches the same registration files), its repair and CI
# take longer than the next merge, and it starves; #948 was repaired four times in a day.
# The hold always ends: a run that never passes times out (up to 120 min per job once started,
# about a day if it never leaves the queue), the pull request is labelled ci-failed and
# holds nothing. A run that passed but lacks a required job does not hold either: it may
# never resolve on its own. Slices that need no CI wait like the other slices.
# The same for the oldest approved pull request while it is labelled ci-failed: it is being
# repaired (merged with main), and a newer merge in the meantime would conflict it again,
# which is how #948 was repaired five times. The window is REPAIR_WINDOW_MIN minutes from the
# moment this queue first saw the label; after that newer pull requests may pass it.
REPAIR_WINDOW_MIN=${REPAIR_WINDOW_MIN:-90}
HELD=$ROOT/.claude/merge-queue-held
mkdir -p "$HELD"
# A stamp outlives its pull request only until the next pass: one for a pull request that is
# no longer listed (merged, closed, unapproved) would cut a later repair window short.
for stamp in "$HELD"/*; do
  [ -e "$stamp" ] || continue
  grep -qx "${stamp##*/}" <<<"$prs" || rm -f "$stamp"
done
path_check() { jq -j '.[] + "\u0000"' <<<"$paths" | python3 "$PLAN_TOOL" "$1" --null; }
hold=
window_loaded=
for pr in $prs; do
  view=$(gh pr view "$pr" --repo "$REPO" \
    --json number,isDraft,mergeable,headRefOid,headRefName,baseRefName,labels,files,changedFiles,updatedAt)
  if ! jq -e '.baseRefName == "main" and any(.labels[]; .name == "approved")' <<<"$view" >/dev/null; then
    say "#$pr: waiting for main as base and current approval"
    continue
  fi
  # Only slices (issue-* branches) conflict with each other on the registration files: only
  # a Mac slice sets the hold, and only a Mac slice waits for it.
  slice=; [[ $(jq -r .headRefName <<<"$view") == issue-* ]] && slice=1
  if [ "$(jq -r .isDraft <<<"$view")" = true ]; then say "#$pr: draft; skipped"; continue; fi

  head=$(jq -r .headRefOid <<<"$view")
  # GraphQL gives only rename destinations. Before granting an exemption,
  # recover the source paths if the list is incomplete or may contain a rename
  # (older gh versions omit changeType). Never mix pages from different heads.
  paths=$(jq -c '[.files[].path]' <<<"$view")
  ci_needed=$(path_check ci-needed)
  app_needed=$(path_check app-needed)
  if { [ "$ci_needed" = no ] || [ "$app_needed" = no ]; } &&
     ! jq -e '.changedFiles > 0 and .changedFiles == (.files | length) and
       all(.files[]; .changeType | IN("ADDED","MODIFIED","CHANGED","DELETED","COPIED"))' <<<"$view" >/dev/null; then
    if ! paths=$(gh api --paginate "repos/$REPO/pulls/$pr/files?per_page=100" |
      jq -sce --argjson count "$(jq .changedFiles <<<"$view")" '
        add | select($count > 0 and length == $count and (unique_by(.filename) | length) == $count)
        | [.[] | if .status == "renamed" then .filename, .previous_filename
                 elif .status | IN("added","modified","changed","removed","copied") then .filename
                 else null end]
        | select(all(.[]; type == "string" and length > 0))') ||
       ! gh pr view "$pr" --repo "$REPO" --json headRefOid,updatedAt |
         jq -e --arg head "$head" --arg updated "$(jq -r .updatedAt <<<"$view")" \
           '.headRefOid == $head and .updatedAt == $updated' >/dev/null; then
      say "#$pr: path list incomplete or pull request changed; next pass"
      [ -n "$slice" ] && hold=${hold:-$pr}; continue
    fi
    ci_needed=$(path_check ci-needed)
    app_needed=$(path_check app-needed)
  fi
  # An iOS-only PR neither holds Mac slices (even during repair) nor waits
  # for them. Keep its CI requirement separate from the no-run docs case.
  ios_only=$(path_check ios-only)
  if [ "$ios_only" = yes ]; then slice=; fi

  if jq -e '.labels[] | select(.name == "ci-failed")' <<<"$view" >/dev/null; then
    stamp=$HELD/$pr
    [[ $(cat "$stamp" 2>/dev/null) =~ ^[0-9]+$ ]] || date +%s > "$stamp"
    age=$(( ($(date +%s) - $(cat "$stamp")) / 60 ))
    if [ -n "$slice" ] && [ -z "$hold" ] && [ "$age" -lt "$REPAIR_WINDOW_MIN" ]; then
      hold=$pr
      say "#$pr: labelled ci-failed; skipped until the label is removed (newer pull requests wait for its repair, $((REPAIR_WINDOW_MIN - age)) min left)"
    else
      say "#$pr: labelled ci-failed; skipped until the label is removed"
    fi
    continue
  fi
  rm -f "$HELD/$pr"
  case "$(jq -r .mergeable <<<"$view")" in
    CONFLICTING)
      say "#$pr: does not merge cleanly into main; labelled ci-failed"
      act gh pr edit "$pr" --repo "$REPO" --add-label ci-failed
      act gh pr comment "$pr" --repo "$REPO" --body "merge-queue: this pull request conflicts with main. Merge main into the approved branch, push, and remove the \`ci-failed\` label."
      continue;;
    MERGEABLE) ;;
    *) say "#$pr: mergeability unknown yet; next pass"; [ -n "$slice" ] && hold=${hold:-$pr}; continue;;
  esac

  if [ "$ci_needed" = no ]; then
    why="changes only paths hosted CI ignores"
  else
    # Check one coherent CI run, rather than collapsing check names across runs.
    # Unrelated label events create all-skipped runs which can hide an earlier
    # passing Guard in `gh pr checks`. Ignore those no-ops only: a newer real
    # pending or failed run must never fall back to an older passing one.
    runs=$(gh run list --repo "$REPO" --workflow ci.yml --event pull_request \
      --commit "$head" --limit 50 --json databaseId,headSha,status,conclusion,url)
    run=$(jq -c --arg head "$head" \
      '[.[] | select(.headSha == $head and .conclusion != "skipped")][0] // empty' <<<"$runs")
    if [ -z "$run" ]; then say "#$pr: no eligible CI run on $head yet; next pass"; [ -n "$slice" ] && hold=${hold:-$pr}; continue; fi
    run_id=$(jq -r .databaseId <<<"$run")
    # Re-read status and jobs together: the selected run may have been rerun
    # since listing. A different head or incomplete result cannot authorize merge.
    run=$(gh run view "$run_id" --repo "$REPO" --json headSha,status,conclusion,url,jobs,createdAt)
    if [ "$(jq -r .headSha <<<"$run")" != "$head" ]; then
      say "#$pr: CI head does not match $head; next pass"; [ -n "$slice" ] && hold=${hold:-$pr}; continue
    fi
    if [ "$(jq -r .status <<<"$run")" != completed ]; then
      if jq -e '.status == "queued" and .createdAt and (.createdAt | fromdateiso8601) < (now - 7200)' <<<"$run" >/dev/null; then
        say "#$pr: CI queued over two hours. Check runner capacity or test a local train. Keeping the gate."
      fi
      say "#$pr: CI running ($(jq -r .url <<<"$run")); next pass"; [ -n "$slice" ] && hold=${hold:-$pr}; continue
    fi
    if [ "$(jq -r .conclusion <<<"$run")" != success ]; then
      say "#$pr: CI did not pass on $head ($(jq -r .url <<<"$run")); labelled ci-failed"
      act gh pr edit "$pr" --repo "$REPO" --add-label ci-failed
      act gh pr comment "$pr" --repo "$REPO" --body "merge-queue: hosted CI did not pass on $head: $(jq -r .url <<<"$run"). Fix, push, and remove the \`ci-failed\` label."
      continue
    fi
    ci=$(jq -c .jobs <<<"$run")
    failed=$(jq -r '.[] | select(.status == "completed" and .conclusion != "success" and .conclusion != "skipped") | "\(.name) \(.url)"' <<<"$ci")
    pending=$(jq -r '.[] | select(.status != "completed") | .name' <<<"$ci")
    passed=$(jq -r '.[] | select(.status == "completed" and .conclusion == "success") | .name' <<<"$ci")
    if [ -n "$failed" ]; then
      say "#$pr: CI failed on $head ($(echo "$failed" | paste -sd, -)); labelled ci-failed"
      act gh pr edit "$pr" --repo "$REPO" --add-label ci-failed
      act gh pr comment "$pr" --repo "$REPO" --body "$(printf 'merge-queue: hosted CI failed on %s.\n\n%s\n\nFix, push, and remove the `ci-failed` label.' "$head" "$failed")"
      continue
    fi
    if [ -n "$pending" ]; then say "#$pr: CI running ($(echo "$pending" | paste -sd, -)); next pass"; [ -n "$slice" ] && hold=${hold:-$pr}; continue; fi
    # Never promote a generic skipped run. Require the explicit Guard marker,
    # both skipped Mac jobs and a live slot for this exact head. Re-run the
    # whole gate so its existing pull_request identity is preserved.
    if [ "$ios_only" = no ] && jq -e 'any(.[]; .name == "Guard (Linux)" and .conclusion == "success" and
         any(.steps[]?; .name == "Defer Mac jobs" and .conclusion == "success")) and
         any(.[]; .name == "Engine (Rust)" and .conclusion == "skipped") and
         any(.[]; .name == "App (Xcode)" and .conclusion == "skipped")' <<<"$ci" >/dev/null; then
      if [ -z "$window_loaded" ]; then
        window=$(CARTO_REPO="$REPO" python3 "$(dirname "$0")/ci_window.py" list)
        window_loaded=1
      fi
      if grep -Fxq "$pr $head" <<<"$window"; then
        say "#$pr: rechecking deferred CI in an available slot"
        act gh run rerun "$run_id" --repo "$REPO" ||
          say "#$pr: could not resume run $run_id. Check its age and Actions permissions."
      else
        say "#$pr: Mac jobs deferred until an older PR leaves the queue"
      fi
      [ -n "$slice" ] && hold=${hold:-$pr}
      continue
    fi
    if [ "$ios_only" = yes ]; then
      if ! jq -e 'any(.[]; .name == "Guard (Linux)" and .conclusion == "success" and
          any(.steps[]?; .name == "iOS-only changes" and .conclusion == "success") and
          all(.steps[]?; .name != "Defer Mac jobs" or .conclusion != "success"))' <<<"$ci" >/dev/null; then
        say "#$pr: no successful iOS-only Guard on $head yet; next pass"
        continue
      fi
    elif ! grep -qx 'Guard (Linux)' <<<"$passed" || ! grep -qx 'Engine (Rust)' <<<"$passed" ||
       { [ "$app_needed" = yes ] && ! grep -qx 'App (Xcode)' <<<"$passed"; } ||
       ! jq -e 'any(.[]; .name == "App (Xcode)" and .status == "completed" and
          (.conclusion == "success" or .conclusion == "skipped"))' <<<"$ci" >/dev/null; then
      say "#$pr: no CI result on $head yet (is the \`approved\` label what triggered it?); next pass"
      continue
    fi
    why="CI passed on $head ($(echo "$passed" | paste -sd, -))"
  fi

  if [ -n "$hold" ] && [ -n "$slice" ]; then
    say "#$pr: green, but waits for the older #$hold (CI result not in yet, or being repaired); next pass"; continue
  fi
  say "#$pr: merging ($why)"
  branch=$(jq -r .headRefName <<<"$view")
  if act gh pr merge "$pr" --repo "$REPO" --merge --delete-branch --match-head-commit "$head"; then
    act gh pr comment "$pr" --repo "$REPO" --body "merge-queue: merged $head; $why."
    # The round script keeps one worktree per issue (scripts/roadmap/m4-round.js, under
    # .claude/worktrees/<branch>) so its build cache stays warm across fix rounds. Once the
    # branch is merged the worktree is only disk: remove it and the local branch.
    wt=$ROOT/.claude/worktrees/$branch
    # Registration is read from .git on the internal disk: a `-d` test would be false from
    # launchd when the worktrees live on a removable volume, which macOS keeps launchd jobs
    # off; the removal then fails too, and the M5 scheduler removes the worktree instead.
    if [ -n "$branch" ] && git -C "$ROOT" worktree list --porcelain | grep -qx "worktree $(cd "$ROOT/.claude/worktrees" 2>/dev/null && pwd -P || echo "$ROOT/.claude/worktrees")/$branch\|worktree $wt"; then
      if act git -C "$ROOT" worktree remove --force "$wt" 2>/dev/null; then
        say "#$pr: removed worktree $wt"
        act git -C "$ROOT" branch -D "$branch" >/dev/null 2>&1 || true
      else
        say "#$pr: could not remove worktree $wt (left for the scheduler)"
      fi
    fi
  else
    say "#$pr: merge refused (the head moved or main changed); next pass"
  fi
done

# A red main is everyone's problem, not the queue's; say so once per pass.
main_run=$(gh run list --repo "$REPO" --workflow ci.yml --branch main --limit 1 \
  --json conclusion,url --jq '.[0] | "\(.conclusion) \(.url)"' 2>/dev/null || true)
case "$main_run" in
  failure*|cancelled*|timed_out*) say "main's last CI run did not pass: $main_run";;
esac
