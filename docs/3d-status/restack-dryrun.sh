#!/bin/bash
# Dry run of the 3D restack. Read-only for the repository: every object is written to a
# scratch object store and no ref, index or worktree of the repository is touched.
#
# usage: restack-dryrun.sh <integration-ref> <main-ref>
#   integration-ref  the assembled integration commit (for example integration/3d)
#   main-ref         the main commit that the integration commit contains (for example origin/main)
#
# It replays the recommended procedure:
#   1. merge <main-ref> into issue-1269
#   2. merge each base tip upward through the stack (issue-1271 ... issue-1318)
#      - on issue-1281, after the merge, revert the two refinement commits
#      - conflicts are resolved by rule (see resolve())
#   3. compare the resulting top with the integration tree and attribute every difference
#
# Run it from the main checkout:  bash restack-dryrun.sh integration/3d origin/main
set -u
export GIT_OPTIONAL_LOCKS=0
COMMON=$(git rev-parse --path-format=absolute --git-common-dir)
S=${RESTACK_SCRATCH:-${TMPDIR:-/tmp}/restack-dryrun}
mkdir -p "$S/objs" "$S/mf"
export GIT_OBJECT_DIRECTORY=$S/objs GIT_ALTERNATE_OBJECT_DIRECTORIES=$COMMON/objects GIT_INDEX_FILE=$S/dryrun.index
export GIT_AUTHOR_NAME=dryrun GIT_AUTHOR_EMAIL=dryrun@example.invalid GIT_COMMITTER_NAME=dryrun GIT_COMMITTER_EMAIL=dryrun@example.invalid
I=$(git rev-parse "$1^{commit}") || exit 2
M=$(git rev-parse "$2^{commit}") || exit 2
CHAIN="issue-1269 issue-1271 issue-1275 issue-1277 issue-1278 issue-1280 issue-1279 issue-1281 issue-1283 issue-1286 issue-1297 issue-1298 issue-1299 issue-1300 issue-1343 issue-1300-mac-validation issue-1301 issue-1302 issue-1303 issue-1311 issue-1312 issue-1313 issue-1314 issue-1315 issue-1316 issue-1317 issue-1318"
REFINE="ac805a9db c78e45967"          # the two refinement commits on issue-1281, newest first
CHECKPOINT=164e1d718                  # integration checkpoint holding the Metal renderer with the 1283 clipping fix and the 1298 water check
OLDTOP=$(git rev-parse origin/issue-1317)

echo "integration $I  main $M"
echo "== precondition: the integration commit must contain main and every stack head"
pre=ok
git merge-base --is-ancestor "$M" "$I" || { echo "   MISSING main $M"; pre=bad; }
for b in $CHAIN; do
  git merge-base --is-ancestor origin/$b "$I" || { echo "   MISSING origin/$b ($(git rev-list --count --no-merges "$I"..origin/$b) non-merge commits)"; pre=bad; }
done
echo "   precondition: $pre"

# last stack level whose own commits touch a path (empty when no stack commit touches it)
owner_of() {
  local c b
  c=$(git log -1 --format=%H --no-merges "$M"..origin/issue-1318 -- "$1")
  [ -z "$c" ] && return
  for b in $CHAIN; do if git merge-base --is-ancestor "$c" origin/$b; then echo "$b"; return; fi; done
}
later_touch() { # does a level above $1 touch path $2 ?
  [ -n "$(git log -1 --format=%H --no-merges origin/$1..origin/issue-1318 -- "$2")" ]
}

levels_with_conflicts=0; hand=0
resolve() { # label head-commit tree conflicted-files...  -> prints resolved tree
  local label=$1 h=$2 tree=$3; shift 3
  rm -f "$GIT_INDEX_FILE"; git read-tree "$tree"
  local f src blob n
  for f in "$@"; do
    if { [ "$label" = issue-1300-mac-validation ] || [ "$label" = issue-1301 ]; } && git cat-file -e $CHECKPOINT:"$f" 2>/dev/null \
       && ! git cat-file -e "$M":"$f" 2>/dev/null; then
      src="checkpoint $CHECKPOINT"; blob=$(git rev-parse $CHECKPOINT:"$f")
    elif ! later_touch "$label" "$f"; then
      src="integration (no later level touches it)"; blob=$(git rev-parse "$I":"$f")
    else
      git show "$h":"$f" > "$S/mf/ours"; git show "$OLDTOP":"$f" > "$S/mf/base" 2>/dev/null || : > "$S/mf/base"; git show "$I":"$f" > "$S/mf/theirs"
      git merge-file -p "$S/mf/ours" "$S/mf/base" "$S/mf/theirs" > "$S/mf/res" 2>/dev/null; n=$?
      if [ $n -eq 0 ]; then src="3-way helper (clean)"; else src="3-way helper LEFT $n CONFLICTS: hand merge needed (integration file used here)"; hand=$((hand+1)); cp "$S/mf/theirs" "$S/mf/res"; fi
      blob=$(git hash-object -w "$S/mf/res")
    fi
    git update-index --cacheinfo 100644,"$blob","$f"
    echo "   $label: conflict in $f -> $src" >&2
  done
  git write-tree
}
merge_up() { # label ours theirs -> NEW
  local label=$1 h=$2 p=$3 out rc tree
  if git merge-base --is-ancestor "$p" "$h"; then NEW=$h; return; fi
  out=$(git merge-tree --write-tree --name-only --no-messages "$h" "$p"); rc=$?
  tree=$(echo "$out" | head -1)
  if [ $rc -ne 0 ]; then
    levels_with_conflicts=$((levels_with_conflicts+1))
    # shellcheck disable=SC2046
    tree=$(resolve "$label" "$h" "$tree" $(echo "$out" | tail -n +2))
  fi
  NEW=$(git commit-tree "$tree" -p "$h" -p "$p" -m "dry run: merge into $label")
}

echo "== cascade"
prev=""
for b in $CHAIN; do
  h=$(git rev-parse origin/$b)
  if [ -z "$prev" ]; then merge_up "$b" "$h" "$M"; else merge_up "$b" "$h" "$prev"; fi
  cur=$NEW
  if [ "$b" = issue-1281 ]; then
    for c in $REFINE; do
      out=$(git merge-tree --write-tree --name-only --no-messages --merge-base="$c" "$cur" "$c^"); rc=$?
      [ $rc -ne 0 ] && echo "   issue-1281: REVERT of $c conflicts: $(echo "$out" | tail -n +2 | tr '\n' ' ')"
      cur=$(git commit-tree "$(echo "$out" | head -1)" -p "$cur" -m "dry run: revert $c")
    done
  fi
  echo "$b $cur" >> "$S/dryrun.heads.tmp"
  prev=$cur
done
mv "$S/dryrun.heads.tmp" "$S/dryrun.heads"
echo "   levels with conflicts: $levels_with_conflicts ; files needing a hand merge: $hand"
echo "   simulated heads written to $S/dryrun.heads"

echo "== top of the cascade against the integration tree"
git diff --name-only "$prev" "$I" > "$S/dryrun.diff"
echo "   files that differ: $(wc -l < "$S/dryrun.diff" | tr -d ' ')"
while IFS= read -r f; do
  o=$(owner_of "$f")
  echo "   ${o:-<no stack level; new in integration>}  $f"
done < "$S/dryrun.diff" | sort | uniq -c | sort -k2,2 -k1,1nr | awk '{print "   " $0}' | head -80
git diff --shortstat "$prev" "$I"
