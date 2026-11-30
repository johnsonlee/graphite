#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/c4s2
declare -A BIN=([A]=/tmp/claude-0/base-bin/graphite [C]=/tmp/claude-0/base-bin-copy/graphite [D]=/tmp/claude-0/fix-bin/graphite-336 [E]=/tmp/claude-0/fix-bin/graphite-337b)
date -u +%FT%TZ > started
block=0
for perm in "A C D E" "C E A D" "D A E C" "E D C A"; do
  block=$((block+1))
  for a in $perm; do
    date -u +"%FT%TZ b$block-$a start"
    C4S_SEED=$((30+block)) python3 pressure.py $a "${BIN[$a]}" runs/b$block-$a || echo "b$block-$a FAILED"
  done
done
echo c4s2-done $(date -u +%FT%TZ)
