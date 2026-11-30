#!/bin/bash
# Part III (PROTOCOL-complex.md), then Parts 2 and 3 of /tmp/claude-0/load64/PROTOCOL.md (interrupted earlier).
set -u -o pipefail
until grep -q 'part2-done' /tmp/claude-0/iso/run.log; do sleep 10; done
ROOT=/tmp/claude-0/iso/complex
BASE=/tmp/claude-0/base-bin/graphite; COPY=/tmp/claude-0/base-bin-copy/graphite; HEAD=/tmp/claude-0/head-bin/graphite
MANIFEST=/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv
run() { # name candidate order
  local out="$ROOT/$1" t0=$(date +%s)
  /tmp/claude-0/base-bin/graphite-benchmark local-query --base "$BASE" --candidate "$2" --manifest "$MANIFEST" \
    --output "$out" --workload complex --mode measure --order "$3" > "$ROOT/$1.log" 2>&1
  echo "$1 exit=$? seconds=$(( $(date +%s) - t0 )) $(date -u +%FT%TZ)"
  LAST=$(( $(date +%s) - t0 ))
}
run r1-aa-ab "$COPY" ab
ROUNDS=2; if [ "$LAST" -gt 2400 ]; then ROUNDS=1; fi
echo "rounds=$ROUNDS (first run ${LAST}s)"
run r1-ab-ab "$HEAD" ab; run r1-aa-ba "$COPY" ba; run r1-ab-ba "$HEAD" ba
if [ "$ROUNDS" = 2 ]; then run r2-aa-ab "$COPY" ab; run r2-ab-ab "$HEAD" ab; run r2-aa-ba "$COPY" ba; run r2-ab-ba "$HEAD" ba; fi
echo part3-done $(date -u +%FT%TZ)
cd /tmp/claude-0/load64
M=$MANIFEST
python3 cg.py $BASE $M cg-A-1 >> cg.tsv
python3 cg.py $HEAD $M cg-B-1 >> cg.tsv
python3 cg.py $BASE $M cg-A-2 >> cg.tsv
python3 cg.py $HEAD $M cg-B-2 >> cg.tsv
echo load-part2-done $(date -u +%FT%TZ)
declare -A BIN=([A]=$BASE [C]=$COPY [B]=$HEAD)
block=0
for perm in "A C B" "B A C" "C B A"; do
  block=$((block+1))
  for a in $perm; do sync; echo 3 > /proc/sys/vm/drop_caches; printf '%s\t' "$block" >> cold.tsv; python3 unit.py $a "${BIN[$a]}" $M >> cold.tsv; done
done
echo load-part3-done $(date -u +%FT%TZ)
