#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/cx
BASE=/tmp/claude-0/base-bin/graphite; COPY=/tmp/claude-0/base-bin-copy/graphite; HEAD=/tmp/claude-0/head-bin/graphite
declare -A BIN=([A]=$BASE [C]=$COPY [B]=$HEAD)
date -u +%FT%TZ > started
block=0
for perm in "A C B" "A B C" "C A B" "C B A" "B A C" "B C A"; do
  block=$((block+1))
  for a in $perm; do python3 complex1.py $a "${BIN[$a]}" runs/b$block-$a || echo "b$block-$a FAILED"; done
done
echo complex-done $(date -u +%FT%TZ)
cd /tmp/claude-0/load64
M=/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv
python3 cg.py $BASE $M cg-A-1 >> cg.tsv
python3 cg.py $HEAD $M cg-B-1 >> cg.tsv
python3 cg.py $BASE $M cg-A-2 >> cg.tsv
python3 cg.py $HEAD $M cg-B-2 >> cg.tsv
echo load-part2-done $(date -u +%FT%TZ)
block=0
for perm in "A C B" "B A C" "C B A"; do
  block=$((block+1))
  for a in $perm; do sync; echo 3 > /proc/sys/vm/drop_caches; printf '%s\t' "$block" >> cold.tsv; python3 unit.py $a "${BIN[$a]}" $M >> cold.tsv; done
done
echo load-part3-done $(date -u +%FT%TZ)
