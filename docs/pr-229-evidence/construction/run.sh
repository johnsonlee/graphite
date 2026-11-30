#!/bin/bash
set -u -o pipefail
cd /tmp/claude-0/con
if [ ! -e head-jmh.jar ]; then
  (cd /home/user/graphite && ./gradlew :webgraph:jmhJar --no-daemon -q --max-workers=2 > /tmp/claude-0/con/gradle.log 2>&1; echo "gradle exit=$?")
  cp /home/user/graphite/frontend/jvm/webgraph/build/libs/webgraph-*-jmh.jar head-jmh.jar
  cp /tmp/claude-0/base-wt/frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar base-jmh.jar
  (cd /home/user/graphite && git rev-parse HEAD) > head.rev; sha256sum base-jmh.jar head-jmh.jar > jars.sha256
fi
n=0
for arm in A B B A A B B A A B; do
  n=$((n+1)); out=/tmp/claude-0/con/run-$n-$arm; mkdir -p $out/tmp
  jar=base-jmh.jar; [ $arm = B ] && jar=head-jmh.jar
  python3 /tmp/claude-0/scripts/construct.py run-$n-$arm $jar /tmp/claude-0/p6/fixtures $out -Djava.io.tmpdir=$out/tmp
  python3 - "$out" <<'PY'
import shutil, sys
out = sys.argv[1]
assert out.startswith("/tmp/claude-0/con/run-")
shutil.rmtree(out + "/graphs", ignore_errors=True); shutil.rmtree(out + "/tmp", ignore_errors=True)
PY
done
echo construction-done $(date -u +%FT%TZ)
