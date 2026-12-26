#!/usr/bin/env bash
# Independent 8.9 audit: run mutation probes A1..A9 against ce-voice tests (debug), reverting after each.
set -u
W=/tmp/claude-0/-home-user-Talktual/365c4d1f-11c5-590f-8e6f-f7549c403af3/scratchpad/audit-89
OUT=${W}-out
export CARGO_TARGET_DIR=$W/target-audit CARGO_INCREMENTAL=0
CE=$W/communication-engine
LC=$CE/crates/ce-voice/src/lifecycle
: > $OUT/mutations.txt
for id in A1 A2 A3 A4 A5 A6 A7 A8 A9; do
  git -C $W checkout -- . && test -z "$(git -C $W status --porcelain -- communication-engine)" || { echo "tree not clean before $id" >> $OUT/mutations.txt; exit 1; }
  python3 -I $OUT/mutate89.py $LC $id >> $OUT/mutations.txt 2>&1 || { echo "$id: apply failed" >> $OUT/mutations.txt; continue; }
  (cd $CE && cargo test -p ce-voice --tests --no-fail-fast > $OUT/mut-$id.log 2>&1); ec=$?
  compiled=$(grep -c "Compiling ce-voice v0.1.0 ($CE" $OUT/mut-$id.log)
  failed=$(grep -E "^test .* \.\.\. FAILED$" $OUT/mut-$id.log | sed 's/^test //; s/ \.\.\. FAILED$//' | tr '\n' ' ')
  if grep -q "^error\[" $OUT/mut-$id.log; then verdict="COMPILE-ERROR"; elif [ $ec -ne 0 ]; then verdict="KILLED"; else verdict="SURVIVED"; fi
  echo "$id: exit=$ec verdict=$verdict ce-voice-recompiled=$compiled failing: $failed" >> $OUT/mutations.txt
  git -C $W checkout -- .
done
git -C $W status --porcelain -- communication-engine >> $OUT/mutations.txt
echo "tree clean after mutations: $([ -z "$(git -C $W status --porcelain -- communication-engine)" ] && echo yes || echo NO)" >> $OUT/mutations.txt
