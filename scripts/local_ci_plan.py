#!/usr/bin/env python3
"""Decisions for scripts/local-ci.sh that are worth unit-testing: whether a change
needs the app job, and the job scripts generated from .github/workflows/ci.yml.

Usage (from local-ci.sh):
  local_ci_plan.py app-needed            # paths on stdin; prints "yes" or "no"
  local_ci_plan.py steps CI_YML OUT_DIR [--nextest]
                                         # writes OUT_DIR/steps-<job>.sh per job
"""
import re
import subprocess
import sys
from pathlib import Path

# A change outside these paths cannot alter what the app job builds or tests: the
# release XCFramework is carto-ffi and its dependency closure as pinned by the
# workspace manifests, the Swift app and its packages, and the scripts that build
# them. Engine-only source changes are compiled by the engine job's Clippy and test
# steps (carto-ffi included, in the dev profile); release-only breakage is rare and
# CARTO_LOCAL_CI_FULL=1 covers the doubt.
APP_PATHS = re.compile(
    r"^(app/|engine/crates/carto-ffi/|engine/crates/uniffi-bindgen/|engine/Cargo\.(toml|lock)$"
    r"|engine/\.cargo/|engine/rust-toolchain\.toml$|rust-toolchain\.toml$|scripts/build-engine\.sh$"
    r"|Makefile$|\.github/|scripts/local-ci\.sh$|scripts/local_ci_plan\.py$|deps/|vendor/)"
)


def app_job_needed(paths):
    return any(APP_PATHS.match(p.strip()) for p in paths if p.strip())


# Ruby ships with macOS and parses YAML; Python's stdlib does not.
GENERATOR = r'''
require "yaml"
require "json"
wf = YAML.load_file(ARGV[0])
out_dir, nextest = ARGV[1], ARGV[2] == "nextest"
env = (wf["env"] || {}).map { |k, v| "export #{k}=#{v.to_s.inspect}" }
wf["jobs"].each do |jn, job|
  out = ["set -euo pipefail", "ROOT=$(pwd)"] + env
  (job["env"] || {}).each { |k, v| out << "export #{k}=#{v.to_s.inspect}" }
  job["steps"].each do |s|
    next unless s["run"]
    cond = s["if"].to_s
    next if cond.include?("failure()")
    next if s["run"] =~ /\A\s*brew install/
    name = "#{jn}: #{s["name"]}"
    run = s["run"].gsub(/\s--depth[= ]\d+/, "")
    if nextest && run.strip == "cargo test --workspace"
      # Local substitute: tests from every binary run in parallel; doctests stay
      # with cargo test, which nextest does not run.
      run = "cargo nextest run --workspace && cargo test --doc --workspace"
      name += " (nextest)"
    end
    out << "echo \"::group::#{name}\""
    out << "start=$SECONDS"
    senv = (s["env"] || {}).map { |k, v| "#{k}=#{v.to_s.inspect}" }.join(" ")
    wd = s["working-directory"] ? "cd \"$ROOT/#{s["working-directory"]}\"" : "cd \"$ROOT\""
    out << "( #{wd}; #{senv.empty? ? "" : "export #{senv};"}"
    # Never fetch shallow here: the base is local already, and a --depth fetch writes the
    # shared .git/shallow, which other worktrees see mid-run (#246).
    out << run
    out << ") || { echo \"LOCAL CI FAILED at step: #{name}\"; exit 1; }"
    out << "echo \"::endgroup:: #{name} ok ($((SECONDS-start))s)\""
  end
  File.write(File.join(out_dir, "steps-#{jn}.sh"), out.join("\n") + "\n")
end
puts wf["jobs"].keys.join(" ")
'''


def generate_steps(ci_yml, out_dir, nextest=False):
    """Write one bash script per CI job into out_dir; return the job ids in order."""
    Path(out_dir).mkdir(parents=True, exist_ok=True)
    result = subprocess.run(
        ["ruby", "-e", GENERATOR, str(ci_yml), str(out_dir), "nextest" if nextest else "plain"],
        check=True, capture_output=True, text=True)
    return result.stdout.split()


def main(argv):
    if len(argv) >= 2 and argv[1] == "app-needed":
        print("yes" if app_job_needed(sys.stdin.read().splitlines()) else "no")
        return 0
    if len(argv) >= 4 and argv[1] == "steps":
        jobs = generate_steps(argv[2], argv[3], nextest="--nextest" in argv[4:])
        print(" ".join(jobs))
        return 0
    sys.exit(__doc__)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
