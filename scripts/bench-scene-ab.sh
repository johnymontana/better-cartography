#!/usr/bin/env bash
# The scene benchmarks' regression gate (#10): benchmark BASE and then the commit checked
# out, one right after the other on this machine, and fail when a benchmark's median is
# more than 20 % slower than BASE's (TOLERANCE in engine/crates/carto-render/benches/scene.rs).
# CI runs it on every pull request that changes the engine, with BASE the branch it merges
# into: two runs on one runner minutes apart differ far less than runs on different hosted
# runners do.
#
#   scripts/bench-scene-ab.sh BASE      # BASE: a commit or ref, e.g. origin/main
#
# BASE is checked out in place, so that only the workspace crates it changes are compiled
# again, and the commit (or branch) checked out now is restored at the end, even on failure;
# the working tree must therefore be clean. A BASE without the scene benchmarks, or one
# whose benchmarks fail, has nothing to compare with and passes. Criterion's results go to
# $CRITERION_HOME (a temporary directory unless set). Needs `make fixtures` for the Natural
# Earth benchmarks, which are otherwise skipped on both sides.

# Everything runs from a function, which bash reads whole before running: checking out BASE
# may rewrite this very file.
main() {
  set -euo pipefail
  local root base bench start home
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
  trap 'git -C "$root" checkout --quiet "$start"' EXIT

  echo "::group::scene benchmarks of $base"
  git checkout --quiet --detach "$base"
  if ! (cd engine && cargo bench --workspace --bench scene --profile dev -- --save-baseline ab-base); then
    echo "the benchmarks of $base failed: nothing to compare with"
  fi
  echo "::endgroup::"
  git checkout --quiet "$start"
  trap - EXIT

  echo "scene benchmarks of $start, against $base:"
  (cd engine && cargo bench --workspace --bench scene --profile dev -- --baseline-lenient ab-base)
}

main "$@"
exit
