#!/bin/bash
cd /tmp/claude-0/c4s
A=/tmp/claude-0/base-bin/graphite; D=/tmp/claude-0/fix-bin/graphite-336
i=0
for seed in 11 12 13 14; do
  i=$((i+1)); if [ $((i%2)) = 1 ]; then order="A D"; else order="D A"; fi
  for a in $order; do
    if [ $a = A ]; then b=$A; else b=$D; fi
    date -u +"%FT%TZ s$seed-$a start"
    C4S_SEED=$seed python3 pressure.py $a $b seeds/s$seed-$a || echo "s$seed-$a FAILED"
  done
done
echo seeds-done $(date -u +%FT%TZ)
