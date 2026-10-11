#!/bin/bash
# Runs CI for a pull request on this Mac: a stand-in for GitHub Actions when the hosted runners
# are unavailable (their budget is exhausted, say). Usage: scripts/local-ci.sh <pr-number>
#
# Builds the commit GitHub would test for a pull request: a merge commit whose first parent
# is origin/main and whose second is the PR head. Then it runs every `run:` step of
# .github/workflows/ci.yml from that commit, in order, for both jobs, generated from the YAML
# so it stays faithful when CI changes. Skipped: steps that only `uses:` an action (checkout,
# caches, uploads), `brew install` (the tools are installed here) and `if: failure()` steps.
# The `pull_request` steps (the scene regression gate) run, because this is a PR.
# Prints "LOCAL CI PASSED <merge-sha> base <base-sha> head <head-sha>" on success.
set -euo pipefail
pr=${1:?usage: local-ci.sh <pr-number>}
# The main checkout, also when this script runs from a worktree.
REPO=$(cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.." && pwd)
CACHE_TOOL=$(cd "$(dirname "$0")" && pwd)/worktree-cache.py
if [ -z "${CARTO_LOCAL_CI_LOCKED:-}" ]; then
  exec python3 "$CACHE_TOOL" run-ci "$0" "$@"
fi
WT=$REPO/.claude/worktrees/localci
cd "$REPO"
git fetch -q origin
base=$(git rev-parse origin/main)
head=$(gh pr view "$pr" --json headRefOid --jq .headRefOid)
git fetch -q origin "$head"
# One persistent worktree (gitignored under .claude/), so engine/target, debug and release,
# and app/build stay warm between runs; seed only from the immutable published snapshot.
if [ ! -d "$WT" ]; then
  git worktree add -q --detach "$WT" "$base"
  python3 "$CACHE_TOOL" seed "$WT"
fi
cd "$WT"
git merge --abort 2>/dev/null || true
git reset -q --hard && git clean -qfd -e engine/target -e app/build -e testdata
git checkout -q --detach "$base"
mkdir -p testdata/natural-earth && cp -n "$REPO"/testdata/natural-earth/*.geojson testdata/natural-earth/ 2>/dev/null || true
git -c user.name=local-ci -c user.email=local-ci@localhost merge -q --no-ff --no-edit "$head"   || { git merge --abort; echo "LOCAL CI: PR #$pr does not merge cleanly into $base"; exit 3; }
merge=$(git rev-parse HEAD)
export RUNNER_TEMP=$(mktemp -d "${TMPDIR:-/tmp}/localci-$pr-XXXX")
export CI=true GITHUB_EVENT_NAME=pull_request GITHUB_OUTPUT="$RUNNER_TEMP/github_output"
script="$RUNNER_TEMP/steps.sh"
ruby -ryaml -e '
  wf = YAML.load_file(".github/workflows/ci.yml")
  out = ["set -euo pipefail", "ROOT=$(pwd)"]
  (wf["env"] || {}).each { |k, v| out << "export #{k}=#{v.to_s.inspect}" }
  wf["jobs"].each do |jn, job|
    (job["env"] || {}).each { |k, v| out << "export #{k}=#{v.to_s.inspect}" }
    job["steps"].each do |s|
      next unless s["run"]
      cond = s["if"].to_s
      next if cond.include?("failure()")
      next if s["run"] =~ /\A\s*brew install/
      name = "#{jn}: #{s["name"]}"
      out << "echo \"::group::#{name}\""
      out << "start=$SECONDS"
      env = (s["env"] || {}).map { |k, v| "#{k}=#{v.to_s.inspect}" }.join(" ")
      wd = s["working-directory"] ? "cd \"$ROOT/#{s["working-directory"]}\"" : "cd \"$ROOT\""
      out << "( #{wd}; #{env.empty? ? "" : "export #{env};"}"
      # Never fetch shallow here: the base is local already, and a --depth fetch writes the
      # shared .git/shallow, which other worktrees see mid-run (#246).
      out << s["run"].gsub(/\s--depth[= ]\d+/, "")
      out << ") || { echo \"LOCAL CI FAILED at step: #{name}\"; exit 1; }"
      out << "echo \"::endgroup:: #{name} ok ($((SECONDS-start))s)\""
    end
  end
  File.write(ARGV[0], out.join("\n") + "\n")
' "$script"
# CI's scene regression gate runs `git fetch --depth=1`; in this worktree that would write the
# shared repository's .git/shallow and cut the main checkout's history off at that commit.
shallow=$(git rev-parse --path-format=absolute --git-common-dir)/shallow
saved=$RUNNER_TEMP/shallow.saved
if [ -f "$shallow" ]; then cp "$shallow" "$saved"; else : > "$saved.none"; fi
restore_shallow() { if [ -f "$saved.none" ]; then rm -f "$shallow"; else cp "$saved" "$shallow"; fi; }
trap restore_shallow EXIT
bash "$script"
python3 "$CACHE_TOOL" publish "$WT"
echo "LOCAL CI PASSED $merge base $base head $head"
