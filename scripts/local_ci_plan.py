#!/usr/bin/env python3
"""Decisions for scripts/local-ci.sh that are worth unit-testing: whether a change
needs the app job, and the job scripts generated from .github/workflows/ci.yml.

Usage (from local-ci.sh):
  local_ci_plan.py app-needed [--null]   # paths on stdin; prints "yes" or "no"
  local_ci_plan.py ci-needed [--null]    # paths on stdin; "no" when hosted CI ignores them all
  local_ci_plan.py ios-only [--null]     # only iOS paths and optional ignored paths
  local_ci_plan.py job-mode [--serial] JOB...
                                        # NUL-separated paths on stdin
  local_ci_plan.py steps CI_YML OUT_DIR [--nextest]
                                         # writes OUT_DIR/steps-<job>.sh per job
"""
import re
import subprocess
import sys
from pathlib import Path

# Both workflow triggers re-include these inputs under the ignored docs tree.
DOC_INPUTS = {
    "docs/design/studio-routes.md",
    "docs/m3-status.md",
    "docs/qa/tetons-fixture/rivers-style.json",
    "docs/qa/tetons-fixture/terrain-import.json.in",
}

# Classify before app/ below. Shared packages, design boards and schemas
# stay on the Mac gate, even if their names contain "iOS".
IOS_ONLY = ("app/iOS/", "scripts/ios/")

# Run App for the native build, its direct fixtures and the production eval bridge.
APP_PATHS = (
    "app/", "evals/", "skills/", ".github/", "deps/", "vendor/",
    "engine/.cargo/", "engine/crates/carto-ffi/", "engine/crates/uniffi-bindgen/",
    "engine/crates/carto-cli/src/eval/", "engine/crates/carto-session/src/eval/",
    "scripts/agent-offline/", "scripts/sandbox/", "testdata/catalog-fixtures/", "testdata/tetons/",
)
APP_FILES = DOC_INPUTS | {
    "Makefile", "rust-toolchain.toml", "engine/rust-toolchain.toml",
    "engine/Cargo.toml", "engine/Cargo.lock", "schemas/capabilities.json",
    "engine/crates/carto-cli/Cargo.toml", "engine/crates/carto-cli/src/main.rs",
    "engine/crates/carto-cli/src/eval.rs", "engine/crates/carto-session/Cargo.toml",
    "engine/crates/carto-session/src/eval.rs",
    "engine/crates/carto-session/examples/tetons_map.rs",
    "engine/crates/carto-session/examples/support/tetons_map.rs",
    "scripts/build-engine.sh", "scripts/check-terrain-kernel.py", "scripts/ci-app-checks.py",
    "scripts/local-ci.sh", "scripts/local_ci_plan.py", "scripts/model-catalog/bundle.py",
    "scripts/prepare-beta-sample.py", "scripts/test-integrity.py", "scripts/test-fast-feedback.py",
    "scripts/test-headless-runner.py", "scripts/test-headless-assertions.py",
    "scripts/skill_catalog.py", "scripts/test-skill-evals.py", "scripts/test-m5-evals.py", "scripts/catalog-fixture-serve.py",
    "testdata/fetch.sh", "testdata/natural-earth.sha256", "testdata/terrain/fetch.py",
}


# The merge queue uses the same exclusions and exceptions as both workflows.
CI_IGNORED = re.compile(
    r"^(docs/|changelog\.d/|website/|[^/]+\.md\Z|\.github/workflows/website\.yml\Z)"
)


def ci_paths(paths):
    return (p for p in paths if p and (p in DOC_INPUTS or not CI_IGNORED.match(p)))


def ci_needed(paths):
    return any(ci_paths(paths))


def ios_only(paths):
    # An empty diff or a docs-only PR has no iOS change to gate.
    relevant = list(ci_paths(paths))
    return bool(relevant) and all(p.startswith(IOS_ONLY) for p in relevant)


def app_job_needed(paths):
    return any(p in APP_FILES or p.startswith(APP_PATHS)
               for p in ci_paths(paths) if not p.startswith(IOS_ONLY))


def scheduling_mode(paths, jobs, force_serial=False):
    """Scene A/B checks out base in place; no other job may read then.

    Compare the whole train to original main, just like the gate. Conservatively
    serialize engine/vendor changes even if a particular workflow skips the
    benchmark. App-only changes retain concurrent engine/app execution.
    """
    checkout = any(path.startswith(("engine/", "vendor/")) for path in paths)
    return "serial" if force_serial or len(jobs) <= 1 or checkout else "concurrent"


# Shell functions prepended to every generated job script. wait_for_quiet blocks
# until the one-minute load average drops below CARTO_LOCAL_CI_QUIET_LOAD (default
# 1.5 x logical cores) or CARTO_LOCAL_CI_QUIET_WAIT seconds (default 900) pass.
QUIET_FUNCTIONS = r'''
load_now() { sysctl -n vm.loadavg | awk '{print $2}'; }
wait_for_quiet() {
  local name=$1 cores limit waited=0 max=${CARTO_LOCAL_CI_QUIET_WAIT:-900}
  cores=$(sysctl -n hw.logicalcpu)
  limit=${CARTO_LOCAL_CI_QUIET_LOAD:-$(awk -v c="$cores" 'BEGIN{printf "%.0f", c*1.5}')}
  while awk -v l="$(load_now)" -v m="$limit" 'BEGIN{exit !(l > m)}'; do
    if [ "$waited" -ge "$max" ]; then echo "LOCAL CI: load $(load_now) still above $limit after ${max}s; running $name anyway"; return 0; fi
    [ "$waited" -eq 0 ] && echo "LOCAL CI: load $(load_now) above $limit; waiting for a quiet machine before $name"
    sleep 15; waited=$((waited+15))
  done
  [ "$waited" -gt 0 ] && echo "LOCAL CI: waited ${waited}s for load $(load_now) before $name"
  return 0
}
'''

# Ruby ships with macOS and parses YAML; Python's stdlib does not.
GENERATOR = r'''
require "yaml"
require "json"
wf = YAML.load_file(ARGV[0])
out_dir, nextest = ARGV[1], ARGV[2] == "nextest"
env = (wf["env"] || {}).map { |k, v| "export #{k}=#{v.to_s.inspect}" }
wf["jobs"].each do |jn, job|
  out = ["set -euo pipefail", "ROOT=$(pwd)"] + env
  out << "QUIET_FUNCTIONS"
  (job["env"] || {}).each { |k, v| out << "export #{k}=#{v.to_s.inspect}" }
  job["steps"].each do |s|
    next unless s["run"]
    cond = s["if"].to_s
    next if cond.include?("failure()")
    # Hosted image setup has no local counterpart.
    next if cond.include?("runner.environment")
    next if s["run"] =~ /\A\s*brew install/
    name = "#{jn}: #{s["name"]}"
    run = s["run"].gsub(/\s--depth[= ]\d+/, "")
    if nextest && run.strip == "cargo test --workspace"
      # Local substitute: tests from every binary run in parallel; doctests stay
      # with cargo test, which nextest does not run.
      # One retry: a test that fails once under load and then passes is reported by
      # nextest as FLAKY (the runner lists those in its receipt) rather than failing
      # the run (#567); a test that fails twice still fails.
      run = "cargo nextest run --workspace --retries 1 && cargo test --doc --workspace"
      name += " (nextest)"
    end
    # Timing-sensitive steps fail under load from other work on this Mac (#542):
    # wait for a quiet machine first and retry them once.
    timed = s["name"].to_s =~ /budget|regression gate/i
    out << "echo \"::group::#{name}\""
    out << "start=$SECONDS"
    senv = (s["env"] || {}).map { |k, v| "#{k}=#{v.to_s.inspect}" }.join(" ")
    wd = s["working-directory"] ? "cd \"$ROOT/#{s["working-directory"]}\"" : "cd \"$ROOT\""
    # A subshell used in an if/|| condition silently ignores errexit. Run a
    # fresh shell so e.g. a failed sample build cannot be hidden by a later
    # successful command. Quote the delimiter to preserve embedded heredocs.
    body = ["( #{wd} && bash -euo pipefail <<'CARTO_CI_STEP'",
            senv.empty? ? "" : "export #{senv}", run, "CARTO_CI_STEP", ")"]
    # Never fetch shallow here: the base is local already, and a --depth fetch writes the
    # shared .git/shallow, which other worktrees see mid-run (#246).
    if timed
      out << "wait_for_quiet \"#{name}\""
      out << "if ! { #{body.join("\n")}; }; then"
      out << "  echo \"LOCAL CI: #{name} failed once; waiting for a quiet machine and retrying\""
      out << "  wait_for_quiet \"#{name}\""
      out << "  { #{body.join("\n")}; } || { echo \"LOCAL CI FAILED at step: #{name} (after retry)\"; exit 1; }"
      out << "  echo \"LOCAL CI retried: #{name}\" >> \"$RUNNER_TEMP/retried\""
      out << "fi"
    else
      out << body.join("\n") + " || { echo \"LOCAL CI FAILED at step: #{name}\"; exit 1; }"
    end
    out << "echo \"::endgroup:: #{name} ok ($((SECONDS-start))s)\""
  end
  File.write(File.join(out_dir, "steps-#{jn}.sh"), out.join("\n").sub("QUIET_FUNCTIONS", ENV["CARTO_QUIET_FUNCTIONS"].to_s) + "\n")
end
puts wf["jobs"].keys.join(" ")
'''


def generate_steps(ci_yml, out_dir, nextest=False):
    """Write one bash script per CI job into out_dir; return the job ids in order."""
    Path(out_dir).mkdir(parents=True, exist_ok=True)
    import os
    result = subprocess.run(
        ["ruby", "-e", GENERATOR, str(ci_yml), str(out_dir), "nextest" if nextest else "plain"],
        check=True, capture_output=True, text=True,
        env={**os.environ, "CARTO_QUIET_FUNCTIONS": QUIET_FUNCTIONS})
    return result.stdout.split()


def main(argv):
    checks = {"app-needed": app_job_needed, "ci-needed": ci_needed, "ios-only": ios_only}
    if len(argv) >= 2 and argv[1] in checks:
        paths = sys.stdin.read()
        changed = paths.split("\0") if "--null" in argv[2:] else paths.splitlines()
        print("yes" if checks[argv[1]](changed) else "no")
        return 0
    if len(argv) >= 3 and argv[1] == "job-mode":
        arguments = argv[2:]
        force_serial = "--serial" in arguments
        jobs = [argument for argument in arguments if argument != "--serial"]
        print(scheduling_mode(sys.stdin.read().split("\0"), jobs, force_serial))
        return 0
    if len(argv) >= 4 and argv[1] == "steps":
        jobs = generate_steps(argv[2], argv[3], nextest="--nextest" in argv[4:])
        print(" ".join(jobs))
        return 0
    sys.exit(__doc__)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
