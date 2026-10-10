#!/usr/bin/env bash
# The scene benchmarks' regression gate (#10, #120): compare BASE with the commit checked
# out on this machine, the two interleaved turn by turn, and fail when a benchmark of the
# commit is more than TOLERANCE slower than BASE's (engine/crates/carto-render/benches/
# scene.rs). CI runs it on every pull request that changes the engine, with BASE the
# branch it merges into.
#
#   scripts/bench-scene-ab.sh BASE      # BASE: a commit or ref, e.g. origin/main
#
# The bench of each side is built once: BASE's first, checked out in place so that only the
# workspace crates it changes are compiled again, its executable copied aside, and the
# commit (or branch) checked out now restored right after, even on failure; the working
# tree must therefore be clean. The commit's executable then runs with SCENE_AB_BASE naming
# BASE's: it starts both as servers, which set up the benchmarks' work, and asks them for
# one turn of a benchmark at a time, base and head, then head and base, round after round
# (100 rounds of build_scene and render_rgba, 12 of the first frame), so that both sides
# share the runner's every slow and fast moment. A benchmark fails when the median over the
# rounds of head's time over base's exceeds 1 + TOLERANCE. About a minute on a hosted
# runner, after the two builds.
#
# Why: run one after the other, as this script ran them until #120, the second of two runs
# of the same code on a hosted runner came out from 9 % faster to 31 % slower than the
# first; the runner's speed drifts over seconds, and runs half a minute long each catch a
# stretch of their own. Interleaved, two sides of the same code there differed by at most
# 2.6 %.
#
# A BASE without the scene benchmarks, from before the interleaved comparison, or whose
# benchmarks fail to build or run, has nothing to compare with and passes: a broken BASE is
# not the pull request's regression, and failing the gate for it would block every pull
# request until BASE is fixed. A BASE that fails to build says the gate was skipped, and
# under GitHub Actions also leaves a warning on the run (#135). Needs cargo and jq, and
# exits 2 naming the one missing before checking anything out; and `make fixtures` for the
# Natural Earth benchmarks, which are otherwise skipped on both sides.

# Everything runs from a function, which bash reads whole before running: checking out BASE
# may rewrite this very file.
main() {
  set -euo pipefail
  local root base bench start dir cleanup exe tool skipped
  root=$(cd "$(dirname "$0")/.." && pwd)
  base=${1:?usage: scripts/bench-scene-ab.sh BASE}
  bench=engine/crates/carto-render/benches/scene.rs
  cd "$root"

  # Checked first: without jq, build_bench prints no executable, which would read as a BASE
  # that failed to build and pass the gate.
  for tool in cargo jq; do
    if ! command -v "$tool" >/dev/null; then
      echo "bench-scene-ab: $tool is not on PATH; it is needed to build the benchmarks" >&2
      return 2
    fi
  done
  if ! git cat-file -e "$base:$bench" 2>/dev/null; then
    echo "$base has no scene benchmarks ($bench): nothing to compare with"
    return 0
  fi
  # Not `git show | grep -q`: grep exits at its first match, git show can then die of
  # SIGPIPE, and under pipefail that reads as no match (#135).
  if ! git grep -q SCENE_AB_SERVE "$base" -- "$bench"; then
    echo "$base predates the interleaved comparison (#120): nothing to compare with"
    return 0
  fi
  if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    echo "bench-scene-ab: commit or stash your changes first; it checks out $base in place" >&2
    return 2
  fi
  # The branch to come back to, or the commit when detached (as in CI).
  start=$(git symbolic-ref --quiet --short HEAD || git rev-parse HEAD)
  dir=$(mktemp -d "${TMPDIR:-/tmp}/bench-scene-ab.XXXXXX")

  # The traps run after main has returned, without its locals: they get the values now.
  cleanup="rm -rf $(printf %q "$dir")"
  echo "::group::build the scene benchmarks of $base"
  trap "git -C $(printf %q "$root") checkout --quiet $(printf %q "$start"); $cleanup" EXIT
  git checkout --quiet --detach "$base"
  # The commit's build writes its executable to the same path: keep a copy.
  if exe=$(build_bench "$root") && [ -n "$exe" ]; then
    cp "$exe" "$dir/scene-base"
  fi
  git checkout --quiet "$start"
  trap "$cleanup" EXIT
  echo "::endgroup::"
  if [ ! -x "$dir/scene-base" ]; then
    skipped="the benchmarks of $base failed to build: nothing to compare with,"
    skipped+=" the scene regression gate was skipped"
    echo "$skipped"
    if [ "${GITHUB_ACTIONS:-}" = true ]; then
      echo "::warning title=Scene regression gate skipped::$skipped"
    fi
    return 0
  fi
  echo "::group::build the scene benchmarks of $start"
  exe=$(build_bench "$root")
  echo "::endgroup::"

  echo "scene benchmarks of $start against $base, interleaved:"
  # From the crate's directory, as `cargo bench` runs benchmarks.
  (cd engine/crates/carto-render && SCENE_AB_BASE="$dir/scene-base" "$exe")
}

# Builds the scene bench of the commit checked out and prints its executable's path.
build_bench() {
  (cd "$1/engine" && cargo bench --workspace --bench scene --profile dev --no-run \
    --message-format=json-render-diagnostics) |
    jq -r 'select(.reason == "compiler-artifact" and .target.name == "scene") | .executable // empty'
}

main "$@"
exit
