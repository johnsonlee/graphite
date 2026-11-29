#!/bin/bash
# Runs the declared rounds (PROTOCOL.md). Usage: run.sh <candidate binary> <first round> <last round>
set -u -o pipefail
CAND="$1"; FIRST="$2"; LAST="$3"
ROOT=${ROUNDS_ROOT:-/tmp/claude-0/p6/rounds}
BASE=/tmp/claude-0/base-bin/graphite
COPY=/tmp/claude-0/base-bin-copy/graphite
MANIFEST=/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv
run() { # name candidate order
  local out="$ROOT/$1"
  if [ -e "$out/report.json" ]; then echo "$1 exists, kept"; return; fi
  if [ -e "$out" ]; then mv "$out" "$out.failed-$(date +%s)"; fi
  /tmp/claude-0/base-bin/graphite-benchmark local-query --base "$BASE" --candidate "$2" --manifest "$MANIFEST" \
    --output "$out" --workload regression --mode measure --order "$3" > "$ROOT/$1.log" 2>&1
  echo "$1 exit=$? $(date -u +%FT%TZ)"
}
for r in $(seq "$FIRST" "$LAST"); do
  run "r$r-aa-ab" "$COPY" ab
  run "r$r-ab-ab" "$CAND" ab
  run "r$r-aa-ba" "$COPY" ba
  run "r$r-ab-ba" "$CAND" ba
done
echo rounds-done
