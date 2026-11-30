#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/c4d
declare -A BIN=([E]=/tmp/claude-0/fix-bin/graphite-337b [F]=/tmp/claude-0/fix-bin/graphite-339)
n=0
for a in E F F E F E E F; do
  n=$((n+1)); date -u +"%FT%TZ r$n-$a start"
  C4S_PRESSURE=60 python3 pressure.py $a "${BIN[$a]}" runs/r$n-$a || echo "r$n-$a FAILED"
done
echo c4d-done $(date -u +%FT%TZ)
