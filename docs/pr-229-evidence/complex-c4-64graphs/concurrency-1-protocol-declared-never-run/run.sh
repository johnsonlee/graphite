#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/cx2
declare -A BIN=([A]=/tmp/claude-0/base-bin/graphite [C]=/tmp/claude-0/base-bin-copy/graphite [B]=/tmp/claude-0/head-bin/graphite [D]=/tmp/claude-0/fix-bin/graphite-336)
date -u +%FT%TZ > started
block=0
for perm in "A C B D" "C D A B" "B A D C" "D B C A"; do
  block=$((block+1))
  for a in $perm; do
    date -u +"%FT%TZ b$block-$a start"
    python3 complex1.py $a "${BIN[$a]}" runs/b$block-$a || echo "b$block-$a FAILED"
  done
done
echo complex-done $(date -u +%FT%TZ)
