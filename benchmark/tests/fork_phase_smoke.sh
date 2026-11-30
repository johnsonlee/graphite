#!/bin/sh
# Usage: fork_phase_smoke.sh trusted-jmh.jar writable-cgroup-v2-parent fresh-output
set -eu
jar=$(realpath "$1")
parent=$(realpath "$2")
mkdir "$3"
out=$(realpath "$3")
bench=$(cd "$(dirname "$0")/.." && pwd)
root=$(mktemp -d "$parent/graphite-handshake-XXXXXX")
trap 'for leaf in "$root"/fork-*; do [ ! -d "$leaf" ] || rmdir "$leaf"; done; rmdir "$root"' EXIT
GRAPHITE_PHASE_CLK_TCK=$(getconf CLK_TCK)
export GRAPHITE_PHASE_CLK_TCK
export GRAPHITE_PHASE_ROOT="$root"
cp "$bench/jvm/fork-resource-launcher.sh" "$out/java-wrapper"
chmod 700 "$out/java-wrapper"
java_path=$(java -XshowSettings:properties -version 2>&1 | sed -n 's/^[[:space:]]*java.home = //p')
export GRAPHITE_PHASE_JAVA_FILE="$out/launcher-java.path"
realpath "$java_path/bin/java" > "$GRAPHITE_PHASE_JAVA_FILE"
mkdir "$out/shims"
printf '#!/bin/sh\nexit 99\n' > "$out/shims/java"
chmod +x "$out/shims/java"
javac -cp "$jar" -d "$out" "$bench/jvm/src/test/java/BuildPhaseSmoke.java"
PATH="$out/shims:$PATH" "$out/java-wrapper" -Xmx128m -cp "$jar:$out" BuildPhaseSmoke "$out/delegated.json" complete
GRAPHITE_PHASE_ROOT='' GRAPHITE_PHASE_ERROR='no delegated cgroup' "$out/java-wrapper" \
    -Xmx128m -cp "$jar:$out" BuildPhaseSmoke "$out/unavailable.json" unavailable
# Deliberately bypass the controller/wrapper: Java and this launcher share the
# delegated parent. Even with a real cgroup containing both PIDs it is not this
# fork's measurement domain, and must never yield a CPU number.
GRAPHITE_PHASE_LEAF="$parent" GRAPHITE_PHASE_ROOT="$root" \
    "$java_path/bin/java" -Xmx128m -cp "$jar:$out" BuildPhaseSmoke "$out/shared.json" unavailable
mkdir "$out/already-present" "$out/heap" "$out/agent-classes"
javac -d "$out/agent-classes" "$bench/jvm/src/main/java/HeapGuard.java"
printf 'Premain-Class: HeapGuard\n\n' > "$out/manifest"
jar cfm "$out/guard.jar" "$out/manifest" -C "$out/agent-classes" .
rm "$GRAPHITE_PHASE_JAVA_FILE"

# The real generated JMH fork is asked to build into an existing directory. It
# must refuse before doing any graph work and retain an incomplete resource receipt.
if JAVA_TOOL_OPTIONS="-Xmx4g -XX:+UseG1GC \"-javaagent:$out/guard.jar=jar,$out/heap\"" java -Xmx4g -cp "$jar" org.openjdk.jmh.Main 'Fixture64BuildBenchmark.buildAndSaveDistinctRealGraphs$' \
    -f 1 -wi 0 -i 1 -foe true -jvm "$out/java-wrapper" \
    -jvmArgs "-Xmx4g -XX:+UseG1GC \"-Dgraphite.fixture64.output=$out/already-present\" \"-Dgraphite.fixture64.resourceOutput=$out/aborted.json\"" \
    > "$out/jmh.log" 2>&1; then
    echo "JMH accepted an existing output" >&2
    exit 1
fi
test "$(cat "$GRAPHITE_PHASE_JAVA_FILE")" = "$(realpath "$java_path/bin/java")"
grep -q 'Fresh graph output must not already exist' "$out/jmh.log"
java -Xmx128m -cp "$jar:$out" BuildPhaseSmoke "$out/aborted.json" aborted
