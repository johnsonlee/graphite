# Real graph field checks

Run these explicit checks locally on the same private 64 real graph directories. Keep generated graphs, paths, classpaths, logs and results outside the checkout. Do not publish them. The test server listens on loopback and does not add Cypher properties or public routes to Graphite.

## Correctness before measurement

Use JDK 17 with G1. Set `NAMES` to a file with exactly 64 distinct, sorted graph directory names, one per line. Set `SOURCE` to their immutable common parent and `OUT` to a new directory outside the checkout. Use the same verified input seal throughout. Run from the repository root.

```bash
set -euo pipefail
mkdir "$OUT"
export JAVA_TOOL_OPTIONS="-Xmx4g -XX:+UseG1GC -XX:+ExitOnOutOfMemoryError"
./gradlew --offline --no-daemon --max-workers=3 -Pkotlin.compiler.execution.strategy=in-process \
  '-Dorg.gradle.jvmargs=-Xmx4g -Dfile.encoding=UTF-8' -I benchmark/field-evolution/classpath.gradle \
  "-PfieldClasspathFile=$OUT/classpath" :explore:fieldClasspath
cargo build --locked --offline -p graphite-storage --example field_evolution --message-format=json > "$OUT/build.jsonl"
reader=$(jq -er 'select(.target.name=="field_evolution" and .executable!=null) | .executable' "$OUT/build.jsonl")
"$JAVA_HOME/bin/java" -Xms4g -Xmx4g -cp "$(cat "$OUT/classpath")" io.johnsonlee.graphite.cli.WriteFive \
  "$NAMES" "$SOURCE" "$OUT/data" > "$OUT/writer.log"
"$reader" "$NAMES" "$SOURCE" "$OUT/data" "$OUT/archives" > "$OUT/native.tsv"
python3 -B benchmark/field-evolution/projection.py "$JAVA_HOME/bin/java" "$OUT/classpath" \
  "$OUT/native.tsv" "$OUT/data" "$OUT/checks"
```

The JVM derives all columns from the original graph. It saves a plain copy, adds six payloads on another copy and preserves the columns on a third save without passing the fields. It validates mapped and eager reads. Rust derives independent values from the original unextended records and checks all keys, values, bytes and complete native multisets across the copies and packed archives. Rust compares incoming tuples against the JVM outgoing traversal. It reports reverse pairs, duplicate identities and different kinds sharing directed endpoints separately. Only graph IDs and lookup keys enter the test server. Expected values stay on the client.

| Family | Test row | Value |
| --- | --- | --- |
| Node | CallSite ID | Number of arguments |
| Edge | DataFlow source, destination and kind | Multiplicity of that complete logical tuple |
| Metadata | Graph row 0 | Method count |
| Types | Table row 0 | Number of declared field bindings |
| Index | StringConstant, LocalVariable and CallSite tags | Population by traversal versus index |

The test reserves no production IDs. In this fixture only, sparse column 65538 packs two checked 29-bit endpoint IDs followed by a four-bit code from the explicit list in Logical.kt. Out-of-range inputs fail. Opaque column 65539 independently records a sorted multiset with full ASCII kind names, lengths and multiplicities. Opposite traversal orders must agree. Identical parallel records have counts, not invented instance identities.

## Projection paths

S0 executes the native computation on the plain resave. S1 executes it on the extended files without reading extension values. S2 opens those same files and substitutes actual column reads inside a test-only HTTP request. The handler acquires all leases, runs real Cypher through a shared request context and serializes the response with the production serializer. Every request must return all 64 ordered groups. A separate valid rewrite increments only the first graph's metadata value. S1 must remain identical and S2 must change just that value. The correctness driver checks first use and four concurrent clients, without using timings for acceptance.

Keep the standard 73 cases and mixed workloads separate. A failed concurrency or compatibility check invalidates timing on that path. No downgrade in client count, fallback to native answers or substitution of the ordinary workload can verify field reads.

## Supplemental measurements

Use separate fresh schedules. On the common v3 corpus compare main, the published stable tag and the candidate running S0. Compare main and candidate on an identical plain v4 resave. Keep the stable v4 refusal separately. Only the candidate implements all three states. Compare S0, S1 and S2 with identical candidate binaries. The two native control builds accept only S0 and use the same native expressions. Their test source omits the unavailable field API.

Each three-arm comparison runs ABC, CBA, BCA, ACB, CAB and BAC. The two-arm comparison runs AB and BA. Retain all raw samples, including failures. Each arm launches separate JVMs for startup, four-client pressure and isolated service. Service starts with one complete response and two warmups. Measure 20 further responses per pressure client or 40 from one isolated client. Check each full body and require actual four-way overlap of the HTTP intervals. Client overlap alone cannot establish server saturation. Compute nearest-rank p50 and p95 within each repeated case, then report each paired delta, their equal-weight mean and range. Report first responses, phase CPU, lifetime CPU and lifetime peak RSS separately. No cached measurements enter formal comparisons.
