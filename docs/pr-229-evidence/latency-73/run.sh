#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/iso
A=/tmp/claude-0/base-bin/graphite; C=/tmp/claude-0/base-bin-copy/graphite; B=/tmp/claude-0/head-bin/graphite
date -u +%FT%TZ > started
python3 iso.py $A $B iso-A-B.tsv 100 || echo "iso A B failed"
python3 iso.py $A $C iso-A-C.tsv 100 || echo "iso A C failed"
echo part1-done $(date -u +%FT%TZ)
declare -A BIN=([A]=$A [C]=$C [B]=$B)
block=0
for perm in "A C B" "A B C" "C A B" "C B A" "B A C" "B C A"; do
  block=$((block+1))
  for a in $perm; do python3 sustained.py $a "${BIN[$a]}" sustained/b$block-$a || echo "b$block-$a FAILED"; done
done
echo part2-done $(date -u +%FT%TZ)
