#!/bin/bash
# Runs CI for one pull request, or a train of them, on this Mac: the fallback for GitHub
# Actions, which gates merges at the `approved` label (docs/beta-0.5.md rule 6), when the
# hosted runners cannot be used or a batch should be tested together before it merges.
#
#   scripts/local-ci.sh <pr> [<pr>...]
#
# Builds the commit GitHub would test: a merge commit whose first parent is origin/main
# and whose second is the PR head. With several PRs (a train) each head is merged in
# turn onto the previous merge, so one run gates all of them; merge them in the same
# order afterwards and check that main's tree equals the printed tree. Then it runs every
# `run:` step of .github/workflows/ci.yml, generated from the YAML so it stays faithful
# when CI changes (scripts/local_ci_plan.py). Skipped: steps that only `uses:` an action
# (checkout, caches, uploads), `brew install` (the tools are installed here) and
# `if: failure()` steps. Conditional steps run regardless of their condition: the Guard
# job's checks and the scene regression gate, which hosted CI runs after the merge on main,
# run here before it, on the train.
#
# Local deviations from the hosted workflow, each named in the receipt:
# - Engine and app jobs run concurrently for changes outside engine/vendor. Changes
#   there run serially: scene A/B temporarily checks out base in this worktree and
#   must not replace source beneath another job (#697). CARTO_LOCAL_CI_SERIAL=1
#   forces serial execution for any change.
# - The app job is skipped when no path that can change what it builds or tests changed
#   (scripts/local_ci_plan.py APP_PATHS). An iOS-only train runs Guard alone.
#   CARTO_LOCAL_CI_FULL=1 forces both Mac jobs.
# - Benchmark budgets and the scene regression gate wait for a quiet machine (1-minute load
#   below CARTO_LOCAL_CI_QUIET_LOAD, default 1.5 x cores, for up to CARTO_LOCAL_CI_QUIET_WAIT
#   seconds, default 900) and are retried once if they fail (#542); the receipt names retries.
# - `cargo test --workspace` becomes `cargo nextest run --workspace` plus the doctests
#   when cargo-nextest is installed (tests from every binary run in parallel, one retry;
#   tests that pass on retry are listed as flaky in the receipt).
#   CARTO_LOCAL_CI_NEXTEST=0 keeps cargo test.
# CARTO_LOCAL_CI_DRY_RUN=1 prints the plan and the generated job scripts and runs nothing.
#
# Prints "LOCAL CI PASSED <merge-sha> base <base-sha> head <head-sha>" on success (a train
# prints "heads <sha,sha,...>"), then "LOCAL CI tree <tree-sha>", the app-job and test
# runner decisions and the PR numbers.
set -euo pipefail
[ $# -ge 1 ] || { echo "usage: local-ci.sh <pr-number> [<pr-number>...]" >&2; exit 2; }
# The main checkout, also when this script runs from a worktree.
REPO=$(cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.." && pwd)
SCRIPTS=$(cd "$(dirname "$0")" && pwd)
CACHE_TOOL=$SCRIPTS/worktree-cache.py
PLAN_TOOL=$SCRIPTS/local_ci_plan.py
if [ -z "${CARTO_LOCAL_CI_LOCKED:-}" ]; then
  exec python3 "$CACHE_TOOL" run-ci "$0" "$@"
fi
WT=$REPO/.claude/worktrees/localci
cd "$REPO"
git fetch -q origin
base=$(git rev-parse origin/main)
prs=("$@")
heads=()
for pr in "${prs[@]}"; do
  head=$(gh pr view "$pr" --json headRefOid --jq .headRefOid)
  git fetch -q origin "$head"
  heads+=("$head")
done
if [ -n "${CARTO_TRAIN_HEADS:-}" ] && [ "$(IFS=,; echo "${heads[*]}")" != "$CARTO_TRAIN_HEADS" ]; then
  echo "LOCAL CI: a reviewed head changed during train selection. Re-select the batch." >&2
  exit 3
fi
# One persistent worktree (gitignored under .claude/), so engine/target, debug and release,
# and app/build stay warm between runs; seed only from the immutable published snapshot.
if [ ! -d "$WT" ]; then
  git worktree add -q --detach "$WT" "$base"
  CARTO_WORKTREE_CARGO_JOBS=all python3 "$CACHE_TOOL" seed "$WT"
fi
cd "$WT"
git merge --abort 2>/dev/null || true
git reset -q --hard && git clean -qfd -e engine/target -e app/build -e testdata
git checkout -q --detach "$base"
mkdir -p testdata/natural-earth && cp -n "$REPO"/testdata/natural-earth/*.geojson testdata/natural-earth/ 2>/dev/null || true
for i in "${!prs[@]}"; do
  git -c user.name=local-ci -c user.email=local-ci@localhost merge -q --no-ff --no-edit "${heads[$i]}" \
    || { git merge --abort; echo "LOCAL CI: PR #${prs[$i]} does not merge cleanly into $(git rev-parse HEAD)"; exit 3; }
done
merge=$(git rev-parse HEAD)
tree=$(git rev-parse "HEAD^{tree}")

# Which jobs to run.
ios_only=no
if [ -n "${CARTO_LOCAL_CI_FULL:-}" ]; then
  app_job="run (CARTO_LOCAL_CI_FULL)"
elif [ "$(git diff --no-renames --name-only -z "$base" "$merge" | python3 "$PLAN_TOOL" ios-only --null)" = yes ]; then
  ios_only=yes
  app_job="skipped (iOS-only changes)"
elif [ "$(git diff --no-renames --name-only -z "$base" "$merge" | python3 "$PLAN_TOOL" app-needed --null)" = yes ]; then
  app_job="run"
else
  app_job="skipped (no app-affecting path changed; CARTO_LOCAL_CI_FULL=1 forces it)"
fi
if [ "$ios_only" = yes ]; then
  nextest=""; test_runner="Guard only (iOS-only changes)"
elif [ "${CARTO_LOCAL_CI_NEXTEST:-1}" != 0 ] && cargo nextest --version >/dev/null 2>&1; then
  nextest=--nextest; test_runner="cargo nextest run + cargo test --doc"
else
  nextest=""; test_runner="cargo test"
fi

export RUNNER_TEMP=$(mktemp -d "${TMPDIR:-/tmp}/localci-${prs[0]}-XXXX")
export CI=true GITHUB_EVENT_NAME=pull_request GITHUB_OUTPUT="$RUNNER_TEMP/github_output"
# HEAD's first parent is only the integration before the last PR in a train.
# Every conditional engine diff and A/B comparison must use the original main.
export CARTO_LOCAL_CI_BASE_SHA="$base"
jobs=$(python3 "$PLAN_TOOL" steps .github/workflows/ci.yml "$RUNNER_TEMP" $nextest)
run_jobs=()
for job in $jobs; do
  if [ "$job" = engine ] && [ "$ios_only" = yes ]; then continue; fi
  if [ "$job" = app ] && [ "${app_job%% *}" = skipped ]; then continue; fi
  run_jobs+=("$job")
done
mode_args=(job-mode)
[ -n "${CARTO_LOCAL_CI_SERIAL:-}" ] && mode_args+=(--serial)
mode=$(git diff --no-renames --name-only -z "$base" "$merge" | python3 "$PLAN_TOOL" "${mode_args[@]}" "${run_jobs[@]}")
if [ "$mode" = serial ] && [ ${#run_jobs[@]} -gt 1 ] && [ -z "${CARTO_LOCAL_CI_SERIAL:-}" ]; then
  echo "LOCAL CI: serial jobs protect source readers from the engine/vendor scene checkout (#697)"
fi
echo "LOCAL CI plan: merge $merge (base $base, heads ${heads[*]}); jobs ${run_jobs[*]} ($mode); app job: $app_job; tests: $test_runner"
if [ -n "${CARTO_LOCAL_CI_DRY_RUN:-}" ]; then
  for job in $jobs; do echo "----- steps-$job.sh"; cat "$RUNNER_TEMP/steps-$job.sh"; done
  exit 0
fi

# CI's scene regression gate runs `git fetch --depth=1`; in this worktree that would write the
# shared repository's .git/shallow and cut the main checkout's history off at that commit.
shallow=$(git rev-parse --path-format=absolute --git-common-dir)/shallow
saved=$RUNNER_TEMP/shallow.saved
if [ -f "$shallow" ]; then cp "$shallow" "$saved"; else : > "$saved.none"; fi
restore_shallow() { if [ -f "$saved.none" ]; then rm -f "$shallow"; else cp "$saved" "$shallow"; fi; }
trap restore_shallow EXIT

status=0
if [ "$mode" = serial ] || [ ${#run_jobs[@]} -eq 1 ]; then
  for job in "${run_jobs[@]}"; do
    ( bash "$RUNNER_TEMP/steps-$job.sh" 2>&1 | tee "$RUNNER_TEMP/$job.log"; exit "${PIPESTATUS[0]}" ) || status=1
    [ $status = 0 ] || break
  done
else
  # Both jobs build in engine/target: the engine job in the dev profile, the app job in the
  # release profile; Cargo locks each profile directory separately. Lines are prefixed
  # with the job id so the interleaved log stays readable; each job's own log is kept too.
  pids=()
  for job in "${run_jobs[@]}"; do
    ( bash "$RUNNER_TEMP/steps-$job.sh" 2>&1 | tee "$RUNNER_TEMP/$job.log" | sed -u "s/^/[$job] /"; exit "${PIPESTATUS[0]}" ) &
    pids+=($!)
  done
  for pid in "${pids[@]}"; do wait "$pid" || status=1; done
fi
[ $status = 0 ] || { echo "LOCAL CI FAILED (see the step named above)"; exit 1; }
if [ -n "${CARTO_TRAIN_HEADS:-}" ]; then
  # Verify live inputs before issuing a passing receipt. A new commit or
  # withdrawn approval invalidates this automatic selection.
  current=$(git ls-remote --exit-code origin refs/heads/main | cut -f1)
  for i in "${!prs[@]}"; do
    if [ "$current" != "$base" ] || ! gh pr view "${prs[$i]}" \
      --json state,isDraft,headRefOid,baseRefName,labels | jq -e --arg head "${heads[$i]}" '
        .state == "OPEN" and (.isDraft | not) and .headRefOid == $head and .baseRefName == "main"
        and any(.labels[]; .name == "approved") and all(.labels[]; .name != "ci-failed")' >/dev/null; then
      echo "LOCAL CI: main or a reviewed PR changed. Re-select the batch." >&2
      exit 3
    fi
  done
fi
retried=""
[ -f "$RUNNER_TEMP/retried" ] && retried="; $(sed 's/^LOCAL CI retried: //' "$RUNNER_TEMP/retried" | paste -sd, -) retried once after waiting for a quiet machine (#542)"
flaky=$( { grep -h "^ *FLAKY " "$RUNNER_TEMP"/engine.log 2>/dev/null || true; } | sed -E 's/^ *FLAKY +\[[^]]*\] *\([^)]*\) *//' | paste -sd, - || true)
[ -n "$flaky" ] && retried="$retried; flaky tests passed on retry: $flaky"
if [ "$ios_only" != yes ]; then python3 "$CACHE_TOOL" publish "$WT"; fi
if [ ${#heads[@]} -eq 1 ]; then
  echo "LOCAL CI PASSED $merge base $base head ${heads[0]}"
else
  echo "LOCAL CI PASSED $merge base $base heads $(IFS=,; echo "${heads[*]}")"
fi
echo "LOCAL CI tree $tree; prs ${prs[*]}; app job: $app_job; tests: $test_runner; jobs: $mode$retried; scene base: $base"
