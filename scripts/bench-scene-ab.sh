#!/usr/bin/env bash
# The scene benchmarks' regression gate (#10, #120): benchmark BASE and the commit checked
# out in alternation on this machine, BASE, head, BASE, head, and fail when a benchmark's
# better median of head's two runs is more than TOLERANCE slower than the better of BASE's
# two (TOLERANCE in engine/crates/carto-render/benches/scene.rs). CI runs it on every pull
# request that changes the engine, with BASE the branch it merges into: runs on one runner
# minutes apart differ far less than runs on different hosted runners do.
#
#   scripts/bench-scene-ab.sh BASE      # BASE: a commit or ref, e.g. origin/main
#
# Why alternate: run one after the other, a second run of the same code on a hosted runner
# came out from 13 % faster to 40 % slower than the first (#120), the runner's speed
# drifting over the minutes. Alternating gives each side an early and a late slot, and
# taking each side's better run drops a slow run on either side.
#
# Each side's bench executable is built once, BASE's first: BASE is checked out in place,
# so that only the workspace crates it changes are compiled again, its executable copied
# aside, and the commit (or branch) checked out now restored right after, even on failure;
# the working tree must therefore be clean. The four runs then call the two executables
# directly, with no checkout or compile between them. They skip the absolute budgets (CI's
# `Scene budget` step asserts them just before) and sample for 3 s after a 1 s warm-up
# (criterion's defaults are 5 s and 3 s), so that four runs take about as long as two
# took. A BASE without the scene benchmarks, or whose benchmarks fail to build or run, has
# nothing to compare with and passes. Criterion's results go to $CRITERION_HOME (a
# temporary directory unless set) as the baselines ab-base-1, ab-head-1, ab-base-2 and
# ab-head-2. Needs jq, and `make fixtures` for the Natural Earth benchmarks, which are
# otherwise skipped on both sides.

# Everything runs from a function, which bash reads whole before running: checking out BASE
# may rewrite this very file.
main() {
  set -euo pipefail
  local root base bench start home exe
  root=$(cd "$(dirname "$0")/.." && pwd)
  base=${1:?usage: scripts/bench-scene-ab.sh BASE}
  bench=engine/crates/carto-render/benches/scene.rs
  cd "$root"

  if ! git cat-file -e "$base:$bench" 2>/dev/null; then
    echo "$base has no scene benchmarks ($bench): nothing to compare with"
    return 0
  fi
  if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    echo "bench-scene-ab: commit or stash your changes first; it checks out $base in place" >&2
    return 2
  fi
  # The branch to come back to, or the commit when detached (as in CI).
  start=$(git symbolic-ref --quiet --short HEAD || git rev-parse HEAD)
  home=${CRITERION_HOME:-$(mktemp -d "${TMPDIR:-/tmp}/bench-scene-ab.XXXXXX")}
  export CRITERION_HOME=$home
  # An earlier run's results in the same $CRITERION_HOME must not stand in for a run that
  # fails now.
  rm -rf "$home"/scene/*/ab-base-[12] "$home"/scene/*/ab-head-[12] "$home/bin"
  mkdir -p "$home/bin"

  echo "::group::build the scene benchmarks of $base"
  trap 'git -C "$root" checkout --quiet "$start"' EXIT
  git checkout --quiet --detach "$base"
  # The head build may write its executable to the same path: keep a copy.
  if exe=$(build_bench "$root") && [ -n "$exe" ]; then
    cp "$exe" "$home/bin/scene-base"
  fi
  git checkout --quiet "$start"
  trap - EXIT
  echo "::endgroup::"
  if [ ! -x "$home/bin/scene-base" ]; then
    echo "the benchmarks of $base failed to build: nothing to compare with"
    return 0
  fi
  echo "::group::build the scene benchmarks of $start"
  exe=$(build_bench "$root")
  cp "$exe" "$home/bin/scene-head"
  echo "::endgroup::"

  for n in 1 2; do
    echo "::group::scene benchmarks of $base, run $n of 2"
    if ! run_bench "$root" "$home/bin/scene-base" "ab-base-$n"; then
      echo "::endgroup::"
      echo "the benchmarks of $base failed: nothing to compare with"
      return 0
    fi
    echo "::endgroup::"
    if [ "$n" = 1 ]; then
      echo "::group::scene benchmarks of $start, run 1 of 2"
      run_bench "$root" "$home/bin/scene-head" ab-head-1
      echo "::endgroup::"
    fi
  done
  echo "scene benchmarks of $start, run 2 of 2, then the best run of each side compared:"
  SCENE_AB_BASE=ab-base-1,ab-base-2 SCENE_AB_HEAD=ab-head-1,ab-head-2 \
    run_bench "$root" "$home/bin/scene-head" ab-head-2
}

# Builds the scene bench of the commit checked out and prints its executable's path.
build_bench() {
  (cd "$1/engine" && cargo bench --workspace --bench scene --profile dev --no-run \
    --message-format=json-render-diagnostics) |
    jq -r 'select(.reason == "compiler-artifact" and .target.name == "scene") | .executable // empty'
}

# Runs a scene bench executable from its crate's directory, as `cargo bench` does, without
# the budgets, saving its results as the criterion baseline $3.
run_bench() {
  (cd "$1/engine/crates/carto-render" &&
    SCENE_SKIP_BUDGETS=1 "$2" --bench --warm-up-time 1 --measurement-time 3 --save-baseline "$3")
}

main "$@"
exit
