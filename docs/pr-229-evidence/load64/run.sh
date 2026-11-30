#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/load64
M=/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv
declare -A BIN=([A]=/tmp/claude-0/base-bin/graphite [C]=/tmp/claude-0/base-bin-copy/graphite [B]=/tmp/claude-0/head-bin/graphite)
sha256sum "${BIN[A]}" "${BIN[C]}" "${BIN[B]}" > binaries.sha256
date -u +%FT%TZ > started
for a in A C B; do python3 unit.py warmup-$a "${BIN[$a]}" $M >> warmup.tsv; done
PERMS=("A C B" "A B C" "C A B" "C B A" "B A C" "B C A")
block=0
for cycle in 1 2 3 4; do for perm in "${PERMS[@]}"; do
  block=$((block+1))
  for a in $perm; do printf '%s\t' "$block" >> timing.tsv; python3 unit.py $a "${BIN[$a]}" $M >> timing.tsv; done
done; done
echo part1-done $(date -u +%FT%TZ)
python3 cg.py "${BIN[A]}" $M cg-A-1 >> cg.tsv
python3 cg.py "${BIN[B]}" $M cg-B-1 >> cg.tsv
python3 cg.py "${BIN[A]}" $M cg-A-2 >> cg.tsv
python3 cg.py "${BIN[B]}" $M cg-B-2 >> cg.tsv
echo part2-done $(date -u +%FT%TZ)
block=0
for perm in "A C B" "B A C" "C B A"; do
  block=$((block+1))
  for a in $perm; do sync; echo 3 > /proc/sys/vm/drop_caches; printf '%s\t' "$block" >> cold.tsv; python3 unit.py $a "${BIN[$a]}" $M >> cold.tsv; done
done
echo part3-done $(date -u +%FT%TZ)
