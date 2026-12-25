# Real64 query path coverage v1

Open the [case matrix](matrix.md) to look up a query, its observed engine paths and available measurements. The [mixed pilot](pilot/results.md) covers eight cases with concurrent controls. The required 73-case gate is unchanged.

## What the evidence establishes

* **Present.** [catalog.json](catalog.json) records exact text, SHA-256, suite order, fixture terms and 64 graph fingerprints. The [inventory test](../src/local_query/coverage.rs) calls each real workload constructor. [Regular queries](../src/native.rs) combine three terms × ten shapes, four distribution cases and [39 fixed entries](../src/native_queries.json). On this fixture 73 IDs yield 69 texts. Each parameterized-as-literal case repeats its four-properties query. The broad-all-64 term also repeats dense (`get`). None exercises parameter binding.
* **Executed.** [dispatch.tsv](dispatch.tsv) records complete successful untimed executor runs by ID. The [probe](../../backend/cypher/src/engine/path_tests.rs) loads the 64 persisted graphs in registry ID order, uses cross-graph mode, compact output, pagination probe and the HTTP default window of 1,000. The set of observed branches is per request. It records neither invocation counts nor order. Thread-local hooks cannot establish which branches ran on other worker threads. The HTTP server has no probes. These receipts establish engine execution separately from transport and load.
* **Measured.** [Hosted observations](hosted.tsv) use only the base arm at `395868605d2d5d9fe3866a53ec9cc8dd71cfcbfe` in [run 49790347863 attempt 3](https://github.com/johnsonlee/graphite/actions/runs/49790347863/attempts/3), artifact `benchmark-report-271-3`. All 73 query hashes matched. The [complex catalog](../complex_aggregation_queries.json) has [historical measurements](../../docs/query-performance-evidence/2026-11-11/complex-p95/paired-measure-01-summary.md) on different revisions. The [variant constructors](../src/local_query.rs) replace only co-use, so three six-case suites contribute eight distinct queries. Wide and dense have dispatch proof here and no new repeated load measurements. Keep [historical variant evidence](../../docs/query-performance-assessment-2026-11-11.md) separate. TCK examples supply semantic references only.
* **New coverage.** [Mixed](../src/local_query/mixed.rs) adds three queries and reuses five controls. The five suites total 99 memberships, 84 IDs and 80 texts. The [samples](pilot/samples.tsv) and [resources](pilot/resources.tsv) cover the two orders in the [declared protocol](protocol.md). The [auditor](evidence.py) checks each report row against its record, request duration against the receipt and client interval, complete response bytes against receipts, equality across all runs, scope and query hashes before exporting. It also checks the exact query inventory, matching sealed files across orders, sequential requests per worker and completion of each stage before the next begins. All 64 graphs must have graph.parallel for the lossless oracle, or none for the historical oracle. The three mixed result sets must match that independent storage walk. Every request targeted all 64 graphs. LIMIT may stop early. Dense filled its 200 rows from the first graph, localized-late from the last, targeted returned 11 rows across two graphs and zero returned none. Scope and contributing graphs are different quantities.

## How to read the dispatches

Each row joins to the complete query by ID and digest. The operator column abbreviates clauses and selected functions in these fixed templates. The [pipeline](../../backend/cypher/src/engine/pipeline.rs) selects the branches below. A hit proves that branch for the pinned query and inputs. Recheck it after changing a predicate, ordering, LIMIT, graph layout, dialect or budget.

| Marker family | Selection and evidence boundary |
|---|---|
| count-index, callsite-groups, distinct-index | [Count, grouping and distinct](../../backend/cypher/src/engine/fastpath.rs) on simple supported projections. The bounded-groups and bounded-distinct markers require the nested bounded algorithm to return a result. |
| grouped-with, ordered-property | [Grouped WITH](../../backend/cypher/src/engine/grouped_with.rs) requires a supported count filter and validated ordered CallSite data. [Ordered properties](../../backend/cypher/src/engine/ordered_property.rs) require the supported sort shape and an executable plan. |
| partition | [Weighted partitions](../../backend/cypher/src/engine/partition.rs) require an aggregation whose dependencies allow equivalent rows to be combined. Edge-slots sweeps relationships, type-walk enumerates types, scalar-columns and pair-columns group string IDs within a graph. |
| compact, scan, source-scan, bitmap-* | [Scan pushdown](../../backend/cypher/src/engine/scan.rs) uses compact output for simple property projections with an empty seed and no order, DISTINCT or aggregation. Bitmap counts candidate sources after the CallSite prefilter. Multiple candidates can lead to only one contributing graph. Source-scan takes the per-source route. |
| id-seek, hop, string-seed, matcher | [ID lookup](../../backend/cypher/src/engine/id_candidate.rs), [one-hop pushdown](../../backend/cypher/src/engine/hop.rs), [literal string/class seed](../../backend/cypher/src/engine/string_seed.rs) or [general matching](../../backend/cypher/src/engine/matching.rs). The new deep query filters StringConstant values containing http before following three to five DATAFLOW edges. |
| fused-return, fused-with, with-stream, eager-match | The pipeline can stream a final projection or intermediate WITH. [With-stream](../../backend/cypher/src/engine/with_stream.rs) needs an eligible downstream projection. Eager-match enters the ordinary clause loop. |
| stream-aggregate, collect-prefix, optional-groups, degree-histogram, degree-maximum, two-hop-groups | General streaming aggregation or specializations for [bounded collection slices](../../backend/cypher/src/engine/collect_prefix.rs), [optional sink counting](../../backend/cypher/src/engine/optional_groups.rs), [degree frequencies and maxima](../../backend/cypher/src/engine/degree_groups.rs) and [two-hop distinct endpoints](../../backend/cypher/src/engine/two_hop_groups.rs). |
| pair-unwind, inline-mask, dense-mask, sparse-mask | [Two UNWINDs and pair comparison](../../backend/cypher/src/engine/unwind_groups.rs) on proven string lists without a work budget. [Compact counts](../../backend/cypher/src/engine/unwind_groups_compact.rs) use zero, one through eight, or more than eight additional 64-bit words across distinct values and provenance. Graph, graph plus caller-length bucket, and caller keys hit inline, dense and sparse respectively. Physical scope stays 64. |

## What to investigate next

1. Fanout and skew dominate this mix. In AB, fanout p95 moved from 539.832 to 531.816 ms (−8.017 ms). BA moved from 518.894 to 530.505 ms (+11.611 ms). Fanout and skew p50 increased in both orders. Investigate sensitivity to degree concentration and different mixes of large and small graphs before drawing conclusions. CallSites had at most one outgoing DATAFLOW edge here. Using StringConstant instead exposed a maximum of 1,889. The most common target had 489,895 calls versus 15,353 at rank 20.
2. The [legacy pilot](pilot/oracle.json) produced 8,094 deep trails across 58 graphs. The [lossless graphs](oracle.json) contain 8,368 trails. Counts changed on 19 of 64 graphs, including 580 to 660 on tika-15. Fanout and skew were unchanged. The original pilot timings apply only to the legacy graphs. Next test less selective seeds and higher branching with explicit cancellation and bounded work. No current evidence covers their combined tail, a method-source guard hit, or bitmap-single. The two ordinary hop cases alone cannot prove those paths.
3. Genuine bound parameters, 65+ physical graphs, cold filesystem cache, concurrent replacement, saturation, and work-budget fallbacks remain unmeasured. Revisit co-use under mixed traffic given its historical tail. A dense or sparse mask alone does not demonstrate more graphs.

Both orders passed correctness and stability checks in the pilot. The separate capacity smoke uses a duplicated fixture for correctness only. Pressure wall changed by −18.196 and +6.732 ms, and readiness by +103.117 and −12.248 ms. Available server CPU and process lifetime peak RSS stayed within +5% separately. Pressure-only peak RSS, Linux host OOM evidence and performance acceptance remain open. No construction comparison was made. This change adds coverage without changing production query logic. Timing differences cannot be attributed to an optimization. Additional test-only nested probes were added after the pilot. The retained binaries are identified by their digests.

## Reproduce and refresh

Start with the fast checks from the repository root. No graphs are required. Python uses the standard library.

```sh
cargo test --locked -p graphite-benchmark --lib query_path_catalog
cargo test --locked -p graphite-cypher --lib query_path_
python3 -B -m unittest discover -s benchmark/query-paths
python3 -B benchmark/query-paths/matrix.py
python3 -B benchmark/query-paths/evidence.py
```

For a new real64 input, use JDK 17 and the trusted base checkout. Verify the sizes and SHA-256s of the four JARs against [the fixture pins](../src/plan.rs). Set OUT to an existing scratch directory with an absolute path and use fresh output paths. The standalone preparation below is a correctness step. A verified existing production manifest may be reused.

```sh
export JAVA_TOOL_OPTIONS=-Xmx4g
./gradlew :webgraph:prepareBenchmarkFixtures :webgraph:jmhJar
build=frontend/jvm/webgraph/build
fixtures="$build/benchmark-fixtures"
producer=io.johnsonlee.graphite.webgraph.Fixture64GraphPreparation
java -Xmx4g -cp "$build"/libs/*-jmh.jar "$producer" --self-test-order-fingerprint
java -Xmx4g -XX:+ExitOnOutOfMemoryError -Dgraphite.correctness.only=true \
  "-Dandroid.jar.path=$(echo "$fixtures"/android-all-*.jar)" \
  "-Dtika.jar.path=$(echo "$fixtures"/tika-app-*.jar)" \
  "-Dhive.jar.path=$(echo "$fixtures"/hive-exec-*.jar)" \
  "-Dkotlin.compiler.jar.path=$(echo "$fixtures"/kotlin-compiler-embeddable-*.jar)" \
  -cp "$build"/libs/*-jmh.jar "$producer" "$OUT/real64"
```

Return to the branch with the probes. Set OUT to the same directory. The manifest check includes all terms, paths, source provenance and fingerprints. The direct [storage oracle](oracle.json) independently walks relationship-simple trails, measures outgoing degrees and counts target classes with graph provenance.

```sh
export GRAPHITE_PATH_MANIFEST="$OUT/real64/graphs.tsv"
cargo test --locked -p graphite-benchmark --lib query_path_catalog
GRAPHITE_PATH_TRACE="$OUT/observed.tsv" cargo test --release --locked \
  -p graphite-cypher --lib query_path_ -- --ignored --test-threads=1
```

For historical verification only, point GRAPHITE_PATH_MANIFEST to the legacy pilot manifest and run `cargo test --release --locked -p graphite-cypher --lib legacy_mixed_storage_oracle -- --ignored`. The mixed controller checks only the lossless oracle.

The trace file survives a mismatch. Review every changed case before refreshing dispatch.tsv. To inspect a changed inventory or oracle, set GRAPHITE_PATH_EXPORT or GRAPHITE_PATH_ORACLE respectively to a fresh absolute file for the corresponding test. Review its diff before promoting it. Run matrix.py again after any change. The optional arguments `matrix.py report.json fresh.tsv` verify and extract the pinned hosted artifact. A different artifact requires explicit review of identity and sampling. Keep unavailable evidence marked as such.

Build the CLI separately in both revisions with `cargo build --release --locked -p graphite-cli`. Set A and B to absolute executable paths. Build the new local controller with `cargo build --release --locked -p graphite-benchmark` and set CONTROLLER to its path. Complete correctness, capacity, recovery, tests and lint before pressure. Run the capacity check once per binary with GRAPHITE_CAPACITY_BINARY set to that executable, GRAPHITE_CAPACITY_FIXTURE set to the absolute path of fixture-android-00 and GRAPHITE_CAPACITY_OUTPUT set to a fresh absolute path.

```sh
cargo test --locked -p graphite-benchmark --lib production_server_capacity_smoke -- --ignored
cargo test --locked -p graphite-benchmark -p graphite-cypher
cargo fmt --all --check
cargo clippy --locked -p graphite-benchmark -p graphite-cypher --all-targets --all-features -- -D warnings
```

```sh
run_mixed() {
  "$CONTROLLER" local-query --base "$A" --candidate "$B" \
    --manifest "$GRAPHITE_PATH_MANIFEST" --workload mixed \
    --output "$OUT/$1" --mode "$2" --order "$3"
}
run_mixed smoke smoke ab &&
run_mixed ab pilot ab &&
run_mixed ba pilot ba &&
python3 -B benchmark/query-paths/evidence.py "$OUT/ab" "$OUT/ba" "$OUT/export"
```

Keep the original directories including errors, body files, timing receipts and seals. The exporter requires both complete pairs. It rejects incomplete runs instead of synthesizing samples.
