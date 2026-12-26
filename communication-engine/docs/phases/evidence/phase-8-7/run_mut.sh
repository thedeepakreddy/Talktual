#!/usr/bin/env bash
# usage: run_mut.sh <mutation> [repeats]   (mutates the review worktree, restores with git checkout)
set -u
SP=/tmp/claude-0/-home-user-Talktual/365c4d1f-11c5-590f-8e6f-f7549c403af3/scratchpad
ROOT=$SP/review-87/communication-engine
export CARGO_TARGET_DIR=/home/user/Talktual/communication-engine/target
m=$1; n=${2:-1}
F="crates/ce-voice/src/lifecycle/profiles.rs crates/ce-voice/src/lifecycle/mod.rs"
restore() { (cd $ROOT && git checkout -- $F && touch $F); }
cd $ROOT
restore
if [ "$m" != "NONE" ]; then python3 -I $SP/tools/mutate.py $ROOT $m || exit 9; touch $F; fi
echo "[$m] diff: $(git diff --stat | tail -1)"
build=$(cargo test -p ce-voice --test lifecycle_compare --no-run 2>&1)
echo "[$m] build: $(echo "$build" | grep -E 'Compiling ce-voice|^error' | head -3 | tr '\n' ' ')"
for i in $(seq 1 $n); do
  out=$(cargo test -q -p ce-voice --test lifecycle_compare 2>&1)
  echo "[$m run $i] exit=$? $(echo "$out" | grep -E '^test result' ) FAILED: $(echo "$out" | grep -E '^    [a-z0-9_]+$' | tr '\n' ' ')"
done
restore
echo "[$m] restored: git status: $(git status --short | wc -l) changes"
