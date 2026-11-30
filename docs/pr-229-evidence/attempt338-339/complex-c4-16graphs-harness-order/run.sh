#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/c4s3
declare -A BIN=([A]=/tmp/claude-0/base-bin/graphite [C]=/tmp/claude-0/base-bin-copy/graphite [E]=/tmp/claude-0/fix-bin/graphite-337b [F]=/tmp/claude-0/fix-bin/graphite-339)
date -u +%FT%TZ > started
block=0
for perm in "A C E F" "C F A E" "E A F C" "F E C A"; do
  block=$((block+1))
  for a in $perm; do
    date -u +"%FT%TZ b$block-$a start"
    python3 pressure.py $a "${BIN[$a]}" runs/b$block-$a || echo "b$block-$a FAILED"
  done
done
echo c4s3-done $(date -u +%FT%TZ)
