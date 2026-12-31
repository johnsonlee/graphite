#!/usr/bin/env bash
# Publish one validated receipt without changing the measured tree, index or checkout.
set -euo pipefail
if [ "$#" -ne 2 ]; then
  echo "Usage: bash $0 /path/to/real64.json.gz <PR-source-remote>" >&2
  exit 2
fi
remote=$2
git remote get-url -- "$remote" >/dev/null
head=$(git rev-parse --verify HEAD)
ref="refs/heads/benchmark-evidence/$head"
directory=$(mktemp -d)
trap 'rm -rf -- "$directory"' EXIT
cp -- "$1" "$directory/real64.json.gz"
python3 "$(dirname "$0")/local_gate.py" --head "$head" "$directory/real64.json.gz"
blob=$(git hash-object -w --no-filters "$directory/real64.json.gz")
tree=$(printf '100644 blob %s\treal64.json.gz\n' "$blob" | git mktree)
previous=$(git ls-remote --refs -- "$remote" "$ref")
parent=()
if [ -n "$previous" ]; then
  git fetch --no-tags --no-write-fetch-head -- "$remote" "$ref"
  parent=(-p "${previous%%[[:space:]]*}")
fi
commit=$(git commit-tree "$tree" ${parent[@]+"${parent[@]}"} -m "Local real64 evidence for $head")
git push -- "$remote" "$commit:$ref"
printf 'Submitted %s at %s\n' "$commit" "$ref"
