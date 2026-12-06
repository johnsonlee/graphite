# Cross-Graph Cypher Optimization Attempts

This log records each benchmark and implementation attempt for cross-graph
Cypher performance. Product changes are accepted only when existing query
semantics and performance guardrails remain intact.

## Goal

- Improve the representative cross-graph agent workflow by at least `10x`.
- Preserve complete cross-graph identity, provenance, aggregation, and traversal
  semantics.
- Avoid regressions in the existing `CypherBenchmark` and end-to-end graph
  benchmark.

### 2026-08-26 - Attempt 000: Representative cross-graph JMH baseline

**Problem:** the existing Cypher benchmark uses one graph with roughly one
thousand nodes. Its variable-length path fixture contains only one-hop edges,
and it does not cover graph-qualified identity or an agent's search-then-expand
workflow. It therefore cannot validate cross-graph performance work.

**Benchmark design:** add `CrossGraphCypherBenchmark` with 16 graphs and 5,000
nodes per graph. Local node IDs intentionally collide across graphs. The only
keyword hit and the eight-edge call chain are in the final graph, ensuring that
the baseline cannot stop after scanning an early graph.

The benchmark covers:

- a keyword miss that must inspect all 80,000 candidate nodes
- a late keyword hit in the final graph
- a two-request agent workflow that discovers an `elementId`, then uses it as
  the seed for a variable-length call-chain query

This attempt changes benchmark and documentation code only. Baseline results
were measured with:

```shell
./gradlew :cypher:jmh \
  -Pjmh.filter='.*CrossGraphCypherBenchmark.*' \
  --no-daemon
```

**Environment:** Apple M3 Max, 64 GiB RAM, macOS 14.3 arm64, OpenJDK
17.0.18, JMH 1.37, one benchmark thread, one fork, three 1-second warmups,
and five 1-second measurements.

| Benchmark | `main` baseline |
|-----------|----------------:|
| `keywordMissAcrossAllGraphs` | `5.018 ms/op` |
| `keywordLateHitAcrossAllGraphs` | `4.974 ms/op` |
| `keywordThenCallChain` | `13.875 ms/op` |

**Conclusion:** baseline established. A miss and a late hit cost the same,
confirming that the filtered fast path still scans every qualified candidate
when fewer than the requested 20 rows match. The two-stage workflow adds a
second full candidate scan plus eager `WITH` materialization and path traversal.

### 2026-08-26 - Attempt 001: Defer filtered-row provenance

**Hypothesis:** the filtered-node fast path adds a provenance set to every
candidate binding before evaluating `WHERE`. Misses discard that binding
immediately, so broad low-selectivity searches allocate provenance for all
80,000 candidates while only zero or one row reaches the result. Moving
provenance creation after a successful predicate should preserve visible and
metadata semantics while reducing allocation and CPU cost.

**Build/save impact:** none. This only changes query execution order for
internal result metadata that is not visible to `WHERE` expressions.

**Validation:**

```shell
./gradlew :cypher:test :cypher:jmh \
  -Pjmh.filter='.*CrossGraphCypherBenchmark.*' \
  --no-daemon

java -jar frontend/jvm/cypher/build/libs/cypher-1.0.0-SNAPSHOT-jmh.jar \
  '.*CrossGraphCypherBenchmark.(keywordLateHitAcrossAllGraphs|keywordThenCallChain)' \
  -wi 2 -i 3 -w 1s -r 1s -f 1 -prof gc
```

| Benchmark | Baseline | Attempt 001 | Speedup |
|-----------|---------:|------------:|--------:|
| `keywordMissAcrossAllGraphs` | `5.018 ms/op` | `2.809 ms/op` | `1.79x` |
| `keywordLateHitAcrossAllGraphs` | `4.974 ms/op` | `2.794 ms/op` | `1.78x` |
| `keywordThenCallChain` | `13.875 ms/op` | `10.882 ms/op` | `1.28x` |

| Allocation | Baseline | Attempt 001 | Change |
|------------|---------:|------------:|-------:|
| `keywordLateHitAcrossAllGraphs` | `35.250 MB/op` | `15.410 MB/op` | `-56.3%` |
| `keywordThenCallChain` | `83.335 MB/op` | `63.495 MB/op` | `-23.8%` |

**Conclusion:** effective and retained, but short of the `10x` target. Deferring
provenance removes most allocation from the filtered fast path. The remaining
keyword cost still creates a qualified node and binding map per candidate, and
the second workflow query still uses the eager generic `WITH` pipeline.

### 2026-08-26 - Attempt 002: Reuse filtered predicate bindings

**Hypothesis:** after Attempt 001, every candidate still creates a new mutable
binding map solely so the expression evaluator can read one variable. A single
map can be reused while scanning because predicate evaluation does not retain
the input binding. Only successful candidates need a durable binding for
projection and provenance.

**Semantic boundary:** expressions that create nested bindings remain safe:
the evaluator copies the input map before adding list or predicate variables.
The reusable map is never returned or stored in a result row.

**Build/save impact:** none. Results are recorded after running the same tests,
JMH benchmark, and GC profiler as Attempt 001.

| Benchmark | Baseline | Attempt 001 | Attempt 002 | Speedup vs baseline |
|-----------|---------:|------------:|------------:|--------------------:|
| `keywordMissAcrossAllGraphs` | `5.018 ms/op` | `2.809 ms/op` | `2.073 ms/op` | `2.42x` |
| `keywordLateHitAcrossAllGraphs` | `4.974 ms/op` | `2.794 ms/op` | `2.225 ms/op` | `2.24x` |
| `keywordThenCallChain` | `13.875 ms/op` | `10.882 ms/op` | `9.599 ms/op` | `1.45x` |

| Allocation | Baseline | Attempt 001 | Attempt 002 | Change vs baseline |
|------------|---------:|------------:|------------:|-------------------:|
| `keywordLateHitAcrossAllGraphs` | `35.250 MB/op` | `15.410 MB/op` | `1.970 MB/op` | `-94.4%` |
| `keywordThenCallChain` | `83.335 MB/op` | `63.495 MB/op` | `48.774 MB/op` | `-41.5%` |

**Conclusion:** effective and retained, but still short of the `10x` target.
The filtered scan now allocates very little per candidate. Its remaining cost
is qualified-node construction plus generic expression dispatch. The workflow
remains dominated by the eager `MATCH -> WHERE -> WITH` seed lookup.

### 2026-08-26 - Attempt 003: Compile direct string filters

**Hypothesis:** common keyword discovery uses a node property with a literal
`STARTS WITH`, `ENDS WITH`, or `CONTAINS` predicate. The AST is constant for the
query, so resolving that shape and dispatching through the generic expression
evaluator for every candidate is unnecessary. A compiled predicate can inspect
the raw node and create a graph-qualified value only for matches.

**Semantic boundary:** the direct path is limited to a single node label, no
inline node properties, one literal string predicate, a non-aggregate return,
and a literal limit. All other expressions continue through the existing
evaluator. Tests assert result values, qualified identity, result order, and
provenance for all three string operators.

**Build/save impact:** none. The graph representation and indexes are unchanged.
Results are recorded after tests, JMH, and allocation profiling.

| Benchmark | Baseline | Attempt 002 | Attempt 003 | Speedup vs baseline |
|-----------|---------:|------------:|------------:|--------------------:|
| `keywordMissAcrossAllGraphs` | `5.018 ms/op` | `2.073 ms/op` | `0.437 ms/op` | `11.48x` |
| `keywordLateHitAcrossAllGraphs` | `4.974 ms/op` | `2.225 ms/op` | `0.437 ms/op` | `11.38x` |
| `keywordThenCallChain` | `13.875 ms/op` | `9.599 ms/op` | `8.145 ms/op` | `1.70x` |

`keywordLateHitAcrossAllGraphs` allocation falls from `35.250 MB/op` at
baseline to `0.048 MB/op`, a `99.86%` reduction, with no measured collections
during the profiler run.

**Conclusion:** effective and retained. Attempt 003 crosses the `10x` target
for both worst-case keyword query shapes. It does not yet cross the target for
the complete agent workflow because the graph-qualified seed query still scans
and materializes all 80,000 candidates before `WITH`.

### 2026-08-26 - Attempt 004: Seek graph-qualified element IDs

**Hypothesis:** after keyword discovery, the agent already has a globally unique
`elementId`, but `MATCH (n) WHERE elementId(n) = 'graph:id' WITH n ...` still
scans every node. Pushing this equality into `MATCH` can select the owning graph
and call `Graph.node(NodeId)` directly before the rest of the pipeline runs.

**Semantic boundary:** the seek applies only to a non-optional, single-node
`MATCH` immediately followed by equality between a literal string and either
`elementId(variable)`, `variable.elementId`, or `variable.qualifiedId`. The
resolved candidate is still checked against labels, inline properties, and the
original complete `WHERE` expression. Missing graphs, malformed IDs, missing
nodes, and label mismatches produce no rows. Every other shape falls back to
the existing matcher.

**Build/save impact:** none. The optimization uses the existing graph ID list
and `Graph.node` lookup. Results are recorded after tests and benchmarks.

| Benchmark | Baseline | Attempt 003 | Attempt 004 | Speedup vs baseline |
|-----------|---------:|------------:|------------:|--------------------:|
| `keywordMissAcrossAllGraphs` | `5.018 ms/op` | `0.437 ms/op` | `0.436 ms/op` | `11.51x` |
| `keywordLateHitAcrossAllGraphs` | `4.974 ms/op` | `0.437 ms/op` | `0.441 ms/op` | `11.28x` |
| `keywordThenCallChain` | `13.875 ms/op` | `8.145 ms/op` | `0.466 ms/op` | `29.77x` |

Workflow allocation falls from `83.335 MB/op` at baseline to `0.126 MB/op`, a
`99.85%` reduction.

**Conclusion:** effective and retained. Attempt 004 crosses the `10x` target
for the complete search-then-expand workflow while preserving the keyword gains.
The result confirms that direct graph-qualified lookup, rather than parallel
fan-out, removes the dominant second-stage CPU and allocation cost.

### 2026-08-26 - Attempt 005: Mapped cross-graph benchmark guardrail

**Problem:** the method-level benchmark uses `DefaultGraph`, whose nodes are
already materialized. Production explorer sessions use mapped WebGraph storage,
where a scan must decode each node from mmap. An optimization that only removes
heap-object overhead could overstate the real improvement.

**Benchmark design:** add `CrossGraphMappedQueryBenchmark` in the WebGraph JMH
module. It persists and maps the same 16 graphs, 80,000 colliding local node IDs,
late keyword hit, and eight-edge call chain as the in-memory benchmark. Setup
asserts the keyword result and complete call-chain row count before measurement.

The exact same benchmark commit is run on this branch and on an `origin/main`
worktree so both implementations use an identical fixture and harness. This
attempt changes benchmark and documentation code only.

| Mapped benchmark | `main` | Attempts 001-004 | Speedup |
|------------------|-------:|-----------------:|--------:|
| `keywordMissAcrossAllMappedGraphs` | `14.399 ms/op` | `6.628 ms/op` | `2.17x` |
| `keywordLateHitAcrossAllMappedGraphs` | `14.719 ms/op` | `6.279 ms/op` | `2.34x` |
| `keywordThenMappedCallChain` | `32.087 ms/op` | `6.510 ms/op` | `4.93x` |

**Conclusion:** the mapped guardrail disproves completion at Attempt 004. The
in-memory target is met, but mapped node decoding keeps the production workflow
below `10x`. Further work must avoid deserializing every mapped node during
keyword discovery.

### 2026-08-26 - Attempt 006: Lazy mapped string-property index

**Hypothesis:** mapped storage already has node offsets, type IDs, and a shared
string table. A bounded lazy index of `(nodeId, stringTableId)` can be built from
raw mmap fields without deserializing nodes. A trigram dictionary over distinct
property strings can then answer arbitrary `CONTAINS` terms without rescanning
all strings; only matched nodes are materialized.

**Design:** add an optional `Graph.nodesByStringProperty` capability. Unsupported
graphs and properties retain the direct scan from Attempt 003. Mapped graphs
support common string fields on constants, call sites, fields, locals,
parameters, enum constants, and resource files. They retain at most four
property indexes and 32 small predicate results. Trigram construction is
disabled above 500,000 distinct property strings, and large match sets are not
cached, bounding retained memory.

The mapped benchmark adds a unique keyword miss on every invocation so a fixed
literal result cache cannot manufacture the reported gain. Results are recorded
after unit, mapped integration, performance, and memory regression checks.

**Cold-start policy:** the first access to a supported `(type, property)` uses
the existing direct scan. The second access builds the index. This avoids making
a one-off query pay the index construction cost. The benchmark therefore covers
the first query, the first two queries together, repeated fixed queries, and
repeated queries with a different keyword on every invocation.

An implementation variant using a primitive integer set reduced one-time index
allocation by 12%, but increased the two-query time from `21.9` to `23.2 ms/op`.
It was rejected because reducing CPU time is the primary objective.

**Validation commands:**

```shell
./gradlew :core:test :cypher:test :webgraph:test --no-daemon

./gradlew :webgraph:jmh \
  -Pjmh.filter='CrossGraphMappedQueryBenchmark' \
  --no-daemon

java -jar frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar \
  '.*CrossGraphMappedQueryBenchmark.(uncachedKeywordMissAcrossAllMappedGraphs|coldTwoKeywordSearchesAcrossAllMappedGraphs)' \
  -wi 2 -i 3 -w 1s -r 1s -f 1 -prof gc
```

The baseline was measured from `main` commit `e4d1c6a` in a separate worktree
with the same benchmark fixture. For the two new controls, the benchmark source
was copied to the baseline worktree; the index-reset call was omitted because
`main` has no index. All other fixture and JMH settings were identical.

| Mapped benchmark | `main` | Attempt 006 | Speedup |
|------------------|-------:|------------:|--------:|
| `coldKeywordLateHitAcrossAllMappedGraphs` | `14.719 ms/op` | `6.850 ms/op` | `2.15x` |
| `coldTwoKeywordSearchesAcrossAllMappedGraphs` | `28.463 ms/op` | `21.890 ms/op` | `1.30x` |
| `keywordMissAcrossAllMappedGraphs` | `14.399 ms/op` | `0.019 ms/op` | `757.84x` |
| `keywordLateHitAcrossAllMappedGraphs` | `14.719 ms/op` | `0.060 ms/op` | `245.32x` |
| `uncachedKeywordMissAcrossAllMappedGraphs` | `15.080 ms/op` | `0.020 ms/op` | `754.00x` |
| `keywordThenMappedCallChain` | `32.087 ms/op` | `0.091 ms/op` | `352.60x` |

The unique-keyword benchmark proves that the steady-state improvement does not
come from caching complete query results. It uses the already-built trigram
dictionary to resolve a new predicate each time. The first query is `2.15x`
faster due to Attempts 001-003; the first two queries, including full index
construction, are cumulatively `1.30x` faster than `main`. The target is reached
for the long-lived mapped graph and agent workflow, not claimed for cold start.

| Allocation benchmark | `main` | Attempt 006 | Change |
|----------------------|-------:|------------:|-------:|
| `uncachedKeywordMissAcrossAllMappedGraphs` | `47.333 MB/op` | `0.052 MB/op` | `-99.89%` |
| `coldTwoKeywordSearchesAcrossAllMappedGraphs` | `94.666 MB/op` | `51.321 MB/op` | `-45.78%` |

**Conclusion:** retained. Mapped steady-state keyword search and the complete
search-then-expand workflow exceed the `10x` target while cold and amortized
costs remain below `main`. The index is lazy, bounded to four properties per
mapped graph, and leaves unsupported query shapes on the existing execution
path. Save format, build behavior, eager graphs, and public Cypher results are
unchanged.

### 2026-08-26 - Attempt 007: Preserve qualified-property semantics

**Review finding:** the direct string-filter compiler accepted virtual
cross-graph properties (`graphId`, `elementId`, and `qualifiedId`) but evaluated
them against a raw node. It also rejected an existing empty graph namespace
when seeking an element ID such as `:1`.

**Fix:** virtual qualified properties now stay on the generic evaluator, where
the binding is a `QualifiedNode`. Element-ID parsing accepts a separator at
offset zero while continuing to reject missing separators and missing local
IDs. Regression tests assert concrete results for string operations on all
three virtual properties and for an empty graph namespace.

**Conclusion:** retained. This restores behavior present on `main`; it does not
change the indexed raw-property path or its benchmark results.

### 2026-08-27 - Attempt 008: Demand-aware admission and byte budgets

**Review findings:** the second access built a complete property and trigram
index even when both queries found their `LIMIT 1` result at the first node. A
100,000-node reproduction took `21.922 ms` and allocated about `39.9 MB`, versus
`0.029 ms` and `79 KB` on `main`. The 500,000-distinct-string guard also bounded
dictionary cardinality rather than trigram postings or retained bytes.

**Design:** Cypher now passes its remaining result limit to the storage-aware
lookup. Before an index exists, a finite query lazily scans raw mmap string IDs
and materializes matching nodes only. If the consumer satisfies its limit in
the first 256 nodes, no index access is recorded. A scan that crosses that
threshold marks the property as worth indexing on its next access. This keeps
early hits at scan cost while making a one-off late hit or miss cheaper than
deserializing every node.

Index retention has independent conservative budgets:

| Retained structure | Per-property limit |
|--------------------|-------------------:|
| node ID, string ID, and unique-string arrays | `8 MiB` |
| trigram builders/postings | `16 MiB`, `1,000,000` postings |
| predicate-result cache | `2 MiB`, 32 entries |

The predicate-result estimate includes both matching ID arrays and the retained
query string, so long agent-generated literals consume the same byte budget.
The existing four-property LRU therefore has an estimated upper bound of
`104 MiB` per mapped graph for these structures, rather than an unbounded size
hidden behind an entry count. Trigram construction still rejects more than
500,000 unique strings. Crossing either trigram limit discards the partial
builder and scans the unique-string dictionary; crossing the base-array budget
keeps finite Cypher queries on the raw-field scan and unlimited callers on the
existing fallback. Neither condition throws or changes query results.

The early-hit and cold-query controls use the same 16 persisted graphs and
80,000 nodes on `main` and this branch:

```shell
java -jar frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar \
  '.*CrossGraphMappedQueryBenchmark.(coldTwoEarlyHitKeywordSearchesAcrossAllMappedGraphs|coldKeywordLateHitAcrossAllMappedGraphs|coldTwoKeywordSearchesAcrossAllMappedGraphs)' \
  -wi 2 -i 5 -w 1s -r 1s -f 1 -prof gc
```

| Mapped benchmark | `main` | Attempt 006 | Attempt 008 |
|------------------|-------:|------------:|------------:|
| two early `LIMIT 1` searches | `0.038 ms` | not measured on this fixture | `0.038 ms` |
| cold late hit | `14.719 ms` | `6.850 ms` | `4.853 ms` |
| two cold late/miss searches | `29.292 ms` | `21.890 ms` | `18.438 ms` |

Early-hit allocation is `96.860 KB/op` on Attempt 008 versus `96.723 KB/op` on
the identical `main` fixture. Two cold searches allocate `41.310 MB/op` versus
`97.225 MB/op` on `main`, a 57.5% reduction. Steady-state unique misses remain
`0.020 ms/op`, and keyword-then-call-chain remains `0.093 ms/op`.

**Retained-memory control:** setup builds one `StringConstant.value` index in
each of the 16 mapped graphs, then the measurement method only holds the
fixture. With Native Memory Tracking enabled, `jcmd GC.run` is followed by
`GC.heap_info`, `VM.native_memory summary`, and `ps` while the fork remains idle.

| Full-GC footprint | `main` | Attempt 008 | Difference |
|-------------------|-------:|------------:|-----------:|
| live Java heap | `11,918 KiB` | `16,949 KiB` | `+5,031 KiB` |
| RSS | `178,592 KiB` | `233,056 KiB` | `+54,464 KiB` |
| committed Java heap | `69,632 KiB` | `131,072 KiB` | `+61,440 KiB` |

The live-object increase is about `314 KiB` per graph for this fixture. The
larger RSS delta tracks G1's committed heap, not live index objects; both raw
numbers are retained here rather than presenting RSS as heap usage.

Regression tests assert that repeated early limited queries leave the index
count at zero, a later admitted access builds exactly one index, and forced
trigram budget exhaustion returns the same matches through dictionary scan.

**Conclusion:** retained. Attempt 008 removes the early-hit regression, improves
cold and amortized performance beyond Attempt 006, and replaces cardinality-only
guards with explicit posting and byte budgets plus result-preserving fallback.

### 2026-08-27 - Attempt 009: Production broad-discovery query

**Production evidence:** an agent using Graphite 2.2.2 began feature discovery
with this query shape over the aggregate server:

```cypher
MATCH (n)
WHERE (exists(n.class) AND n.class CONTAINS 'ThankYou')
   OR (exists(n.name) AND n.name CONTAINS 'ThankYou')
   OR (exists(n.caller_class) AND n.caller_class CONTAINS 'ThankYou')
   OR (exists(n.caller_name) AND n.caller_name CONTAINS 'ThankYou')
   OR (exists(n.callee_class) AND n.callee_class CONTAINS 'ThankYou')
   OR (exists(n.callee_name) AND n.callee_name CONTAINS 'ThankYou')
RETURN DISTINCT n.class AS class, n.name AS name,
    n.caller_class AS caller, n.caller_name AS callerMethod,
    n.callee_class AS callee, n.callee_name AS calleeMethod
LIMIT 120
```

The agent also enumerated `/api/graphs` and called each scoped Cypher route,
which is client-side fan-out. The aggregate server already exposes
`/api/cypher` for one cross-graph query. `/api/graphs` itself reads cached graph
descriptors, so its timeout while these searches were running is consistent
with server saturation rather than graph-list computation.

**Root cause:** `RETURN DISTINCT` excluded the filtered-node fast path, while
the guarded six-way `OR` could not compile as a direct string filter. The
generic pipeline therefore materialized every unlabeled node and binding,
interpreted the full expression per node, projected every match, deduplicated
the projected rows, and only then applied `LIMIT 120`.

**Design:** filtered single-node `DISTINCT ... LIMIT` queries now stream rows
and retain at most the requested distinct results. Qualified cross-graph
execution continues scanning after the limit so later duplicate rows still
contribute complete graph provenance.

For a disjunction of direct `STARTS WITH`, `ENDS WITH`, or `CONTAINS`
predicates, with an optional matching `exists(property)` guard, the planner
narrows an unlabeled scan to node types that can expose those properties. It
uses each graph's storage-aware string lookup, unions matching node IDs, and
materializes matching nodes only. Annotation nodes retain generic evaluation
because their dynamic value map can expose the same property names. Any
unsupported property, mismatched guard, aggregation, ordering, or more complex
expression stays on the generic evaluator.

**Benchmark fixture:** 16 persisted mapped graphs, each with 5,000 string
constants and 2,000 call sites (112,000 nodes total). Every tenth call site has
a unique `ThankYou` caller class. The benchmark uses the production query
above and checks all 120 returned rows. The `main` comparison uses an identical
fixture in a separate clone at `e4d1c6a`.

```shell
./gradlew :webgraph:jmh \
  -Pjmh.filter='BroadDiscoveryMappedQueryBenchmark.*' \
  --no-daemon

java -jar frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar \
  '.*BroadDiscoveryMappedQueryBenchmark.coldBroadDiscoveryAcrossAllMappedGraphs' \
  -wi 2 -i 3 -w 1s -r 1s -f 1 -prof gc
```

| Broad discovery benchmark | `main` | Attempt 009 | Speedup |
|---------------------------|-------:|------------:|--------:|
| repeated query | `59.394 ms/op` | `2.884 ms/op` | `20.59x` |
| cold hit after index reset | `59.394 ms/op` | `11.208 ms/op` | `5.30x` |
| cold miss after index reset | not measured | `8.368 ms/op` | n/a |

The profiler run allocates `137.930 MB/op` on `main` and `25.203 MB/op` on the
cold branch path, an 81.7% reduction. The corresponding profiler times are
`60.139 ms/op` and `11.881 ms/op`.

**Limit:** this is query planning and allocation control, not a hard CPU
budget. Arbitrary Cypher outside the recognized shape can still perform a
large scan. Request deadlines, cooperative cancellation, and a Cypher
concurrency bulkhead remain separate availability work.

**Conclusion:** retained. This attempt covers the reported 2.2.2 query shape
and removes the main deserialization and intermediate-row costs without
changing `DISTINCT`, `LIMIT`, or provenance semantics.

### 2026-08-27 - Attempt 010: Predicate-specific index admission

**Review evidence:** property-level admission created two latency traps. A full
miss made the next finite lookup build the complete index before learning that
its different predicate matched the first node. Evicting an index from the
four-entry LRU left the same property-level admission hot, so the next early
lookup rebuilt the evicted index. Review reproductions measured `25.074 ms/op`
after an admitted miss and `9.810 ms/op` after LRU eviction.

The new storage method on `Graph` also compiled as an abstract JVM interface
method under the project's Kotlin settings. A graph implementation compiled
against 2.2.2 could therefore fail with `AbstractMethodError` when the new
Cypher fast path called it.

**Design:** finite admission is now keyed by node type, property, match mode,
expected string, and lookup limit. A costly scan admits only that exact
predicate and query budget. A different early-hit predicate stays on the lazy
raw mmap scan, and a large-limit scan cannot force a later `LIMIT 1` request to
build the complete index. Admission keeps at most 32 entries and 64 KiB of
estimated retained state. LRU index eviction removes every admission for the
evicted property. Rejected indexes remain on raw scan without repeatedly
attempting construction.

Storage-aware string lookup moved from the `Graph` interface to the optional
`StringPropertyLookup` capability. A `Graph.nodesByStringProperty` extension
performs a safe capability check, so existing implementations retain their old
JVM interface and fall back to `Graph.nodes`. A regression test asserts that
`Graph.class` has no `nodesByStringProperty` method and verifies the fallback.

**Benchmark fixture:** one persisted mapped graph with 50,000 resource nodes
and 50,000 field nodes. Invocation setup performs either a full miss, a
large-limit scan of the same predicate, or an admit/build workload over five
property keys against the four-entry LRU before a first-node `LIMIT 1` query.
Setup time is excluded from the single-shot measurement.

```shell
java -jar frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar \
  '.*MappedStringAdmissionBenchmark.*' -f 1
```

| Admission control | `main` | Attempt 010 |
|-------------------|-------:|------------:|
| early hit after full miss | `0.555 ms/op` | `0.390 ms/op` |
| early hit after same-predicate large-limit scan | `0.518 ms/op` | `0.463 ms/op` |
| early hit after LRU workload | `0.189 ms/op` | `0.263 ms/op` |

All controls are at `main` latency and eliminate the review reproductions'
index-build spikes. Predicate-and-limit-specific admission intentionally gives
uncached, always-changing misses the raw scan instead of a property-level index:
`5.155 ms/op` versus `15.080 ms/op` on `main`, rather than the unsafe previous
branch result of `0.020 ms/op`.

The other cross-graph controls remain improved: cold late hit is
`4.886 ms/op` versus `14.719 ms/op`, two different cold searches are
`10.176 ms/op` versus `29.292 ms/op`, repeated miss is `0.019 ms/op` versus
`14.399 ms/op`, and search-then-call-chain is `0.073 ms/op` versus
`32.087 ms/op`. The cold early-hit pair remains at parity (`0.038 ms/op`).

**Conclusion:** retained. Admission now follows observed cost for the exact
predicate and query limit, eviction resets its decision state, and the
optimization no longer changes the binary contract of `Graph`.

### 2026-08-27 - Attempt 011: Android-scale broad discovery

**Review finding:** the ES regression corpus is too small for this availability
problem. Its limited queries finish in less than one millisecond, so they are
useful smoke tests but do not reproduce CPU pressure from a broad discovery
query.

**Benchmark design:** `AndroidBroadDiscoveryBenchmark` loads only the mapped
graph built from the Android fixture JAR: 5.9 million nodes and about 6.5
million edges. It runs the production six-property guarded disjunction from
Attempt 009, using the common term `android`, and asserts all 120 requested
distinct rows. The benchmark name describes the query workload rather than its
original caller; the agent session is evidence for the query shape, not part of
its execution semantics.

The cold method clears optional string indexes before every invocation. The
repeated method measures the same query in a long-lived mapped graph. The exact
benchmark source was also compiled at `main` commit `e4d1c6a`; its reflective
clear hook is a no-op there because `main` has no mapped string index.

```shell
./gradlew :webgraph:jmh \
  -Pjmh.filter='AndroidBroadDiscoveryBenchmark.*' \
  --no-daemon
```

| Android broad discovery | `main` | Branch | Speedup |
|-------------------------|-------:|-------:|--------:|
| cold query | `7,426.015 ms/op` | `202.359 ms/op` | `36.70x` |
| repeated query | `7,433.167 ms/op` | `199.474 ms/op` | `37.26x` |

**Conclusion:** retained. The production query shape improves by 36-37x on
the real Android-scale corpus. This replaces the ES query table as the primary
large-graph performance evidence. The remaining `199-202 ms` cost is a real
raw mapped-field scan across 5.9 million nodes, so request-level CPU budgets and
concurrency isolation remain valid follow-up work.

### 2026-08-27 - Attempt 012: Lazy ordered candidate union

**Review finding:** the storage-aware disjunction still consumed every matching
candidate into a `LinkedHashMap` and sorted all unique nodes before yielding the
first result. A `DISTINCT ... LIMIT 1` reproduction with 1,000 matching nodes
therefore consumed all 1,000 candidates. This retained `O(matches)` nodes and
paid `O(matches log matches)` sorting cost before `LIMIT` could stop execution.

**Initial design:** assume each storage lookup yields nodes in ascending node-ID
order, then perform a lazy k-way merge across the property streams, retaining
one head per stream and deduplicating equal node IDs as it advances.

A regression test using hand-sorted streams reduced a `LIMIT 1` reproduction
from 1,000 consumed candidates to two. The Android run also improved, but the
test did not represent persisted mapped ordering.

**Conclusion:** rejected and replaced by Attempt 013. Existing mapped type
indexes preserve source hash iteration order, including graphs already written
by 2.2.2. The k-way merge could therefore emit the same node more than once.

### 2026-08-27 - Attempt 013: Unordered mapped candidate deduplication

**Review findings:** a real `save -> loadMapped` fixture returned type IDs in
hash order rather than numeric order. Interleaved property streams could make
the k-way merge emit IDs such as `[4, 6, 4]`; with `RETURN DISTINCT n.id,
rand()`, the duplicate node remains a distinct projected row and displaces a
different match. The large-limit admission JMH also used `path-` in setup and
`path-0` in measurement, so it changed both predicate and limit and could not
prove limit-specific admission.

**Design:** candidate streams are now consumed lazily in storage order and
deduplicated with a primitive node-ID set. No ordering contract is imposed on
existing persisted graphs. The path retains only IDs actually consumed before
the downstream distinct limit is met; it never retains matched `Node` objects
or sorts the complete match set. `LIMIT 1` now consumes one candidate.

A mapped integration test persists an intentionally hash-ordered call-site
fixture, verifies that ID 90 precedes ID 4 in the stored type index, and runs
the `DISTINCT n.id, rand()` reproduction. The result is exactly IDs `[4, 90]`
with no duplicate. A separate unit test supplies explicitly unordered streams
and verifies lazy cross-stream ID deduplication.

The corrected admission benchmark uses `CONTAINS 'path-0'` for both setup and
measurement, changing only `LIMIT 50000` to `LIMIT 1`; it asserts the index is
absent after both stages. It measures `0.518 +/- 0.392 ms/op` on `main` and
`0.463 +/- 0.356 ms/op` on the branch. The latest broad-discovery results are
`2.884 ms/op` repeated on the 16-graph fixture and `202.359/199.474 ms/op`
cold/repeated on Android.

**Conclusion:** rejected and replaced by Attempt 014. The primitive set is lazy
for an unqualified query that stops at its limit, but qualified cross-graph
execution drains every source to collect complete provenance. In that path the
set grows with every unique match and can again consume tens of megabytes on
the Android corpus.

### 2026-08-27 - Attempt 014: Filter-owned candidate streams

**Review finding:** cross-graph `DISTINCT ... LIMIT 1` cannot stop after the
first visible row because later graphs may contribute to that row's provenance.
Attempt 013 therefore retained every unique matching node ID while draining the
remaining candidate streams. At 5.9 million IDs, the primitive hash table alone
would require roughly a 32 MiB backing array and would keep growing on larger
corpora.

**Design:** each candidate stream is owned by its corresponding direct string
filter. The first filter emits all its matches. A later stream emits a node only
when none of the earlier filters matches that node. This works with arbitrary
storage order and retains no node IDs: deduplication memory is bounded by the
number of query filters, which is six for the broad-discovery query. The CPU
tradeoff is at most one property check per earlier filter for each candidate in
a later stream.

The unordered-stream regression now uses contract-correct lookup results: one
node matches both filters, while the other two match only the second filter. It
still produces `[1, 2, 0]` exactly once each. A qualified regression builds two
graphs with 5,000 nodes apiece, where every node matches both filters. It proves
that execution consumes all 20,000 indexed candidates, returns one distinct
row, and merges provenance from both graphs without match-sized deduplication
state. The single-graph `LIMIT 1` guard still consumes only one candidate.

The final Android JAR benchmark measures `207.392 ms/op` cold and `204.300
ms/op` repeated, versus `7,426.015` and `7,433.167 ms/op` on `main`: `35.81x`
and `36.38x` speedups. The 16-graph cross-graph benchmark measures `2.861
ms/op` repeated, `11.661 ms/op` cold hit, and `7.949 ms/op` cold miss.

**Conclusion:** retained. Candidate deduplication is correct for unordered
persisted graphs, remains lazy for single-graph limits, uses memory independent
of match count for qualified execution, and preserves the Android-scale
speedup.

### 2026-08-28 - Attempt 015: Android schema-discovery baseline

**Observed query shape:** an agent first samples labels and property keys with
`MATCH (n) RETURN labels(n), keys(n) LIMIT 20`, then requests a label histogram
with `MATCH (n) UNWIND labels(n) AS label RETURN label, count(*) AS c ORDER BY c
DESC LIMIT 50`. The first query inspects only 20 nodes because the generic
pipeline can push its limit into the match. The second query cannot push its
limit through `UNWIND`, aggregation, and ordering, so it materializes and
expands every matched node before retaining the top 50 result rows.

**Benchmark:** `AndroidSchemaDiscoveryBenchmark` runs both unmodified queries
against the persisted 5,938,826-node Android graph. The benchmark name describes
the workload rather than the client that generated it, so it remains usable for
CLI, HTTP, and agent callers.

```shell
./gradlew :webgraph:jmhJar --no-daemon
java -jar frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar \
  'AndroidSchemaDiscoveryBenchmark.*' \
  -wi 1 -i 3 -w 1s -r 1s -f 1 -prof gc -foe true
```

| Query | Time | Allocation per operation | GC time |
|-------|-----:|-------------------------:|--------:|
| `labels/keys LIMIT 20` | `0.018 ms/op` | `56,480 B/op` | `17 ms` total |
| `UNWIND labels + count` | `8,733.299 ms/op` | `11,211,740,267 B/op` | `12,313 ms` total |

**Conclusion:** retained as the baseline. Calling `labels()` or `keys()` is not
itself the pressure source when an early limit applies. The full-node scan,
row expansion, aggregation, and sort in the histogram query allocate roughly
11.2 GB per execution even at 5.9 million nodes. At the reported 80-million-node
deployment scale, this execution model is not viable; the histogram must use
existing type metadata instead of visiting nodes.

### 2026-08-28 - Attempt 016: Type-index label histogram

**Design:** recognize the exact schema-discovery shape from Attempt 015 and
derive its counts from `Graph.nodeCount(concreteType)`. Graphite labels are a
fixed projection of concrete node types, including aggregate labels such as
`Constant`, `Resource`, and `Annotation`. The executor sums each type count into
those labels, sorts the small metadata result, and retains cross-graph
provenance. It does not load or materialize a node.

The optimization is deliberately narrow. It requires an unlabeled single-node
`MATCH`, `UNWIND labels()` of that node, a label plus `count(*)` projection,
ordering by the count alias, and a literal limit. Unsupported shapes use the
generic pipeline. A graph that cannot provide an indexed `nodeCount` also falls
back to the generic implementation.

Tests prove that the optimized query never calls `Graph.nodes`, returns concrete
and aggregate label counts, supports aliases and limits, sums counts across
graphs, and preserves every contributing graph ID. A separate fallback test
uses a graph with no count metadata and verifies the original scan result.

The same Android benchmark and JVM settings from Attempt 015 produce:

| Query | Baseline | Attempt 016 | Change |
|-------|---------:|------------:|-------:|
| `labels/keys LIMIT 20` | `0.018 ms/op`, `56,480 B/op` | `0.014 ms/op`, `52,944 B/op` | no regression |
| `UNWIND labels + count` | `8,733.299 ms/op`, `11,211,740,267 B/op` | `0.010 ms/op`, `35,768 B/op` | `873,330x` faster, `313,456x` less allocation |

`./gradlew :cypher:check --no-daemon` passes, including tests, detekt, and Kover
verification. Explicit application line coverage is `98.1245%`.

**Conclusion:** retained. The production query is now bounded by the number of
Graphite node types and selected graphs rather than the number of nodes. The
5.9-million-node Android result exceeds the 100x target by more than four orders
of magnitude, and the already-limited labels/keys sample does not regress.

### 2026-08-28 - Attempt 017: Cypher admission and work budgets

**Remaining risk:** the label histogram fast path cannot cover every query an
agent can generate. For example, replacing `labels(n)` with `keys(n)` requires
per-node property inspection. A result `LIMIT` still applies after `UNWIND`,
aggregation, and ordering, so it does not bound the preceding scan or retained
match rows.

**Design:** HTTP Cypher endpoints now share a non-queuing semaphore with a
default of two active queries. Each admitted request also receives a 250,000
work-unit budget. The intended accounting covers generic node scans, direct
string-filter candidates, relationship scans, path reconstruction, UNION
segments, and cross-graph sources. Metadata fast paths consume no units. This
attempt divides the request budget evenly across fanout graphs.

The limits are configurable with `--max-concurrent-cypher` and
`--cypher-work-budget`. Concurrency and work-budget rejections return HTTP 429
with machine-readable codes `cypher_concurrency_limit` and
`cypher_work_budget_exceeded`; only concurrency rejection includes
`Retry-After`. Syntax and semantic query errors remain HTTP 400. The OpenAPI
document and README describe both responses and options.

An initial implementation consulted a `ThreadLocal` even when no budget was
configured. Its first JMH run moved `singleHopRelationship` from `29.230` to
`30.278 us/op`, with separated confidence intervals. The retained design makes
work tracking a construction-time pipeline capability: the default library
executor never sets or reads the tracker, while HTTP creates a budget-enabled
pipeline.

**Android budget benchmark:** the new SingleShot benchmark runs the unoptimized
`MATCH (n) UNWIND keys(n) ... count(*) ... LIMIT 50` shape on the persisted
5,938,826-node Android graph. The original run reported `109.710 ms/op` and
`259,665,267 B/op`, but did not retain enough fixture evidence to support its
node-count and GC claims. An independent harness run measured `108.846 ms/op`,
`298,504,171 B/op`, and one or two collections per measured invocation. Attempt
018 reruns the final implementation against the fixture-validated corpus and
replaces these resource conclusions.

```shell
java -jar frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar \
  'AndroidSchemaDiscoveryBenchmark.boundedPropertyKeyHistogram' \
  -i 3 -r 1s -f 1 -prof gc -foe true
```

**Method-level regression:** latest `main` (`44b5756`) and the branch were run
from separate local checkouts on the same machine with the standard JMH task.
Values are `us/op`; every confidence interval overlaps and every score change
is below 4%.

| `CypherBenchmark` | `main` | Attempt 017 | Change |
|-------------------|-------:|------------:|-------:|
| `aggregationCountGroupBy` | `34.278` | `34.885` | `+1.8%` |
| `countStar` | `2.340` | `2.425` | `+3.6%` |
| `functionCalls` | `24.710` | `24.736` | `+0.1%` |
| `nodeMatchWithWhere` | `57.667` | `57.034` | `-1.1%` |
| `regexFilter` | `23.387` | `23.885` | `+2.1%` |
| `returnDistinct` | `101.791` | `103.822` | `+2.0%` |
| `simpleNodeMatch` | `20.256` | `19.594` | `-3.3%` |
| `singleHopRelationship` | `29.230` | `29.582` | `+1.2%` |
| `variableLengthPath` | `26.138` | `25.583` | `-2.1%` |
| `withPipeline` | `76.788` | `76.558` | `-0.3%` |

Tests verify node, relationship, UNION, cross-graph, reset, and metadata budget
semantics; HTTP tests verify 429 work rejection, immediate concurrent rejection,
permit release, and recovery. `:cypher:check` and `:explore:check` pass. Explicit
application line coverage is `98.108%` for Cypher and `98.0857%` for Explore.

**Conclusion:** superseded by Attempt 018. Review found uncharged variable-length
path traversal and storage-internal string scans, fanout could exceed or reject
before the request-level budget, and the changed cross-graph constructor removed
the released JVM one-argument descriptor. The default non-budgeted benchmark
evidence remains valid, but it does not measure the HTTP budget-enabled path.

### 2026-08-28 - Attempt 018: Complete request-level work accounting

**Review findings reproduced:** a two-unit budget completed a four-hop variable
path because `PathFinder` did not receive the tracker. Mapped string misses and
index construction inspected hundreds of values while charging only returned
matches. Fanout created one tracker per graph, so a one-unit request could read
two one-node graphs, while fixed shares also rejected a first graph needing six
of a ten-unit request. `javap` confirmed that the released
`CrossGraphCypherExecutor(List)` constructor was absent.

A valid integer `LIMIT` above `Int.MAX_VALUE` was also narrowed with `toInt()`.
That wrapped `2147483648` to a negative value, causing the label-histogram fast
path to return an empty result and preventing the HTTP row cap from replacing
the oversized literal.

The first path-budget fix still copied each state's complete node and edge lists
and collected all paths before the caller could apply `LIMIT`. A long explicit
`*..N` chain therefore retained O(N^2) path references even though traversal
candidates were counted.

**Retained design:** `CypherExecutionContext` owns the mutable tracker for one
HTTP request. Single-graph, cross-graph, UNION, and fanout execution all use that
same context; the existing `CypherExecutor(graph, budget)` API still creates a
fresh tracker per `execute` call. Fanout no longer divides the budget and stops
opening graphs once the global row limit is full.

`PathFinder` now stores one parent link per BFS state and exposes an internal
lazy sequence. The pattern pipeline stays eager for ordinary unbounded queries
but streams relationship patterns when a safe early `LIMIT` is available, so
the limit stops sequence consumption without discarding a later branch that can
complete a longer pattern. Source-node reads, every edge candidate before type
filtering, and every target-node read are charged; when a relationship variable
requires a concrete path, its full node-and-edge materialization cost is charged
before allocating the path containers. Mapped string
lookup implements a new optional `WorkAwareStringPropertyLookup` without
changing the existing `StringPropertyLookup` ABI. It reports raw node scans,
first index construction,
unique-string/posting inspection, and indexed node-ID scans. Budgeted execution
falls back to a tracked generic node scan for graph implementations that only
support the legacy lookup. A custom tracking sequence charges before reading
the next candidate and avoids the allocation and dispatch cost of `onEach`.

Single-hop traversal uses untyped edge sequences while a tracker is active, so
every edge is charged before relationship-type filtering; unbudgeted execution
retains the graph's typed overload. Fast and generic single-hop paths also charge
the direct target-node load. Direct `elementId` seeks charge their node load in
both single-graph and qualified execution. Nested execution saves and restores
the previous thread-local tracker instead of clearing the outer request state.

LIMIT evaluation now saturates out-of-range integer values at the JVM `Int`
bounds. A large positive library LIMIT therefore preserves all available rows,
while `execute(query, maxRows)` safely replaces it with the server row cap.

The explicit `CrossGraphCypherExecutor(List)` and `QueryPipeline(List)`
constructors are restored, as is
`MappedStringPropertyIndex.matchingNodeIds(StringMatchMode, String)`. JVM
reflection regressions resolve and invoke those exact descriptors. Other
tests prove variable-path rejection, mapped miss/build/existing-index charging,
one-match success without double charging, fanout total-budget enforcement, and
no fixed-share false rejection. They also cover a label histogram and a
server-capped query with `LIMIT 2147483648`, path-materialization rejection, a
1,000-hop graph queried with `*..100000 LIMIT 1` that stops after the first
outgoing expansion, a multi-stage pattern whose first branch is a dead end,
fast/generic target-node reads, 100 rejected relationship candidates before a
typed match, reentrant execution, and unqualified/qualified `elementId` UNION
seeks.
The full
`./gradlew check -S --no-daemon` gate, including all three large-corpus
end-to-end tests, passes. Application line
coverage is `98.2569%` for Core, `98.1846%` for Cypher, `98.0213%` for WebGraph,
and `98.1046%` for Explore.

**Budget-enabled executor cost used by HTTP:** `BudgetedCypherBenchmark`
isolates successful unbudgeted and budgeted executor calls against the same 500
two-hop chains. It does not include Jetty or network time. This is separate from
`CypherBenchmark`, which remains the base/PR regression gate for the default
library API.

```shell
./gradlew :cypher:jmhJar --no-daemon
for pair in NodeScan Relationship VariableLengthPath; do
  java -jar frontend/jvm/cypher/build/libs/cypher-1.0.0-SNAPSHOT-jmh.jar \
    "BudgetedCypherBenchmark.(budgeted${pair}|unbudgeted${pair})$" \
    -wi 3 -i 5 -w 1s -r 1s -f 5 -foe true
done
```

Apple M3 Max, 64 GiB RAM, macOS arm64, OpenJDK 17.0.18, JMH 1.37, one
benchmark thread, five forks, and 25 measurement iterations per benchmark.
Values and 99.9% confidence errors are `us/op`.

| Successful query | Unbudgeted | Budgeted | Budget-check cost |
|------------------|-----------:|---------:|------------------:|
| 500-node scan | `48.613 +/- 0.240` | `49.312 +/- 0.666` | `+1.4%` |
| 500 single-hop relationships | `148.846 +/- 0.731` | `157.375 +/- 4.496` | `+5.7%` |
| 500 materialized two-hop paths | `231.380 +/- 2.436` | `233.829 +/- 4.377` | `+1.1%` |

The budget check has a measurable cost; this is not described as a free change.
The relationship result is the highest at 5.7%, and its 99.9% confidence
interval does not overlap the unbudgeted result. Its unbudgeted path now relies
on the graph's typed traversal without applying a duplicate relationship-type
filter. The budgeted path still reads the untyped edge sequence so it can charge
every rejected candidate before filtering; the benchmark includes source-node,
edge-candidate, and target-node accounting. The variable-path query binds and
returns its relationship variable, so that row also covers concrete path
materialization and its budget charge.

**Corrected Android rejection evidence:** the benchmark setup now asserts the
harness identity for Maven fixture `org.robolectric:android-all:14-robolectric-10818077`,
which persists exactly 5,938,826 nodes. The exact command from Attempt 017 on
the final implementation, with its declared `-Xmx16g` fork, measured
`116.334 ms/op`, `363,221,955 B/op`, and `gc.count ~= 0` over three invocations.
The independent review run measured lower allocation and one or two collections,
so allocation and GC count are explicitly environment-sensitive observations,
not a no-GC guarantee. The invariant is that every invocation rejects at the
250,000-unit boundary before scanning the complete corpus.

**Conclusion:** retained. All known graph traversal and mapped string lookup
paths now consume the same request counter, fanout enforces exactly one global
budget, and the released JVM constructor remains linkable. The safety bound is
complete for the reviewed paths, including path materialization rather than only
candidate reads, while the measured successful-query cost is reported instead
of being hidden behind unbudgeted benchmark results.

## PR verification summary

**Environment:** Apple M3 Max, 64 GiB RAM, macOS 14.3 arm64, OpenJDK
17.0.18, JMH 1.37, one benchmark thread, one fork. Baseline and branch runs
used the same machine and dependency caches.

### Method-level Cypher regression

```shell
./gradlew :cypher:jmh \
  -Pjmh.filter='io.johnsonlee.graphite.cypher.CypherBenchmark.*' \
  --no-daemon
```

| `CypherBenchmark` | `main` | Branch | Change |
|-------------------|-------:|-------:|-------:|
| `aggregationCountGroupBy` | `34.390 us/op` | `36.163 us/op` | `+5.2%` |
| `countStar` | `2.257 us/op` | `2.447 us/op` | `+8.4%` |
| `functionCalls` | `24.502 us/op` | `24.137 us/op` | `-1.5%` |
| `nodeMatchWithWhere` | `57.823 us/op` | `57.595 us/op` | `-0.4%` |
| `regexFilter` | `24.107 us/op` | `23.643 us/op` | `-1.9%` |
| `returnDistinct` | `102.087 us/op` | `96.102 us/op` | `-5.9%` |
| `simpleNodeMatch` | `19.335 us/op` | `19.243 us/op` | `-0.5%` |
| `singleHopRelationship` | `30.458 us/op` | `29.534 us/op` | `-3.0%` |
| `variableLengthPath` | `26.878 us/op` | `25.733 us/op` | `-4.3%` |
| `withPipeline` | `84.302 us/op` | `76.995 us/op` | `-8.7%` |

The one-fork table's slower rows are `aggregationCountGroupBy` (`+5.2%`) and
`countStar` (`+8.4%`), both below the workflow's configured 15% regression
threshold. These are local measurements, separate from the same-runner CI
artifact. A
focused five-fork base/head confirmation measured aggregation at
`34.605 +/- 0.526` versus `35.523 +/- 0.569 us/op` (`+2.7%`) and count at
`2.344 +/- 0.017` versus `2.363 +/- 0.084 us/op` (`+0.8%`); both confidence
interval pairs overlap. The separate budget-enabled comparison above reports
the production-path cost.

### Android mapped graph regression

```shell
./gradlew :webgraph:jmh \
  -Pjmh.filter='AndroidQueryBenchmark.mapped_.*' \
  --no-daemon
```

This uses the 5.9-million-node Android graph. These limited and metadata-backed
queries are secondary regression guards, not the CPU pressure benchmark.
Values are `ms/op`.

| `AndroidQueryBenchmark` | `main` | Branch |
|-------------------------|-------:|-------:|
| `mapped_countStar` | `0.003` | `0.002` |
| `mapped_intConstantFilter` | `0.172` | `0.182` |
| `mapped_returnDistinct` | `0.171` | `0.209` |
| `mapped_simpleNodeMatch` | `0.070` | `0.087` |
| `mapped_singleHopRelationship` | `0.651` | `0.653` |

The branch and main confidence intervals overlap for every row. The wide
intervals also show why these sub-millisecond limited queries are not used as
the primary pressure result.

### End-to-end regression

```shell
./gradlew :webgraph:jmh \
  -Pjmh.filter='GraphEndToEndBenchmark.android_build_save_load_query$' \
  --no-daemon
```

`GraphEndToEndBenchmark` covers Android JAR analysis, graph build, save, mapped
load, and Cypher count query. The single-shot result was `30,182.415 ms/op` on
`main` and `24,165.015 ms/op` on the final branch. This benchmark is intentionally
coarse and noisy, but it shows no end-to-end regression. The optimization does
not change graph building or the persisted format.

### Tests and lint

The CI-equivalent gate passes:

```shell
./gradlew check -S --no-daemon
```

This covers every module's tests, baseline-aware detekt task, and Kover
verification. Direct `detektMain` currently fails on both `main` and this branch
with the same pre-existing totals: 17 Cypher findings and 11 WebGraph findings;
that task does not apply the repository baselines used by `check`. No new
finding remains in a changed code path. New behavior tests cover the exact
six-property broad-discovery query, cross-graph provenance merging, dynamic annotation
properties, generic fallback, and streaming `DISTINCT ... LIMIT` execution.

The first PR workflow run exposed coverage below the repository's separate 98%
per-module threshold even though `check` passed locally before coverage was
printed. Follow-up behavior tests cover unlabeled element-ID seeks, empty direct
string-filter results, every supported mapped raw string field, mapped metadata
access, ABI fallback, predicate admission bounds, and admission reset after
cache clearing or LRU eviction. Final application line coverage is `98.2569%`
for Core, `98.1846%` for Cypher, `98.0213%` for WebGraph, and `98.1046%` for
Explore; the complete CI-equivalent `check` gate passes after these tests.

### 2026-09-13 - Attempt 019: Baseline the reported slow query shapes on current main

**Hypothesis:** untyped constant search, dynamic property search, wrapped caller-class
search, and filtered DATAFLOW expansion bypass the existing selective access paths.
Measure identical queries on actual persisted graphs before accepting an optimization.

**Baseline:** `144d98efa2bcb1f183d4f962b833c234d839d2a9` (latest remote main when
requested). The earlier `96522d96` diagnostic runs are superseded. Candidate for this
attempt is this harness-only commit; no production optimization is included.

**Fixture and protocol:** the pinned Android corpus has 5,938,826 nodes and is loaded
from `/tmp/graphite-cpu-vanished-diagnostic.5_7ygubx/fixtures-complete/android`.
The same directory contains the pinned Tika, Hive, and Kotlin compiler graphs for the
`corpus=all` matrix. Local environment: Apple M3 Max, 64 GiB RAM, OpenJDK 17.0.18;
query processes use `-Xmx8g -XX:ActiveProcessorCount=4`. `SlowQueryShapesBenchmark`
fixes the query text, LIMIT, projections, and exact ordered result digest. It includes
nonempty/absent cases, source/target DATAFLOW filtering, cold mappings and warmed
queries. Setup, result validation, and digest serialization are outside the timed
method. COLD means query-index state, not cold OS pages.

```shell
./gradlew :webgraph:jmhJar :webgraph:detekt --max-workers=2
java -Xmx8g -XX:ActiveProcessorCount=4 \
  -Dandroid.graph.path=/tmp/graphite-cpu-vanished-diagnostic.5_7ygubx/fixtures-complete/android \
  -cp frontend/jvm/webgraph/build/libs/webgraph-1.0.0-SNAPSHOT-jmh.jar \
  io.johnsonlee.graphite.webgraph.SlowQueryShapesCorrectness android valueHit
```

**Correctness evidence:** baseline build and lint passed. Nine query cases each passed
both cold and warm executions (18 observations). `valueHit` returns one row,
`wrappedCallerHit` 50, `dataflowSourceHit` five, and `dataflowTargetHit` 50. Missing-term
queries return no rows. Full ordered digests, exact commands, and fixture SHA-256
manifest are retained locally in `/tmp/graphite-slow-shapes-evidence/base-144d98ef/`.

The tenth case, `dynamicHit`, exposed a functional defect: `n[k]` accepts only numeric
subscripts on main, so the dynamic search misses a keyword that `n.value` finds.
Do not relax that oracle to accept zero rows. Any performance comparison for the
repaired dynamic query must identify a semantically correct reference, separately
from unmodified main. This is not a successful speedup observation.

**Performance/resource evidence:** the diagnostic runner records per-query wall and
process CPU time, but these first single runs are not acceptance evidence. Formal
paired latency/allocation measurements and existing method/end-to-end regression
checks remain pending. No speedup, memory reduction, or non-regression is claimed.

**Conclusion:** keep the real-data harness and strict result checks. All four requested
shapes, including both DATAFLOW endpoints, remain in scope for the 10x objective.

### 2026-09-13 - Attempt 020: Repair the dynamic-property correctness baseline

**Hypothesis:** the dynamic search's empty result is caused by treating every
subscript as a numeric list/string index. A string subscript must resolve the same
property as a static property expression before an optimized search can be evaluated.

**Base/candidate:** main `144d98efa2bcb1f183d4f962b833c234d839d2a9`; candidate is this
correctness-fix commit. `ExpressionEvaluator` evaluates both operands once, dispatches
string keys through existing property resolution, and retains numeric indexing,
negative indices, out-of-range nulls, and null/invalid-key behavior.

**Correctness:** the focused Cypher run passed all 28 tests, including six new dynamic
property tests for node fields, numeric values converted to strings, qualified graph
identity, Method metadata, maps, and unchanged list/string indexing. Cypher detekt
passed. Command: `./gradlew :cypher:test --tests '*ToStringLookupTest' --tests
'*ValueStringLookupTest' --tests '*SourcePredicatePushdownTest' --tests
'*DynamicPropertyAccessTest' :cypher:detekt :webgraph:jmhJar --max-workers=2`.
The broader focused run contains separately uncommitted optimization experiments;
this commit includes only the subscript fix and its own tests.

**Performance/resources:** no optimization claim. Real Android fixture and environment
are unchanged from Attempt 019. A separate main-plus-this-fix reference build will
measure correct dynamic searches; unmodified main still supplies the baseline for
all other shapes. Latency, CPU, allocation, and full regression evidence remain pending.

**Conclusion:** keep the functional repair. It is a prerequisite for valid dynamic
search comparison, not evidence of progress toward a 10x speedup by itself.

### 2026-09-13 - Attempt 021: Route polymorphic value strings through typed lookup

**Hypothesis:** string constants already have raw persisted lookup support; untyped
`value` predicates should use it, while also retaining string-valued enum, resource,
and annotation attributes. Backends without canonical lookup ordering retain their
original scan for these polymorphic predicates.

**Base/candidate:** main `144d98efa2bcb1f183d4f962b833c234d839d2a9`; candidate is this
experiment commit. The paired measurement snapshot also contains the independent
wrapper and source-expansion attempts recorded below. Its exact patch and frozen JAR
identities are in `/tmp/graphite-slow-shapes-evidence/paired-first/manifest.json`.

**Evidence:** same real Android fixture and JVM protocol as Attempt 019, three alternating
main/candidate pairs, one JMH fork per pair, zero warmup iterations, one measurement,
COLD and WARM mappings. Across all eight non-dynamic cases, 96 ordered digests and
row counts agree. Median valueHit acceleration is 26.0x COLD / 60.0x WARM; valueMiss
27.4x / 76.2x. First diagnostic CPU reductions are 16–17x COLD and 40–43x WARM.
The raw JMH GC profiler observations are whole-trial allocation (including setup/primer),
not isolated query allocations; see `paired-first/summary.md` and the six raw JSON files.

Focused value tests verify resource/enum strings, storage access, encounter order,
numeric equality, numeric toString, and nulls. The second snapshot adds annotation
coverage; the full Cypher test task and detekt passed. Full repository, real-corpus
regression, and final combined-head benchmarks are still pending.

**Conclusion:** keep; value cases exceed 10x on this fixture. This does not prove the
remaining shapes or the complete no-regression requirement.

### 2026-09-13 - Attempt 022: Preserve toString while reusing string-field lookup

**Hypothesis:** CallSite caller/callee class/name values are already strings, so the
wrapper can reuse their direct lookup. Annotation attributes with the same names may
be numbers or lists: retain explicit coercion, bypass string-only lookup/aggregation
for those attributes, and preserve canonical mixed-node order.

**Base/candidate:** main `144d98ef`; candidate is this experiment commit. Measurement
identities, real Android fixture, JVM protocol, and combined-snapshot qualification
are the same as Attempt 021. Three-pair medians: wrappedCallerHit 26.6x COLD / 86.5x
WARM; wrappedCallerMiss 7.18x / 20.7x. Exact ordered result parity passed in all pairs.
Diagnostic CPU improvement for the missing case is only about 4.5–4.9x, so wall-time
speedup must not be misrepresented as CPU speedup.

**Correctness/resources:** seven wrapper tests and five annotation regressions cover
native/numeric/list values, nulls, parameters, distinct/order/skip, overlapping graph IDs,
canonical order, unknown annotation counts, and unsupported AST fallback. Full Cypher
tests and detekt passed in the second snapshot. Whole-trial GC evidence is retained
under `paired-first/`; isolated query allocation and final broader regressions remain
unproven. The annotation corrections do not change the annotation-free Android fixture.

**Conclusion:** keep the semantic repair and fast path. The COLD missing-term case has
not reached 10x and remains an explicit shortfall.

### 2026-09-13 - Attempt 023: Filter and select sources before single-hop expansion

**Hypothesis:** pure source-only conjuncts can reject a seed before adjacency access.
When storage exposes canonical candidate ordering, reuse typed lookup without applying
the result LIMIT to seeds: early candidates can have no surviving relationships.
Retain the full original WHERE and normal edge/provenance binding.

**Base/candidate:** main `144d98ef`; candidate is this experiment commit, depending on
the preceding typed-value support. Frozen first measurement snapshot and real-data/JVM
protocol are recorded in Attempt 021. Three-pair medians for sourceHit are 80.1x COLD /
247.6x WARM; sourceMiss 92.4x / 268.2x. Exact five-row hit results, absent results,
ordering, and provenance match main in every observation. Diagnostic CPU reductions
are about 44–47x COLD and 71–128x WARM. Whole-trial allocations are in the frozen report.

**Correctness:** source-access tests prove rejected adjacency is not visited, ordered
lookup does not scan all nodes or truncate dead seeds, and fallback preserves mixed OR,
right-only conditions, inline-property errors, volatility, non-Boolean NOT errors,
work budgets, LIMIT/SKIP/DISTINCT/order, and graph identity. Full Cypher tests and lint
passed in the second snapshot. Other repository and final-head regression gates remain
pending.

**Conclusion:** keep. Source-filtered cases exceed 10x on this real fixture; this does
not improve target-only predicates, which remain a separate experiment.

### 2026-09-13 - Attempt 024: Reject eager target-existence preflight

**Hypothesis:** a necessary target string predicate can prove a graph has no matching
relationship, eliminating all source and edge work without initializing a reverse graph.
Probe for one target, then retain ordinary traversal if any candidate exists.

**Base/candidate:** main `144d98ef` versus the frozen second snapshot at
`/tmp/graphite-slow-shapes-evidence/second/`; candidate JAR SHA-256 is
`4ba17379a02be9e1681119c1369dea2f5bc491cfe4fd9913c47d184cfd81a33c`.
Same real Android fixture/JVM settings as Attempt 019. Exact corresponding results
match, but the historical target-hit digest differs between the first and second
batches. Do not pool them; sidecar state was not fully frozen in the first protocol.
The core six graph files rehash identically; a persisted CallSite index was generated.

**Evidence:** the diagnostic targetMiss improves about 19.17x COLD / 61.09x WARM.
TargetHit regresses from 220 to 280 ms COLD and 108 to 153 ms WARM (27% / 41%).
Process CPU rises 36% / 86% on that hit. Full Cypher tests and detekt pass; result
correctness alone is insufficient. This single paired diagnostic is sufficient to
reject the eager hypothesis, not to accept latency or resource guarantees.

**Conclusion:** reject the eager production change; this commit retains only the record.
A baseline source-access probe shows the hit fills LIMIT 50 inside the first source,
which has 80,960 outgoing edges. A later attempt will defer preflight until the normal
stream actually requests a second source. The probe source and output are retained in
`/tmp/graphite-target-prefix-probe/`. Candidate regressions must be removed, not hidden
by aggregate speedups elsewhere.

### 2026-09-13 - Attempt 025: Compile exact dynamic-property ANY predicates

**Hypothesis:** eliminate per-property binding copies, function argument lists, repeated
AST evaluation, and per-node static property maps for the exact ANY/keys/toString/
CONTAINS shape. Retain eager property access, three-valued results, cancellation,
annotation key/accessor differences, parameter shadowing, and unsupported-shape fallback.
The per-evaluator plan cache is bounded to 256 entries; static key caches are bounded by
the sealed node schema, and dynamic annotations do not use the static cache.

**Base/candidate:** the semantic reference is main `144d98ef` plus only Attempt 020's
string-subscript repair; its exact patch identity is in
`/tmp/graphite-slow-shapes-evidence/dynamic-reference-144d98ef/`. Unmodified main cannot
correctly execute dynamicHit. Candidate is this experiment commit; the measured second
snapshot is frozen under `evidence/second/` as recorded in Attempt 024.

**Evidence:** real Android hit and miss queries retain exact results and improve about
2.0–2.16x, including a one-row hit. Hit is 10.949 to 5.453 seconds COLD, 11.149 to
5.160 seconds WARM. Process CPU observations are in the same report; query allocation
and broad non-regression are not yet established. Full Cypher tests and detekt pass,
including compiled-versus-general equivalence, all node kinds, dynamic annotations,
method/graph metadata keys, literal/parameter terms, cache eviction, and eager errors.

**Conclusion:** keep as an intermediate implementation. It is explicitly short of 10x;
loading every node remains a likely bottleneck and requires a separate storage experiment.


### 2026-09-13 - Attempt 026: Isolate persisted fixture state between query runs

**Hypothesis:** measurements that open the shared fixture directly can inherit a
call-site index written by an earlier graph close. Exact results matched within each
paired batch, but historical batches produced different ordered target-prefix digests
with the same main JAR. The cause of that ordering difference is not established;
those batches must not be pooled.

**Base/candidate:** main remains `144d98efa2bcb1f183d4f962b833c234d839d2a9`.
Install this identical harness in main, the dynamic-property semantic reference, and
candidate builds. Each workload copies the real Android/Tika/Hive/Kotlin persisted
fixture to a private directory, excludes `graph.callsite-string-index`, and opens only
that copy. COLD starts with no persisted call-site index; WARM primes the same private
mapping. This is protocol `private-copy-no-callsite-index-v2`.

**Evidence:** all 64 immutable fixture files are fingerprinted in
`/tmp/graphite-slow-shapes-evidence/fixture-protocol-v2/fixtures.json`; shared sizes and
mtimes, including the excluded sidecar, are recorded separately. Main and semantic
reference JMH builds pass with the identical revised harness. A failed-constructor
check verifies temporary-directory cleanup. The verifier also checks source hashes,
shared-file state, and removal of every logged private copy after a run. Query text,
ordered result digest, and timed execute boundaries are unchanged. No speedup is
claimed by this protocol change. Query CPU is measured around execute; first-trial
JMH GC statistics include setup, priming, and cleanup and are not query-only allocation.

**Conclusion:** keep the isolated protocol and repeat paired measurements before any
final performance claim. Earlier records remain historical diagnostics, not pooled
samples for the final comparison.


### 2026-09-13 - Attempt 027: Preserve heterogeneous aggregate and DISTINCT semantics

**Hypothesis:** new value and wrapped-field candidates can expose heterogeneous
Annotation values to pre-existing string-only aggregate/projection shortcuts. Keep
candidate selection, but decline those shortcuts when they cannot preserve Cypher
numeric equality, null counts, or arbitrary annotation values.

**Base/candidate:** current main remains `144d98ef`; this is a correctness follow-up
to Attempts 021–022, applied to the isolated V2 candidate before fresh timing.
Property-count storage aggregation admits `value` only for StringConstant; Annotation
property aggregation admits only declared nonnull string class/name. Possible
Annotation DISTINCT projections use the normalized streaming path and retain merged
graph provenance. A conjunction chooses a supported candidate property and leaves an
unsupported custom property to residual evaluation, or falls back if neither is supported.

**Evidence:** full Core and Cypher tests, focused mapped candidate correctness tests,
three module detekt gates, and the JMH build pass in
`/tmp/graphite-slow-shapes-v2-tests.log`. New regressions cover missing/numeric values,
count and count-distinct, both conjunction orders, Int/Long and nested-list equality,
SKIP/LIMIT, and cross-graph provenance. This commit claims semantic preservation;
separate isolated real-data timing is pending and no synthetic performance evidence
is used.

**Conclusion:** keep. A string candidate cannot justify string-only aggregation or
raw JVM equality over a heterogeneous projected property.


### 2026-09-13 - Attempt 028: Prefilter dynamic properties using raw string references

**Hypothesis:** avoid decoding every node for ANY/keys/toString/CONTAINS. Select a
necessary ASCII identifier fragment and inspect raw string references in supported
persisted node records. Preserve source order and fully evaluate the original predicate
on every survivor. Numeric/generated-token-only needles, external graph metadata hits,
unknown schemas, enums, resource values, and dynamic annotations retain safe fallbacks.
The matcher is query-local and bounded; no new persisted index is introduced.

**Base/candidate:** semantic reference is main `144d98ef` plus only the string-subscript
repair. Frozen V2 candidate JAR SHA-256 is
`760e4cfa924a10f8a22b19bdb268650544676212f3501a290c395280e83f2c18`.
Exact source files, manifest, protocol, commands, and environment are in
`/tmp/graphite-slow-shapes-evidence/third-isolated/`. This snapshot also includes the
independent deferred target probe, which is not entered by these node queries.

**Evidence:** one isolated real Android paired diagnostic (5,938,826 nodes) preserves
all dynamic hit/miss ordered rows and digests. Hit improves 11,109 to 1,276 ms COLD
(8.70x), 10,846 to 1,129 ms WARM (9.61x). Miss improves 11,031 to 1,060 ms COLD
(10.41x), 10,953 to 928 ms WARM (11.80x). Query-window aggregate process CPU improves
6.04x/8.18x for hit and 10.11x/11.58x for miss. No query-allocation claim is available.
All shared fixture hashes/mtimes remain unchanged and all private copies are removed.
Core 440 tests, Cypher 1,294 tests, six mapped-candidate tests, and three module lint
gates pass. Synthetic fixtures verify candidate supersets, residual semantics, binary
field layouts, encounter order, fallback, work accounting, and cancellation only.

A separate JFR diagnostic attributes 36 of 64 execution samples to raw prefiltering,
18 to surviving-node materialization, and four to ANY evaluation. String decompression
is the largest sampled raw leaf; these sparse samples are diagnostic, not percentages
of wall latency or precise candidate counts.

**Conclusion:** keep as an intermediate optimization. Dynamic hits remain below 10x;
further work should reduce repeated string decoding and false-positive materialization.
Final repeated paired measurements and broad regression gates remain outstanding.


### 2026-09-13 - Attempt 029: Defer target absence detection until a second source is needed

**Hypothesis:** the eager target probe rejected in Attempt 024 delays a high-degree
first source that can satisfy LIMIT immediately. Stream that source normally and only
probe target existence when another source is requested. A provably absent necessary
string target permits skipping the remaining relationship expansion. Retain full WHERE,
source order, lazy later graphs, and fallback for unsafe expressions/patterns/capabilities.

**Base/candidate:** main `144d98ef` versus the frozen isolated V2 snapshot documented
in Attempt 028. Real Android fixture and commands are in
`/tmp/graphite-slow-shapes-evidence/third-isolated/`.

**Evidence:** target miss improves 9,585 to 713 ms COLD (13.44x) and 9,242 to 292 ms
WARM (31.60x), with exact ordered results and CPU speedups of 6.85x/8.08x. Dense
target hit is 227.68 to 228.58 ms COLD and 118.03 to 125.16 ms WARM: the previous
27–41% regression is removed, but a single pair's 6% warm difference needs repeated
validation. No allocation conclusion is available. Full Cypher tests and lint pass,
including first-source LIMIT, graph laziness, complete positive continuation, unsupported
and unsafe fallbacks, and work-budget/cancellation tests.

The extra probe is real charged work. On a tiny graph with two unconnected nodes it
can consume four units where ordinary traversal consumes two; an exactly two-unit
budget therefore fails with the probe. Tests explicitly preserve this accounting and
propagate the original budget/cancellation exceptions. This optimization does not claim
identical work counts or identical success boundaries at every artificial budget limit.

**Conclusion:** retain provisionally for repeated broad real-data regression validation.
Dense-hit latency and extra preflight work remain explicit checks; no timing or budget
exception is hidden or reclassified as a successful query.


### 2026-09-13 - Attempt 030: Keep wrapped string discovery on bounded raw scans

**Hypothesis:** the newly recognized toString caller/callee predicates inherit a cold
parallel lookup that captures a complete index. Request the existing bounded raw scan
only when every direct string predicate is coerced. Leave plain and mixed predicates'
storage policy unchanged, and preserve the Annotation conversion fallback.

**Base/candidate:** main `144d98ef`, identical V2 harness, real Android persisted graph.
Frozen build-clone sources, full candidate JAR SHA, commands and environment are in
`/tmp/graphite-slow-shapes-evidence/raw-wrapper/`. This experiment predates the separate
two-fragment dynamic-property change; root and build clone were deliberately frozen
independently while that other change was developed.

**Evidence:** all eight observations preserve ordered rows/digests. Wrapped hit is
186.3 ms COLD (19.53x main) and 142.4 ms WARM (23.98x main). Wrapped miss is 190.5 ms
COLD (18.98x) and 79.5 ms WARM (42.27x). Query-window process CPU improves roughly
12–22x; no query-allocation measurement is claimed. Source files remain immutable and
all private snapshots are removed. Full Cypher tests and lint pass, including explicit
raw-consumer selection, ordinary/mixed policy parity, Annotation values/order, and
charged work.

**Tradeoff:** warm hit is slower than the earlier experimental retained-index path
(roughly 40 ms versus 142 ms), because this query no longer builds that index first.
Both remain much faster than the actual main baseline, which does not recognize the
wrapped predicate. This experiment favors bounded discovery cost and removes the
cold-miss shortfall without changing the existing plain-string query policy.

**Conclusion:** keep for repeated comparisons against main and broad regression gates.
Do not claim that every intermediate experimental score improved; the indexed warm-hit
tradeoff is explicit.


### 2026-09-13 - Attempt 031: Intersect two necessary dynamic-property fragments

**Hypothesis:** the single longest fragment admits nodes containing permission-related
method metadata even when their property text cannot contain the complete needle.
Intersect up to two distinct longest eligible fragments, retaining stable ties and
bounded selection state. Fragments may occur in different stored signature components;
the complete ANY predicate remains authoritative. Legacy capability implementations
can safely use only the first fragment and return a wider candidate superset.

**Base/candidate:** main `144d98ef` plus the subscript correctness repair, identical V2
harness and real Android fixture. Exact candidate JAR/source identities and commands
are in `/tmp/graphite-slow-shapes-evidence/dual-fragment/`.

**Evidence:** one isolated pair preserves all eight dynamic observations. Hit improves
10,895 to 1,044 ms COLD (10.43x) and 10,663 to 944 ms WARM (11.30x); miss improves
10.63x/11.28x. Query-window aggregate CPU improves 10.05–11.10x. All source hashes
and mtimes remain unchanged and all four private snapshots are removed. No allocation
claim is available. Core/Cypher tests, nine focused mapped tests, all three lint gates,
and JMH build pass in `/tmp/graphite-slow-shapes-dual-fragment-tests.log`. Tests verify
split signature components, stronger candidate filtering, residual false positives,
fallback kinds, order, legacy capability behavior, and the two-fragment bound.

**Conclusion:** keep. The cold 4–6% margin above 10x is narrow, so repeated formal
measurements are still required. String decompression remains an evidence-backed target
for a separate bounded-cache experiment; no change to query truth or result order is
needed to investigate it.


### 2026-09-13 - Attempt 032: Bound dense matcher state to avoid repeated decompression

**Hypothesis:** JFR identified front-coded string decompression as the largest raw-scan
cost. For dynamic-property dictionaries with at most 1,048,576 strings, use the existing
matcher byte-state mode so each string is decoded once per fragment. Larger dictionaries
retain the existing 64K collision cache. This changes no predicate, scan order, work
accounting, persisted file, or index lifecycle.

**Base/candidate:** main `144d98ef` plus the string-subscript repair, identical V2
harness and real Android fixture. `/tmp/graphite-slow-shapes-evidence/dense-cache/`
freezes the build-clone JAR/source identities and the exact diff versus Attempt 031;
only `MappedPropertyTextCandidates.kt` differs in this experiment.

**Evidence:** all eight dynamic observations match ordered rows/digests. Hit is 589 ms
COLD (18.49x semantic reference) and 501 ms WARM (21.78x); miss is 637 ms COLD
(17.15x) and 536 ms WARM (20.29x). Query-window CPU improves approximately 15–20x.
Attempt 031 hit was about 1,044/944 ms, so the separately measured cache change removes
much of the remaining decompression cost. All shared source hashes/mtimes remain
unchanged and all private snapshots are removed. Nine mapped correctness tests, WebGraph
lint, and JMH build pass in `/tmp/graphite-slow-shapes-dense-matcher-tests.log`.

The state-array payload is bounded to at most 1 MiB per fragment, 2 MiB for both,
plus array/object headers and the existing reusable decode buffers. Android's two
arrays total 1,065,574 bytes versus 655,360 bytes of previous key/state payload. This
is an explicit small transient-space tradeoff, not a measured heap/peak-memory claim;
query allocation and broader lifecycle evidence will be collected separately.

**Conclusion:** keep for final repeated paired comparisons and broad regression gates.
The dynamic-query speedup now has substantially more margin than the prior 10.4x cold
observation, while retained index policy and unrelated query paths remain unchanged.


### 2026-09-13 - Attempt 033: Measure allocation around the query execution window

**Hypothesis:** first-trial JMH GC profiling includes private fixture setup, priming,
and cleanup. Add a separate oracle counter around execute so query-window allocation
can be compared without mislabeling lifecycle allocation as query-only cost.

**Base/candidate:** the same revised harness is installed in main `144d98ef`, the
subscript-only semantic reference, and candidate. A fresh `git fetch origin main`
confirms the latest remote baseline remains full SHA
`144d98efa2bcb1f183d4f962b833c234d839d2a9`. Fixture isolation remains V2. This new
instrumented series will not be pooled with earlier harness measurements.

**Method:** Java 17's supported ThreadMXBean total-thread allocation counter is enabled
outside timing. Its difference brackets execute, while the existing wall and process-CPU
boundaries stay unchanged. The counter includes all Java/background threads active in
the query window; it measures allocated bytes, not retained heap or peak memory.
Unsupported, failed, or nonmonotonic counters emit -1 rather than fabricated zero.
JMH's primary execute method and query text are unchanged.

**Evidence:** local Java 17 API inspection confirms the counter interface. Identical
harness SHA-256 is `39008c47663e97278b8aafc21633acb576c504f265479d589e9b28ebc06bcd0a`;
sequential build logs and final frozen identities are recorded under
`/tmp/graphite-slow-shapes-evidence/final-build/`. This instrumentation change claims
no speedup; final paired latency, correctness, CPU, and allocation evidence follows
only after full checks.

**Conclusion:** keep explicit resource scope and unavailable-counter handling. Final
reports must continue distinguishing query-window allocated bytes, bounded cache payload,
and lifecycle/peak-memory observations.


### 2026-09-13 - Attempt 034: Preserve existing concrete-label value index admission

**Hypothesis:** adding value to typed candidate discovery unintentionally redirects an
already labeled StringConstant query from its established single-property lookup to
the disjunction capability. Preserve the original route for concrete value labels;
only polymorphic Node/Constant discovery needs the new merge of typed streams.

**Base/candidate:** latest main remains `144d98ef`. This is a compatibility correction
to Attempt 021; final candidate measurements must use the rebuilt corrected head.
The eight main-baseline target benchmark query shapes are untyped, so their intended
candidate selection is unchanged, but earlier candidate JARs are not the final artifact.

**Evidence:** full check exposed the existing
`MappedCypherBudgetTest.mapped existing string index charges internal candidate scans`:
two labeled queries admitted zero indexes instead of the established one. Restoring
single-property lookup preserves admission, cached late-match values, and internal
scan-budget failures. The unchanged three-test mapped budget suite, all Cypher tests,
and Cypher lint now pass in `/tmp/graphite-slow-shapes-typed-value-tests.log`.
This is a concrete regression found by the broad gate, not a changed test expectation.
No new performance speedup is claimed. Full checks and final comparisons remain pending.

**Conclusion:** keep the compatibility correction. An optimization of untyped discovery
must not silently change existing labeled-query index policy or work accounting.

### 2026-09-13 - Attempt 035: Keep source discovery lazy for dense DATAFLOW matches

**Hypothesis:** source pushdown must select raw serial storage explicitly. Its unlimited
seed count otherwise rejects the bounded parallel scan and admits an eager CallSite
index before yielding the first seed, even when that seed supplies all 50 output rows.

**Base/candidate:** main `144d98efa2bcb1f183d4f962b833c234d839d2a9` versus
`522a81f9` plus the raw-source policy correction and correctness tests. The frozen
candidate JAR SHA-256 is
`5cc950355a2a91024a3af468c3f57f54b362ff9b292ec1e0a6dc48ba4d89b940`;
exact source identities and patch are in
`/tmp/graphite-slow-shapes-evidence/dense-source-corrected/`.

**Fixture/method:** two diagnostic pairs in reversed revision order, each process
opening an independent private copy of the real persisted Android graph (5,938,826
nodes). Query: `MATCH (c:CallSiteNode)-[r:DATAFLOW]->(n) WHERE c.caller_class
CONTAINS 'android' RETURN c.id,n.id,type(r) LIMIT 50`. Cold means a fresh mapping,
not flushed operating-system pages. These observations are not pooled with final JMH.

| Observation | Main | Corrected candidate |
| --- | ---: | ---: |
| Cold wall, two runs | 133.41 / 131.02 ms | 70.34 / 69.02 ms |
| Warm wall, two runs | 36.96 / 36.83 ms | 9.20 / 8.89 ms |
| Cold process CPU, two runs | 359.97 / 358.69 ms | 133.96 / 131.31 ms |

The preceding candidate had regressed cold wall to 452.70 ms versus main 133.79 ms.
The correction removes that regression. All eight corrected observations have the
same ordered 50-row digest. Neither revision initializes or persists the CallSite
index; all four private copies were removed and shared fixture verification passed.
No measured allocation or peak-memory claim is made for this diagnostic probe.

**Verification:** the source-access test requires serial raw storage, unrestricted
seed discovery, and consumption/expansion of only the first seed when it supplies
the requested 50 rows. Full Cypher tests, lint, and coverage passed after this change;
Cypher line coverage is 98.004%. Full repository checks and final paired timings follow.

**Conclusion:** keep. The planner can push source predicates down while preserving
lazy output-limit behavior and avoiding eager index construction for dense matches.

### 2026-09-13 - Attempt 036: Final isolated acceptance against the updated main

**Hypothesis:** the retained changes satisfy the 10x target for the measured slow
cases without a material regression in existing mapped queries. Freeze the final
candidate and repeat complete comparisons, including resource scope and result order.

**Base/candidate:** main `144d98efa2bcb1f183d4f962b833c234d839d2a9`, candidate source
`b8fc966ee6614806babc79f21fbef625b5f0b0f3`. Dynamic queries use main plus only the
string-subscript correctness repair; incorrect empty main results are not a speedup
baseline. Candidate JAR SHA-256:
`5cc950355a2a91024a3af468c3f57f54b362ff9b292ec1e0a6dc48ba4d89b940`.
All three revisions use identical harness
`39008c47663e97278b8aafc21633acb576c504f265479d589e9b28ebc06bcd0a`.

**Fixture/method:** real persisted Android 14 graph, 5,938,826 nodes; independent
private copies omit the writable CallSite index. Java 17.0.18, M3 Max, 8 GiB heap,
four active processors. Three alternating pairs of fresh-JVM SingleShot measurements
yield 120 observations; 40 separate oracle observations measure query-window process
CPU and all-Java-thread allocation. Cold does not mean flushed OS pages. Exact commands,
inputs, identities, every paired latency, ordered digest, and scope qualifications are in
[the report](slow-query-shapes-optimization.md) and
[machine-readable evidence](slow-query-shapes-results.json).

| Slow cases | Cold wall speedup | Warm wall speedup |
| --- | ---: | ---: |
| value hit/miss | 25.08–27.53x | 61.07–81.00x |
| dynamic hit/miss, repaired reference | 18.18–18.50x | 20.79–21.10x |
| wrapped caller hit/miss | 23.28–25.17x | 26.93–67.19x |
| DATAFLOW source hit/miss | 82.76–89.71x | 136.92–272.59x |
| DATAFLOW target miss | 15.29x | 34.43x |

The already-fast target-hit guard improves from 260.10 to 236.55 ms cold and 157.93
to 127.92 ms warm; it is not a 10x claim. Exact full ordered results agree across all
160 observations. Main/semantic-reference query allocation for the four primary slow
cases is 7.1–41.8 GB versus candidate 2.1–43.6 MB, with CPU improvements 12.28–126.82x.
The additional target-miss case has CPU improvement 7.51x/9.14x and allocation
327.8/359.9 MB; fast target-hit CPU/allocation are effectively level. Allocation is
allocated bytes during the query window, not live heap or peak memory.

**Broader evidence:** existing AndroidQueryBenchmark and LargeCorpusQueryBenchmark
mapped simpleNodeMatch, intConstantFilter, countStar, singleHopRelationship and
returnDistinct on Android, Tika, Hive and Kotlin compiler: 20 cases, 120 scores,
three alternating pairs with two 500 ms warmups and three 500 ms measurements.
Median latency changes range from -5.8% to +5.2%; no case exceeds a 10% increase.
First-pair Android simpleNodeMatch +16.85% and Tika intConstantFilter +13.12% were
retained and examined; reversed pairs improve, and final medians are -1.0%/+5.2%.
There are small allocation increases: countStar +80 B/op (~5.1%), and Tika/Kotlin
simpleNodeMatch +3,280 B/op (~1.3–1.4%). These are reported, not called zero-cost.
All 260 private copies across both series were removed and shared input verification
passed. Existing broad methods do not assert result digests; correctness evidence is
separate. Synthetic CypherBenchmark timings are excluded by the real-fixture rule.

**Verification:** `./gradlew check koverLog --max-workers=2` passes: 2,498 regular
tests, seven memory-contract tests, and three independent real-corpus 4 GiB end-to-end
gates. Existing lint and coverage gates pass, including Cypher 98.004%. Frontend
ui-state tests pass. End-to-end gates pass their existing ceilings; they are not a
paired main/candidate end-to-end speedup claim. No PR or hosted benchmark-regression-gate
has been run, and local evidence does not substitute for that required PR check.

**Conclusion:** keep the frozen implementation. The measured slow cases exceed 10x,
ordered results agree, and the existing-query series shows no >10% median regression.
Unsupported/numeric search-text fallbacks and every possible query of the same shape
are outside this empirical 10x claim. Complete evidence is preserved rather than
pooling earlier prototypes or fixture protocols into the final result.

### 2026-09-13 - Attempt 037: Prune qualified identity candidates before node decoding

**Hypothesis:** qualifiedId is generated from the external graph namespace and local
node ID. Testing that exact string while iterating primitive IDs can reject nodes
without decoding their payload, preserving full residual predicates and encounter order.
Use the same candidate binding for LIMIT, no-LIMIT, ordering and initial aggregate paths.

**Base/candidate:** unmodified main `144d98efa2bcb1f183d4f962b833c234d839d2a9`,
re-fetched after implementation. Candidate is parent `7351f9696558e2341c90c246a2c1450a636ef105`
plus the source files frozen in `qualifiedIdExtension.artifacts` of
[the machine-readable evidence](slow-query-shapes-results.json). Candidate JAR SHA-256
`3f46433e7d4cd0279a39525001c4aa3dceb07aa4aff0da16ba6674b326e7b6f7`;
main JAR `59094b5cf634ca2f5dcbc1f1c0fae6794e6494ba7f0d77ee4f6162596846d5ce`.
Both use the twelve-case harness
`6b112a1bb6f12184fa27fa8b72f87f35a2071c2d354c8236f10e4e51662ca8fb`.
Previous four-family measurements retain their original source/harness identities.

**Fixture/method:** the same real persisted Android 14 graph (5,938,826 nodes), private
copies without a CallSite index, Java 17.0.18, M3 Max, 8 GiB heap and four active CPUs.
`SlowQueryShapesBenchmark.execute`, queryName `qualifiedIdHit,qualifiedIdMiss`,
`-f 1 -wi 0 -i 1 -prof gc`, COLD/WARM, three alternating revision pairs. Search
texts are `938826` (six hits, including the last persisted node) and `93882699`
(no hits). Cold does not flush OS pages. Separate correctness-oracle processes
measure query-window CPU and all-Java-thread allocated bytes; allocation is not peak heap.

| Case/state | Main wall | Candidate wall | Speedup | CPU speedup | Main/candidate query allocation |
| --- | ---: | ---: | ---: | ---: | ---: |
| Hit cold | 3,440.852 ms | 153.040 ms | 22.48x | 14.88x | 8,582.790 / 8.871 MB |
| Miss cold | 3,577.282 ms | 138.692 ms | 25.79x | 19.27x | 8,581.685 / 8.119 MB |
| Hit warm | 3,340.300 ms | 77.246 ms | 43.24x | 35.60x | 8,563.272 / 0.024 MB |
| Miss warm | 3,347.210 ms | 78.405 ms | 42.69x | 33.49x | 8,563.260 / 0.003 MB |

**Verification:** all 24 JMH and eight resource-oracle observations preserve exact
full ordered result digests; all 28 private copies were removed and shared input
hashes/mtimes remain unchanged. Ten Cypher tests verify namespaces, colon boundaries,
sparse/negative IDs, plain Annotation metadata, parameters, errors, budgets,
order/provenance, no-LIMIT/order/count/group paths, and safe fallback. Five mapped tests
verify ordered primitive traversal, one work charge per tested ID, lazy consumption,
interrupts, and zero rejected-node decoding using poisoned payloads with a decode control.
Full repository checks passed with the initial extension; complete Cypher tests,
lint, coverage and JMH compilation passed again after adding the general paths.
Combined current suite: 2,513 regular, seven memory-contract and three real-corpus tests.
Cypher coverage is 98.0033%, WebGraph 98.1051%. Independent code review found no blocker.

**Conclusion:** keep. The measured qualifiedId cases exceed 10x without loading
rejected nodes. Generated identity semantics apply only to qualified bindings;
plain graph properties and unsupported expressions retain normal evaluation.
Namespace-only matches retain the ordinary lazy scan. No-LIMIT/order/aggregate
paths have source-access correctness evidence, not separate latency claims.
The subsequent required-gate integration is recorded separately from this experiment.

### 2026-09-21 - Attempt 038: Stream `MATCH [WHERE] WITH` through the Rust scan pushdown

**Production evidence:** an agent's provider-distribution query over the whole
fleet timed out at the 60-second server maximum in cross-graph mode
(`all_graphs: true`, `mode: cross-graph`), while the same query fanned out over
six graphs completed:

```cypher
MATCH (n {type: "CallSiteNode"})
WHERE n.callee_class STARTS WITH "com.example.apigateway.services."
  AND NOT n.caller_class STARTS WITH "com.example.apigateway.services."
WITH n.graphId AS graphId,
     split(replace(n.callee_class, "com.example.apigateway.services.", ""), ".")[0] AS provider,
     count(*) AS calls
RETURN graphId, provider, calls
ORDER BY graphId ASC, calls DESC
LIMIT 160
```

**Root cause:** the Rust engine's fused shape (`FusedShape::detect` in
`backend/cypher/src/engine/pipeline.rs`) covered `MATCH [WHERE] RETURN ...`
only. With a `WITH` in its place the match ran through the generic matcher:
every call site of every graph decoded, the `WHERE` interpreted per node, and
every survivor kept as a row until the `WITH` grouped them. The cost was the
corpus size whatever the predicate matched, so the fleet-wide form could not
finish while the same query written with `RETURN` answered from the CallSite
string index in a fraction of the time.

**Design:** `FusedShape::detect_with` recognises the `MATCH [WHERE] WITH <items>
[WHERE]` prefix. `run_fused` is split so the `RETURN` shape and the `WITH`
prefix share `fused_rows`, the streaming scan pushdown, projection and
group-by. The `WITH`'s own `WHERE` and every clause after it stay with the
clause loop, so the rows it sees are the ones `project()` would have built
(order stashes, provenance and all) and no clause semantics change. A
row-preserving `WITH` under a literal `LIMIT` keeps the early bound
`compute_early_limit` already gave the generic match.

**Fixture/method:** sixteen copies of one 63K-node persisted graph (the SootUp
packages of `graphite.jar`) loaded as sixteen cross-graph sources, release
build, four CPUs, the reported query with a dense prefix (`sootup.core.`) and a
sparse one (`sootup.core.jimple.common.constant.`), second of two runs.

| Shape | Before | After | `RETURN` twin |
|-------|-------:|------:|--------------:|
| Reported query, dense prefix | `620-746 ms` | `100 ms` | `98 ms` |
| Reported query, sparse prefix | `580 ms` | `7.5 ms` | n/a |

**Verification:** `GRAPHITE_NO_FASTPATH=1` and the new path produce
byte-identical rows, columns and provenance on eight `WITH` shapes over the
sixteen-copy corpus. A fixture-gated test (`GRAPHITE_INDEX_FIXTURE`, the core
jar graph CI builds) runs ten `WITH` shapes as two cross-graph sources against
the generic pipeline, forced by an `UNWIND [1] AS one` between the match and
the `WITH`: grouped counts, a `LIMIT`-bounded row-preserving `WITH`, the
`WITH`'s own `WHERE`, `WITH DISTINCT`, `WITH ... ORDER BY ... LIMIT` on
pre-projection expressions, `WITH *`, group-less aggregates over `graphId`,
and an unknown label. Two parse-level tests pin what is and is not the prefix
shape. `cargo test --workspace` with the fixture, `cargo fmt --check` and the
Rust, unit-test and benchmark-regression workflows pass; `rust-latency` is
within noise on every fixture64 row.

**Conclusion:** keep. The `WITH` prefix now costs what the `RETURN` form
costs, proportional to what the predicate matches rather than to the corpus.
A grouped non-distinct `count` still keeps one placeholder value per matched
row until the group is finalised (pre-existing); a running counter is the
next step if fleet-scale counts show memory pressure.

### 2026-09-21 - Attempt 039: Answer schema-exploration shapes from the type index and edge labels

**Production evidence:** the label histogram an agent runs first against a fleet
timed out at the 60-second server maximum in cross-graph mode:

```cypher
MATCH (n) RETURN labels(n) AS labels, count(*) AS c ORDER BY c DESC LIMIT 40
```

`MATCH (n) RETURN count(*)` on the same fleet answers at once from the type index.

**Root cause:** the Rust engine's aggregate fast paths covered `count(*)`, a
grouped CallSite property and a distinct string property. Every other
schema-exploration shape ran through the streaming group-by: a row built per
node or per edge, `labels(n)` / `type(r)` / `keys(n)` evaluated on each, a
key encoded and a group looked up per row. Sixteen copies of a 63K-node graph
(one million nodes, one million edges) measured, cross-graph, release build,
four CPUs:

| Shape | Generic pipeline |
|-------|-----------------:|
| `labels(n), count(*)` / `DISTINCT labels(n)` | `0.9-1.1 s` |
| `n.graphId, count(*)` / `DISTINCT n.graphId` | `0.8-0.9 s` |
| `()-[r]->()` type histogram, `DISTINCT type(r)`, `count(r)` | `0.7-1.1 s` |
| `(a)-[r]->(b)` labels/type/labels histogram | `1.7-2.0 s` |
| `UNWIND keys(n) AS k RETURN k, count(*)` | `10-13.6 s` |

At a microsecond per node the fleet-scale forms cannot finish.

**Design:** `backend/cypher/src/engine/schema.rs` recognises the exact shape
`MATCH <single node | single directed hop> [UNWIND keys(n) AS k] RETURN
[DISTINCT] <items> [ORDER BY <output columns>] [LIMIT literal]`, with no
WHERE, no property maps, no path variable, and every item one of `labels(x)`,
`type(r)`, `x.graphId` (cross-graph mode), the unwound key, `count(*)` or
`count(<bound variable>)`. Everything else falls through to the pipeline, which
stays the single source of truth for semantics.

A node shape is one fact per (graph, type tag) weighted by the type's count;
`keys()` reads one decoded node per type, since a type's key set is fixed, and
decodes annotation nodes one by one because their values add keys. A hop shape
sweeps each graph's CSR label bytes into a flat 16 x 256 x 16 table, deciding
once per label byte whether it matches the relationship types and reading each
target's tag without decoding its record; graphs are swept in parallel, polling
cancellation on a thread-local counter rather than the executor's shared atomic
(which, bounced between cores once per node, cost more than the sweep), and
their facts absorbed in source order. Groups keep the (graph, node id,
position) of the node or edge that opened them, so the first-seen order, the
`ORDER BY` on output columns, the `LIMIT` and the cross-graph provenance are the
pipeline's.

**Measurements:** the same sixteen-copy corpus, second of two runs.

| Shape | Before | After |
|-------|-------:|------:|
| `labels(n), count(*) ... LIMIT 40` | `864 ms` | `0.2 ms` |
| `DISTINCT labels(n)` | `1,101 ms` | `0.1 ms` |
| `n.graphId, count(*)` | `844 ms` | `< 0.1 ms` |
| `()-[r]->() RETURN type(r), count(*)` | `1,030 ms` | `7 ms` |
| `()-[r]->() RETURN count(r)` | `744 ms` | `7 ms` |
| `(a)-[r]->(b) RETURN labels(a), type(r), labels(b), count(*)` | `1,791 ms` | `7 ms` |
| `UNWIND keys(n) AS k RETURN k, count(*) ... LIMIT 50` | `10,069 ms` | `40 ms` |
| `UNWIND keys(n) AS k RETURN labels(n), k, count(*)` | `11,991 ms` | `77 ms` |

**Verification:** thirty shapes -- aliases and bare expressions, `count(*)`,
`count(n)`, `count(r)`, `count(k)`, `DISTINCT`, ascending and descending
`ORDER BY` on one and two columns, `LIMIT` including `LIMIT 0`, typed and
untyped relationships, both directions, labelled and unlabelled ends,
`graphId` on nodes and hop ends, an unknown label, and shapes the fast path
declines -- produce byte-identical columns, rows and provenance under
`GRAPHITE_NO_FASTPATH=1` and the fast path, over the sixteen-copy cross-graph
corpus and over one plain graph. A fixture-gated test runs twenty-four of
those shapes as two cross-graph sources and as one plain source against the
pipeline (forced by `UNWIND [1] AS one`), and asserts which of them the fast
path answered. Two tests pin the recognised and the declined shapes without a
graph. `cargo test -p graphite-cypher` with the fixture, `cargo clippy` and
`cargo fmt --check` pass.

**Conclusion:** keep. Schema exploration now costs the number of types and
graphs, or one pass over the edge label bytes, rather than the number of
nodes; the first queries an agent runs against a fleet answer in milliseconds.

### 2026-09-22 - Attempt 040: Project `keys(n)` in the schema fast path

**Production evidence:** the follow-up schema query, with the key set projected
next to the labels rather than unwound, still timed out on the fleet:

```cypher
MATCH (n) RETURN labels(n) AS labels, keys(n) AS keys, count(*) AS c ORDER BY c DESC LIMIT 40
```

Attempt 039 accepted `keys()` only through `UNWIND keys(n) AS k`, so this shape
fell back to the row-per-node group-by.

**Design:** `keys(n)` of the single node is now a schema term like `labels(n)`:
the list a node returns is a function of its type (one decoded node per type),
except for annotation nodes, whose values add keys and which are decoded one by
one. The term is declined on a hop's ends, where it would need a map per edge.

**Measurements:** the sixteen-copy corpus of Attempt 039, second of two runs.

| Shape | Before | After |
|-------|-------:|------:|
| `labels(n), keys(n), count(*) ... LIMIT 40` | `4,145 ms` | `52 ms` |
| `keys(n), count(*)` / `DISTINCT keys(n)` | `3,520-3,636 ms` | `41-45 ms` |
| `UNWIND keys(n) AS k RETURN keys(n), k, count(*)` | `31,600 ms` | `146 ms` |
| `n.graphId, keys(n), count(*)` | `3,604 ms` | `42 ms` |

The remaining tens of milliseconds are the annotation nodes (23K per copy),
decoded for their dynamic keys.

**Verification:** ten `keys()` shapes, projected, distinct, unwound, combined
with `labels`, `graphId` and `count(n)`, over a label and over annotations
only, plus a hop and a bare projection the fast path declines, produce
byte-identical rows, columns and provenance under `GRAPHITE_NO_FASTPATH=1` and
the fast path, across the sixteen cross-graph copies and one plain graph. The
fixture-gated parity test gains four of them and the recognised and declined
shape tests gain the projected form. `cargo test -p graphite-cypher` with the
fixture, `cargo clippy` and `cargo fmt --check` pass.

**Conclusion:** keep.

### 2026-09-22 - Attempt 041: Partitioned evaluation by dependence level, and a `schema` tool

**Production evidence:** attempts 038, 039 and 040 each answered one family of
schema-exploration shapes by recognising it. Every phrasing the recogniser
did not name -- `size(labels(n))`, `head(keys(n))`, `toLower(type(r))`, a
`CASE` over the label count, `WITH labels(n) AS l WHERE size(l) > 1`, a hop
with `WHERE type(r) = "DATAFLOW"`, `sum`/`avg`/`min`/`max` over a key count,
`count(DISTINCT keys(n))`, `UNWIND keys(n) AS k WITH k WHERE k STARTS WITH
"c"` -- fell back to the row-per-node pipeline and timed out on the fleet
(the last one took 57 s on the sixteen-copy corpus). Recognising shapes is a
race against every alias an agent can write; it cannot be won case by case.

**Design:** `backend/cypher/src/engine/partition.rs` replaces the shape fast
path (`schema.rs` is gone) with a classification of what each expression of
an aggregating segment reads of a matched node:

| level     | determined by                          | examples                          |
|-----------|----------------------------------------|-----------------------------------|
| `Const`   | nothing                                | `1`, `$p`, `count(*)`, `count(n)` |
| `Source`  | the graph                              | `n.graphId`                       |
| `Tag`     | the node's type                        | `labels(n)`, `keys(n)`, `type(r)` |
| `Column`  | raw string ids on the record           | `n.callee_class`, `n.name`        |
| `Keys`    | the node's set of property keys        | `keys(n)` of an annotation        |
| `Content` | the decoded record                     | `n.line`, `id(n)`, `n`            |

A pure function, operator, `CASE`, comprehension or predicate is at the level
of its arguments; anything unknown is `Content`. The WHERE, the unwound lists,
the non-aggregating `WITH` projections and the aggregation's own items are
joined per (graph, type), and each type is enumerated at the coarsest level
that determines every expression: one row for the type, weighted by its
population; one row per distinct tuple of the columns read (a raw sweep, or
the string pushdown's survivors when the WHERE has one); one row per distinct
key set for the annotations, whose values add keys of their own (the record
decoded for its keys, as the shape fast path did); or one row per node.
Every row binds a representative node, so the existing evaluator computes the
expressions unchanged, and carries a hidden weight that the group-by applies:
`count` sums weights, `sum` and `avg` weigh their inputs, `min`, `max` and the
`DISTINCT` aggregates ignore them; a `DISTINCT` projection drops the weight.
`sum` and `avg` are weighed only over bounded integer arguments (`size`,
`length`, `sign`, literals up to 2^20, and sums, differences, remainders,
`abs`, `coalesce` and `CASE`s of those): the exact integer total is taken, and
as long as the magnitudes total below 2^53 -- checked at aggregation time, not
assumed -- every partial sum of the row-by-row floating fold is exact whatever
its order, so the weighted result equals it to the bit. A floating input such
as `sum(0.3)` or `avg(pi())`, a product, a decoded property or a large literal
(`sum(9007199254740892)`, whose partial sums leave the exact range) is left to
the pipeline.
Rows come out in the order the pipeline first meets each partition -- the
matcher's own walk over the types' id lists (`MergedWalk`, now shared by the
matcher and the partition, so a type a frontend wrote out of id order is
walked the same way by both) or the string pushdown's order -- so first-seen
group order, the tie order of an `ORDER BY`, provenance and `LIMIT` are
untouched.
A hop is partitioned by (type of a, label, type of b) from one pass over the
edge label bytes when nothing reads beyond `Tag`; each slot keeps the earliest
edge the matcher meets, which on ascending type lists is the smallest (node,
position) and otherwise the smallest by the walk's rank of the node, in either
direction (a fixture-gated test reverses every type list of the fixture and
checks the parity list on the copy). Segments with an aggregate
that cannot be weighted (`percentileDisc`, `stDev`, `collect(*)`), a node
carried into the aggregation, a page or sort before it, an undirected or
variable-length hop, or a record read on every type take the general pipeline
as before, which stays the single source of truth. So does a `DISTINCT`
projection without an aggregate that reads a column: it has no weight to
apply and its partitions are its own output, which the row pipeline streams
and cuts at a `LIMIT` (the `rust-latency` gate's `RETURN DISTINCT` shapes
were 486 ms partitioned against 14 ms streamed on the sixteen-copy corpus). `Executor::
without_partitioning()` forces that pipeline for measurement and parity.
Across graphs, when nothing reads the graph itself (`graphId`), a whole type
or a key set met in every graph is one row weighing them all and carrying
every graph, placed where the first was met, and a hop slot likewise: the
outputs of such a row are fixed by the type, so every graph's copy would open
the same groups, and the merged row opens them at the same place with the
same weight and provenance. The sixty-four-graph gate corpus then feeds the
pipeline a few dozen rows for a histogram instead of a few thousand (the label
histogram runs in 0.2 ms against the fast path's 0.7, the key histogram in
0.5 against 2.6, the relationship histogram in 4 against 10 on sixty-four
copies of the core jar). The hop sweep's slot table is two zero-initialised
arrays and the list of slots met, so a small graph pays for the slots it has
rather than a megabyte of fill, and the plan analyses each type once for all
graphs rather than once per graph.

The explore server gains `GET /api/schema` and `GET /api/graphs/{id}/schema`
and the MCP server a fourteenth tool, `schema`: label sets with node counts
and property keys, relationship types with counts, and the most frequent
`(labels)-[type]->(labels)` patterns, built from three partitioned Cypher
aggregations per graph. The `cypher` tool's description sends agents to it
before they write a query.

**Measurements:** the sixteen-copy corpus of Attempt 039, second of two runs,
`GRAPHITE_NO_FASTPATH=1` against the partition.

| Shape | Before | After |
|-------|-------:|------:|
| `size(labels(n)), count(*)` | `1,441 ms` | `0.8 ms` |
| `CASE WHEN size(labels(n)) > 1 ... END, count(*)` | `1,369 ms` | `0.6 ms` |
| `WITH labels(n) AS l WHERE size(l) > 1 RETURN l, count(*)` | `3,284 ms` | `0.8 ms` |
| `head(keys(n)), count(*)` | `3,254 ms` | `68 ms` |
| `toLower(type(r)), count(*)` | `1,464 ms` | `10 ms` |
| `(a)-[r]->(b) WHERE type(r) = "DATAFLOW" RETURN labels(a), labels(b), count(*)` | `2,561 ms` | `9 ms` |
| `labels(n), sum/avg/min/max(size(keys(n)))` | `9,371 ms` | `187 ms` |
| `labels(n), count(DISTINCT keys(n))` | `5,161 ms` | `84 ms` |
| `UNWIND keys(n) AS k WITH k WHERE k STARTS WITH "c" RETURN k, count(*)` | `57,048 ms` | `308 ms` |
| `count(DISTINCT n.graphId)` | `976 ms` | `0.6 ms` |
| `n.type, count(*) ... LIMIT 10` | `1,260 ms` | `169 ms` |
| `labels(n), n.name, count(*)` (a column of some types, decoded on others) | `1,713 ms` | `157 ms` |
| `MATCH (n {type: "CallSiteNode"}) RETURN labels(n), count(*)` | `582 ms` | `59 ms` |
| the Attempt 038 provider query (two columns) | `496 ms` | `123 ms` |

The shapes of attempts 039 and 040 keep or improve their speed: the
`keys(n)` shapes, including `UNWIND keys(n)` over every type, run in
`24-34 ms` against `38-52 ms` under the shape fast path (and `146 ms` for
`UNWIND keys(n) AS k RETURN keys(n), k, count(*)`), because an annotation's
key set is a partition of its own and the pipeline meets one row per key set
rather than one per annotation. The hop histograms run in `6-7 ms` against the
fast path's `7-8 ms`: the edge sweep reads a target's type from a byte table
filled once from the type index rather than from two dependent reads of the
node table per edge. `backend/bench/snapshot.py` now carries three
schema shapes (the label, key and relationship histograms, which the base
answers from its shape fast path too) and the `rust-latency` gate runs them on
both revisions: the workflow takes the candidate's plan, pinned to its reviewed
hash, whenever the base's has none.

**Verification:** eighty-four shapes -- the thirty-nine of attempts 039 and
040 and forty-five compositions (pure functions, `CASE`, comprehensions,
`WITH ... WHERE`, `UNWIND` of labels and keys, weighted `sum`/`avg`/`min`/
`max`, `count(DISTINCT)` and `collect(DISTINCT)`, mixed column and decoded
properties, hop filters on `type(r)` and on `labels(a) = labels(b)`, unions,
and shapes the partition declines) -- produce byte-identical columns, rows
and provenance under `GRAPHITE_NO_FASTPATH=1` and the partition, over the
sixteen-copy cross-graph corpus and over one plain graph. The parity found
one defect before it shipped: a `WITH DISTINCT` kept the weights of the rows
it deduplicated, so a `count(*)` after it counted nodes rather than distinct
values. A fixture-gated test runs sixty of those shapes as two cross-graph
sources and as one, asserting parity against `without_partitioning()` and
which shapes the partition claims; unit tests pin the classification of
forty expressions against a synthetic call-site type; two more check a whole
type's weight against the type index and a column partition's row count
against `DISTINCT`. The explore server's schema routes are tested against the
fixture (counts against the type index and the edge count, the pattern
limit, the grouped envelope) and without graphs. `rust.yml` now runs the
fixture-gated cypher and explore tests with the fixture. `cargo test` for both
crates with the fixture, `cargo clippy --workspace` and `cargo fmt --check`
pass.

**Conclusion:** keep. Schema exploration costs the number of types, graphs
and distinct column values a segment reads, however it is phrased; and an
agent has a tool that answers the whole question in one call.

### 2026-10-26 - Attempt 042: Prove absent signature terms before broad property scans

**Hypothesis:** `ANY(k IN keys(n) WHERE toString(n[k]) CONTAINS ... OR ...)`
expands into per-type property predicates. The composed method signatures force
raw-record sweeps and per-leaf method memos even when none of the search terms
occurs in a graph. `LIMIT 200` cannot stop the eager candidate sweep, and an empty
result must exhaust all sources. Proving eligible terms absent from the complete
string dictionary can eliminate these leaves before selecting the sweep. This is
a Rust query-engine change; no JVM tuning or JVM process is involved.

**Correctness prerequisite:** the original revision `d2e6f7f` omitted
`caller_descriptor` and `callee_descriptor` from `ALL_KEYS`, despite exposing both
through `keys(n)`. The independent generic-executor comparison found a real false
negative: Tika node 6041642 matched `java` only in its `()Ljava/lang/String;` and
`()Ljava/lang/Object;` descriptors. Both the original revision and the first
candidate skipped it. Commit `61759ea1` separately fixes key completeness and
uses the existing raw method memo for descriptors, preserving return types,
primitive codes, arrays and slash-separated reference types. The performance
baseline below is this correctness-fixed revision, not the incomplete original
query. This is an incremental comparison, not a claim of pre-regression recovery.

**Design:** one dictionary pass per prepared source tests each eligible distinct
literal once per dictionary entry, retiring it at the first occurrence and ending
when every literal is found. Only a proven-absent composed-property leaf is folded
to false. Ordinary fields, dynamic annotations/resource values, synthetic graph
identities and unsupported operators/transforms keep their existing semantics.
Signature literals must be nonempty, untransformed `CONTAINS` terms without the
inserted signature separators. Descriptor terms additionally exclude descriptor
wrappers/separators, `L`, and primitive-code-only strings, so a match must occur
unchanged within an original dictionary component. The full dictionary includes
parameter and return types and local-only methods; the CallSite trigram index
alone cannot establish absence. Memory is proportional to query terms, not the
dictionary. Cancellation is checked before, periodically during, and after the
pass. The general per-source path is changed; CallSite-only planning, lazy sweep
streaming and cross-leaf method memo sharing are not part of this experiment.

**Fixture and protocol:** twelve distinct persisted JAR shards, Hive, Kotlin
compiler and Tika 00–03, from
`/Users/johnsonlee/.codex/fixtures/graphite-real64-1152-20260908`; 3,309,087 nodes
and 827,385 CallSites. Every measured root `/api/cypher` request targets all twelve
graphs. Missing-term queries exhaust all sources; the targeted, dense and boundary
controls return `n.graphId, count(*)` to force full multi-source evaluation, not
just an early LIMIT on the first graph. No synthetic performance data or
single-graph query timings are used.

The predeclared protocol and complete fixture file hashes/provenance are retained
under `/tmp/graphite-signature-Xf2ESc/{protocol.md,fixture.json,queries.json,run.py}`.
macOS arm64, 16 logical CPUs, 64 GiB RAM, release Rust builds with identical lock
files, `RAYON_NUM_THREADS=4`, four concurrent clients and four server query permits,
60 s server/120 s client deadlines. Both revisions first finish the all-graph C4
readiness request, then record two warmup rounds per worker separately. OS page
cache is uncontrolled; no cold-cache claim. Run order is baseline A, candidate A,
candidate B, baseline B. Each run has 20 measured rounds per worker, 80 samples per
case and 400 requests total. Every attempted request and failure is retained.

`backend/bench/signature-load.py` drives independent seeded closed-loop workers
without inter-case barriers. Timing ends only after the complete HTTP body is
consumed; JSON validation, full-response hashes and disk writes occur after each
phase. No response fields are excluded, including row order, provenance and probe
totals. P50 and P95 are nearest ranks within each repeated query case, not across
different queries. Both individual runs and their pooled distribution are reported;
run-to-run ranges describe variability, not statistical confidence. This fixed
concurrency investigation is not a saturation test or a production traffic trace.

CPU is the server's user+system time around the complete harness (including
warmup); process-lifetime CPU and peak RSS are also retained with matched loading
and C4 readiness. Resources belong to the mixed workload/process, not individual
query cases. Graph construction and standalone loading are not measured, and no
recovery for those operations is claimed. Reproduction uses `run.py --binary
<release-graphite> --name <new-run> --concurrency 4 --rounds 20`, adding
`--reference base-a` for candidates. The checked-in load driver accepts an external
server, query catalog, output directory and optional baseline reference.

**Verification:** the ten proof tests pass, including exhaustive eligible
substrings of generated primitive/reference/array descriptors, cancellation,
property/tag isolation, and six real two-source query comparisons against an
independently forced generic executor. Comparisons retain columns, ordered typed
rows, all materialized properties, provenance and probe state. Three descriptor
tests cover exact formatting, raw-path admission and real return-type-only
matches. The no-fixture suites pass (151 Cypher and 118 explore tests; fixture
gates skip when unset). Workspace/all-target/all-feature locked Clippy with
warnings denied, formatting, and the load driver's four unit tests also pass.

The full existing suite was also attempted with Tika-00. Five unrelated tests
fail identically on the original baseline: missing Annotation fixture coverage
(three tests), a threshold assumption on sparse IDs, and NaN node equality.
The long reversed-ID fixture test was interrupted on both revisions; it is not
reported as passing. Targeted new fixture tests do pass. The canonical CI fixture
and required remote benchmark-regression gate have not been run here.

**Measurements:** all four runs completed. Each revision contributes 160 measured
requests per case, pooled without excluding samples. All 1,600 measured requests
and 160 warmup requests succeeded with identical full-response identities across
revisions and repetitions. The candidate is this attempt's production diff; its
release binary SHA-256 is
`a69b42b13d8cdb97fe0abf27520b77b68d3cee6062a4357627724116063c0711`;
the corrected baseline binary is
`84f9cb1e342512a18e24739b9cb2da110a14694abad9c88b3ee688f6a6abbc2a`.
Full sample bodies, latencies, failures, resource snapshots and commands live in
the four evidence directories `base-a`, `candidate-a`, `candidate-b`, `base-b`;
`summarize.py` produces `comparison.json` from them.

Pooled repeated-request latency, milliseconds; delta is candidate minus baseline:

| Query case | Base P50 | Candidate P50 | P50 delta | Base P95 | Candidate P95 | P95 delta |
|------------|---------:|--------------:|----------:|---------:|--------------:|----------:|
| Screenshot-shaped missing business terms, LIMIT 200 | 1979.623 | 95.125 | -1884.498 | 2467.876 | 171.744 | -2296.132 |
| Targeted + absent terms, all-graph counts | 1978.666 | 436.120 | -1542.545 | 2668.141 | 604.937 | -2063.205 |
| Dense terms, all-graph counts | 2075.927 | 1375.670 | -700.257 | 2685.737 | 1531.688 | -1154.049 |
| Boundary-character fallback, all-graph counts | 1262.020 | 794.304 | -467.716 | 1743.325 | 916.089 | -827.236 |
| Direct indexed missing-term control | 0.533 | 0.536 | +0.002 | 0.671 | 0.635 | -0.036 |

Every individual run is retained, with P50 / P95 in milliseconds:

| Query case | Base A | Candidate A | Candidate B | Base B |
|------------|-------:|------------:|------------:|-------:|
| Business absent | 1964.244 / 2447.347 | 104.463 / 174.103 | 85.078 / 163.393 | 1989.462 / 2618.180 |
| Targeted | 1897.092 / 2545.955 | 425.718 / 564.902 | 437.418 / 612.862 | 2087.116 / 2773.507 |
| Dense | 1907.325 / 2466.207 | 1383.457 / 1497.715 | 1373.608 / 1537.103 | 2203.699 / 2774.502 |
| Boundary | 1186.528 / 1534.278 | 790.099 / 922.485 | 794.953 / 906.427 | 1324.091 / 1767.988 |
| Direct control | 0.523 / 0.618 | 0.541 / 0.641 | 0.527 / 0.613 | 0.541 / 0.676 |

The missing-business query saves 1,884 ms at P50 and 2,296 ms at P95 (95.2% and
93.0%). Its candidate run-to-run P50 range is 85–104 ms and P95 range 163–174 ms;
baseline ranges are 1964–1989 ms and 2447–2618 ms. The boundary terms are deliberately
ineligible for the new proof: their improvement under the mixed load is consistent
with reduced contention, not proof that their fallback path was optimized. The
sub-millisecond direct control has mixed signs (including a +0.002 ms pooled P50),
not an established improvement; it is not used to select the candidate or justify
additional stabilization runs. Two runs do not establish confidence bounds or
production tail guarantees.

| Run | Query window s | Harness wall s (warmup included) | Harness CPU s | Lifetime CPU s | Lifetime peak RSS MiB |
|-----|---------------:|--------------------------------:|--------------:|---------------:|----------------------:|
| Base A | 140.482 | 154.480 | 627.56 | 632.601 | 2973.625 |
| Candidate A | 54.797 | 60.556 | 274.86 | 279.828 | 3070.719 |
| Candidate B | 55.207 | 60.909 | 275.34 | 280.324 | 3079.250 |
| Base B | 155.032 | 171.906 | 702.49 | 707.529 | 2906.094 |

**Separate conclusions and decision:**

- **Query P50 and P95:** both improve materially for all four slow multi-graph
  cases in both matched pairs. The direct control is mixed, as shown above; do not
  claim every percentile of every query improved.
- **End-to-end request workload:** the measured query window decreases by 85.685 s
  in pair A and 99.825 s in pair B (61.0% and 64.4%). This is not construction or
  load-to-query pipeline recovery.
- **CPU:** mixed-workload harness CPU decreases by 352.70 s and 427.15 s (56.2% and
  60.8%); process-lifetime CPU also decreases in both pairs. This passes the CPU
  allowance at the declared mixed-workload boundary, not a per-query-case CPU test.
- **RSS:** lifetime peak increases by 97.094 MiB / 3.27% in pair A, but by
  173.156 MiB / **5.96% in pair B, exceeding the 5% ceiling**. Loading/C4 is included
  in these peaks, so query-only memory is not isolated. Neither pooling a more
  favorable baseline peak nor the CPU/latency savings can erase the pair-B failure.
- **Correctness and stability:** all new targeted tests and full-response
  comparisons pass; no request failures occurred in this bounded load. The five
  existing fixture failures and interrupted test above remain limitations, and
  long-duration stability and the remote CI regression gate remain unverified.
- **Keep as an intermediate candidate, not accepted recovery.** The substantial
  repeated P50/P95 and CPU benefit is preserved per the experiment policy, but
  RSS prevents full acceptance. Next work is to attribute the peak across
  load/readiness and overlapping multi-graph query shapes, then reduce or validate
  that overrun under a separately declared protocol. Do not deploy or claim all
  resource/regression gates passed on this evidence.
### 2026-10-26 - Attempt 043: Cancellable arena proofs across composed-property paths

**Hypothesis:** adapt PR #181's arena search to the descriptor-correct #182
baseline, with bounded cancellation checks, and use that complete-dictionary
proof in the pure CallSite schedule as well as broad searches. `STARTS WITH`
also requires substring presence; Return `actual_type` is a complete dictionary
string. No Annotation pruning or indexed `toString` change is included here.

**Revisions and identity:** parent `bc0fb4432320b9dd1cd2401f628f7d74c850e345`;
candidate is the commit containing this record. Release binary SHA-256:
parent `0cca9c4aed88e016f0d12f9ce7b4d6ee1e7d21bd51eaca006b6dc9fbea96a329`,
candidate `6f251e2701cee36ffac16d416bed15e310a438668d1d0d47c3351c586bb4ab33`.
`StringTable::try_any_contains` uses memmem over 1 MiB windows with needle overlap,
no arena copy, and cancellation before/during/after. Cross-string hits are only
conservative false positives. Per-graph `DictionaryMemo` shares test answers.

**Protocol/evidence:** `/tmp/graphite-181-integration-wM3kwK/{protocol.md,queries.json,run.py,arena-comparison.json}`;
all `arena-{base-a,candidate-a,candidate-b,base-b}/{resource.json,server.log,load/}`
retain every body, failure, sample and per-case/run distribution. Fixture is the
same 12 distinct real Hive/Kotlin compiler/Tika shards 00..03 as Attempt 042:
3,309,087 nodes, 827,385 CallSites. Every file hash was reverified against that
attempt's `fixture.json`. Root requests target all 12 graphs, not one graph.
Four sustained closed-loop clients, Rayon/admission 4, two warmup rounds and
20 measured rounds per worker; 80 samples/case/run, ABBA, 160/case/revision.
The 11-case catalog adds pure CallSite, Return and Annotation controls. All
3,520 measured and 352 warmup requests succeeded with identical complete parsed
responses across revisions. Nearest-rank P50/P95 are within-case, not across cases.

| Case | Parent P50 ms | Candidate P50 ms | Delta ms | Parent P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| business terms absent | 91.780 | 5.295 | -86.486 | 183.307 | 36.466 | -146.840 |
| targeted mixed terms, all graphs | 456.701 | 395.415 | -61.286 | 600.045 | 514.663 | -85.382 |
| dense terms, all graphs | 1394.336 | 1362.986 | -31.350 | 1567.445 | 1517.905 | -49.540 |
| boundary terms, all graphs | 806.661 | 767.298 | -39.363 | 971.232 | 888.050 | -83.182 |
| direct indexed absent | 0.401 | 0.354 | -0.047 | 0.532 | 0.502 | -0.030 |
| CallSite signature absent | 38.436 | 0.884 | -37.552 | 114.142 | 20.894 | -93.248 |
| CallSite prefix absent | 25.312 | 0.759 | -24.553 | 87.095 | 31.230 | -55.865 |
| Return actual_type absent | 6.803 | 0.766 | -6.037 | 62.182 | 28.042 | -34.141 |
| Annotation absent (zero nodes) | 0.763 | 0.537 | -0.226 | 22.672 | 24.727 | +2.055 |
| Annotation space boundary (zero nodes) | 0.791 | 0.488 | -0.303 | 8.097 | 17.937 | +9.840 |
| indexed toString absent control | 0.651 | 0.557 | -0.094 | 13.740 | 26.095 | +12.355 |

The fixture generation had annotations disabled: **all 64 persisted graphs have
zero Annotation records**. The Annotation rows above are empty-work controls,
not Annotation optimization evidence. Their concurrent P95 worsened, as did the
indexed-toString control, and these observations are retained, not filtered out.
Do not spend stabilization runs on these tiny baselines or claim all-case recovery.
The slow cases and pure CallSite queries are the material positive increments.
Boundary/dense improvements can include reduced contention, not direct pruning.
Business-term per-run P50 ranges: parent 88.073–104.149 ms, candidate 5.230–5.331 ms;
P95 ranges: parent 165.438–190.904 ms, candidate 21.965–51.944 ms. Only two runs per
revision: all ranges are in the JSON, not confidence intervals or saturation proof.

| Run | Query window s | Harness wall s | Server harness CPU s | Lifetime CPU s | Lifetime peak RSS MiB |
|---|---:|---:|---:|---:|---:|
| parent A | 58.025 | 64.057 | 285.830 | 290.755 | 3053.313 |
| candidate A | 51.840 | 57.378 | 258.940 | 264.014 | 3009.641 |
| candidate B | 52.097 | 57.441 | 258.020 | 263.037 | 2988.422 |
| parent B | 58.284 | 64.386 | 288.510 | 293.466 | 3065.766 |

CPU A/B decreases 26.890/30.490 s (9.41%/10.57%); RSS decreases
43.672/77.344 MiB (1.43%/2.52%). Each paired resource is within +5% versus this
parent. CPU includes warmup/validation windows; peak RSS includes load and C4
readiness. No query-only RSS, cold-cache, construction/loading or pipeline E2E
recovery is claimed. Required C4 work finished before query warmup; OS page cache
was uncontrolled and warm, and no compilation overlapped measured runs.

**Correctness/stability:** three storage arena tests and eleven real-fixture
signature tests passed, including new two-source pure CallSite/Return paths,
independent forced-generic typed/full-row comparisons, primitive/descriptor
boundaries, window-overlap and cancellation/cache-hit behavior. Storage/Cypher
all-target/all-feature Clippy with warnings denied and formatting passed.
No request failed in the load runs. No JVM ran in these query measurements.

**Decision:** retain this positive incremental candidate. This is attribution
against #182, not acceptance against a pre-regression baseline: the historical
Attempt 042 RSS +5.96% overrun and the control P95 increases above remain explicit.
The next Annotation experiment needs genuinely annotation-bearing real graphs.

### 2026-10-26 - Attempt 044: Safe dictionary absence proofs for Annotation values

**Hypothesis:** reuse Attempt 043's cancellable arena memo to skip Annotation
materialization when every branch is impossible. Adapt #181's idea, but protect
rendered punctuation, leading separator spaces, numeric/boolean/fixed atoms,
`type: null` fallback and non-cross-graph identity properties. Interior spaces
remain eligible. Mixed CallSite/Annotation results must use the node-ID merged
schedule: a CallSite-only bitmap cannot discard matching annotations, and a
separate Annotation sweep changes LIMIT results.

**Identity:** parent `120a0542`; candidate is the commit containing this record.
Release SHA-256 `9a4f99104721ec2cb67fd5d7677a36e73c67f042f4e7a745ec227800c7b04c77`.
Parent SHA and original #182 `bc0fb443` SHA are recorded in Attempt 043.

**New real fixture/protocol:** `/tmp/graphite-181-integration-wM3kwK/` retains
`protocol-annotated.md`, `queries-annotated.json`, `annotation-comparison.json`,
`cumulative-comparison.json`, all six run directories and raw bodies/samples.
`annotated-fixtures/fixtures.json` records source JAR/file hashes, deterministic
class partitioning and feature settings. Replace shard00 only of Hive 4.0.0,
Kotlin compiler 2.0.21 and Tika 2.9.2 with annotation-enabled graphs; retain
shards01..03: 12 distinct graphs, 3,320,013 nodes, 10,459 Annotations. Frontend
is pinned to `bc0fb443`, annotations=true, callgraph/crossdispatch=false, verified
4 GiB maximum heap. JVM/Rust readback passed. Initial JGit-worktree build and
incorrect packed-file verify invocation failed; logs remain, corrected standalone
checkout build and directory query readback succeeded. No OOM/larger-heap retry.
Construction/loading here are correctness checks, not performance claims.

Predeclared order: original A, arena A, annotation A, annotation B, arena B,
original B. C4 closed-loop mixed load, Rayon/admission4, all requests span all12
graphs, 2 warmup +20 measured rounds/worker, 13 cases, nearest-rank within-case
percentiles. All 6,240 measured and 624 warmup requests succeeded with identical
complete parsed response hashes. Each comparison pools160 samples/case/revision;
the same candidate runs serve both comparisons, not independent replications.

| Case | Arena P50 ms | Candidate P50 ms | Delta ms | Arena P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| business absent | 120.923 | 5.310 | -115.613 | 163.090 | 47.702 | -115.389 |
| targeted all | 455.371 | 456.896 | +1.525 | 567.518 | 582.259 | +14.741 |
| dense all | 1380.600 | 1413.598 | +32.998 | 1508.092 | 1551.658 | +43.567 |
| boundary all | 761.214 | 784.858 | +23.644 | 882.570 | 901.282 | +18.712 |
| direct indexed absent | 0.381 | 0.683 | +0.301 | 0.548 | 19.961 | +19.413 |
| CallSite signature absent | 0.819 | 0.742 | -0.077 | 36.113 | 12.056 | -24.057 |
| CallSite prefix absent | 0.783 | 0.764 | -0.019 | 46.522 | 10.731 | -35.791 |
| Return type absent | 0.768 | 0.745 | -0.022 | 9.557 | 8.222 | -1.335 |
| Annotation absent | 35.066 | 0.717 | -34.349 | 83.985 | 6.620 | -77.365 |
| Annotation space boundary | 33.443 | 33.500 | +0.057 | 78.604 | 73.756 | -4.848 |
| indexed toString absent | 0.543 | 0.724 | +0.180 | 8.255 | 13.016 | +4.761 |
| Annotation present | 52.409 | 54.906 | +2.497 | 96.990 | 96.930 | -0.060 |
| Annotation rendered atoms | 10.447 | 10.714 | +0.267 | 53.696 | 47.730 | -5.966 |

Cumulative comparison against original #182 on this SAME annotated fixture:

| Case | Original P50 ms | Candidate P50 ms | Delta ms | Original P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| business absent | 221.624 | 5.310 | -216.314 | 313.231 | 47.702 | -265.529 |
| targeted all | 489.423 | 456.896 | -32.527 | 621.898 | 582.259 | -39.639 |
| dense all | 1450.298 | 1413.598 | -36.699 | 1577.381 | 1551.658 | -25.723 |
| boundary all | 809.380 | 784.858 | -24.522 | 913.470 | 901.282 | -12.188 |
| direct indexed absent | 0.397 | 0.683 | +0.286 | 0.543 | 19.961 | +19.418 |
| CallSite signature absent | 36.613 | 0.742 | -35.872 | 99.840 | 12.056 | -87.784 |
| CallSite prefix absent | 22.691 | 0.764 | -21.927 | 76.718 | 10.731 | -65.987 |
| Return type absent | 3.928 | 0.745 | -3.182 | 53.369 | 8.222 | -45.147 |
| Annotation absent | 35.816 | 0.717 | -35.099 | 77.940 | 6.620 | -71.320 |
| Annotation space boundary | 33.418 | 33.500 | +0.081 | 79.062 | 73.756 | -5.305 |
| indexed toString absent | 0.584 | 0.724 | +0.140 | 13.034 | 13.016 | -0.018 |
| Annotation present | 54.537 | 54.906 | +0.369 | 97.316 | 96.930 | -0.386 |
| Annotation rendered atoms | 10.840 | 10.714 | -0.126 | 41.881 | 47.730 | +5.849 |

| Run | Query window s | Harness wall s | Server harness CPU s | Lifetime CPU s | Lifetime peak RSS MiB |
|---|---:|---:|---:|---:|---:|
| original A | 65.256 | 72.097 | 333.890 | 338.002 | 2856.359 |
| arena A | 58.816 | 65.112 | 304.690 | 308.844 | 2847.031 |
| annotation A | 56.747 | 62.699 | 291.720 | 295.966 | 2879.719 |
| annotation B | 56.802 | 62.894 | 291.490 | 295.681 | 2880.078 |
| arena B | 58.591 | 64.776 | 303.500 | 307.792 | 2858.125 |
| original B | 65.363 | 72.255 | 336.120 | 340.327 | 2856.156 |

Incremental CPU A/B -12.97/-12.01 s (-4.26%/-3.96%); RSS +32.688/+21.953 MiB
(+1.15%/+0.77%). Cumulative CPU -42.17/-44.63 s (-12.63%/-13.28%); RSS
+23.359/+23.922 MiB (+0.82%/+0.84%). Each paired CPU/RSS is within +5% against
its matching comparison. CPU includes warmup/validation; lifetime RSS includes
load/C4 readiness, not isolated query RSS. Query-window reduction is not pipeline
E2E recovery. No construction, loading, cold-cache or pre-regression acceptance.

**Uncertainty/tradeoffs:** all per-run ranges are retained in JSON. Business
candidate P50 ranges5.298–5.436 ms, P9547.673–50.689 ms; original214.286–224.962
and281.033–319.428 ms. Direct-indexed candidate P955.453–24.125 ms versus original
0.511–0.564 ms. Two repeats are not confidence intervals or saturation evidence.
The heavier safe schedule can expose cheap indexed requests to shared planning
queues; incremental slow-case P50/P95 also worsened. Do not hide either by quoting
only cumulative improvements or CPU savings. No repeated tuning on tiny baselines.

**Correctness/stability:** seven new Annotation tests cover exact concrete values,
typed/full materialization against an independent forced-generic oracle, rendered
map/list boundaries, type:null, dynamic graphId, cancellation, bitmap false
negatives and mixed-node LIMIT order. Full Cypher159 lib tests, workspace all-target
all-feature Clippy with warnings denied, formatting and diff checks pass. Earlier
storage/Cypher/explore suite and fourteen real descriptor/signature tests passed;
the final annotated real-fixture rerun is recorded with the next validation.
No load request failed; this bounded run is not long-duration stability evidence.

**Decision:** retain the substantial Annotation/slow-search benefit and correctness
fixes as an intermediate candidate. Not all-case performance acceptance: direct
indexed P95 and some controls regress, and historical Attempt042 RSS+5.96% is not
erased by a new fixture. Next isolate the unnecessary general schedule when an
Annotation absence proof already permits the CallSite-only path. #181's separate
indexed-toString bitmap tweak is deferred absent demonstrated material benefit.

### 2026-10-26 - Attempt 045: Prove Annotation absence before choosing CallSite scheduling

**Hypothesis:** preserve Attempt044's Annotation completeness and mixed-node LIMIT
order, but use the lightweight CallSite schedule when an otherwise eligible shape
has a cancellable absence proof for every annotation-bearing source. Any unknown
falls back to merged node-ID execution using the complete source list. Do not
apply the CallSite bitmap until these proofs finish. Broad searches do not pay
this extra check. No indexed-toString bitmap expansion is included.

**Identity:** parent `e2ce4f1e`; candidate is the commit containing this record.
Candidate release SHA-256
`933990f677ea07876794fd5be0804b41a2614f3bfbb497cf051122450fbbf659`.
Parent and original `bc0fb443` binary hashes are in Attempts043/044. Later test-only
coverage does not change this measured production binary.

**Protocol:** `/tmp/graphite-181-integration-wM3kwK/protocol-routing.md`, declared
before runs. Same annotation-bearing 12-graph fixture and 13-case catalog as044,
same full-response boundary, C4/Rayon4/admission4, 2warmup+20measured rounds/worker.
Fresh order: original A,044 A,045 A,045 B,044 B,original B. Output prefixes
`routing-{original,base,candidate}-{a,b}` preserve every sample/body/resource log;
`routing-comparison.json` and `routing-cumulative-comparison.json` retain all
per-run ranges and paired resource deltas. Shared candidate runs serve both
comparisons, not independent replications. No compilation overlapped measurement.
This is one targeted routing experiment, not repeated stabilization of tiny controls.

**Correctness and review:** deterministic route tests compare actual typed rows to
an independent forced-generic oracle, including a first source with absence and
a later source with a real Annotation match, full materialization/provenance,
LIMIT1, and cancellation. Independent review found no correctness blocker; it
identified eager serial proofs and discarded work on late-unknown sources as a
possible cost, retained for this workload comparison rather than assumed free.

All 6,240 measured and 624 warmup requests succeeded, with identical complete
response hashes across all six runs. Within-case nearest-rank pooling uses160
measured samples per revision. Incremental results against044:

| Case | 044 P50 ms | Candidate P50 ms | Delta ms | 044 P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| keys-business-absent | 4.966 | 5.517 | +0.550 | 16.026 | 30.140 | +14.114 |
| keys-targeted-all | 462.719 | 461.240 | -1.479 | 575.623 | 569.506 | -6.117 |
| keys-dense-all | 1416.553 | 1417.110 | +0.557 | 1538.781 | 1555.913 | +17.133 |
| keys-boundary-all | 776.261 | 798.755 | +22.493 | 863.912 | 917.272 | +53.360 |
| direct-absent | 0.683 | 0.549 | -0.135 | 11.924 | 0.725 | -11.200 |
| callsite-signature-absent | 0.728 | 0.716 | -0.012 | 21.675 | 6.217 | -15.458 |
| callsite-prefix-absent | 0.789 | 0.757 | -0.032 | 23.904 | 9.215 | -14.689 |
| return-type-absent | 0.754 | 0.781 | +0.026 | 30.314 | 33.922 | +3.608 |
| annotation-absent | 0.728 | 0.724 | -0.004 | 12.441 | 13.194 | +0.753 |
| annotation-space-boundary | 33.676 | 32.491 | -1.185 | 76.142 | 73.585 | -2.557 |
| indexed-tostring-absent | 0.719 | 0.701 | -0.018 | 19.918 | 18.646 | -1.272 |
| annotation-present | 53.538 | 53.147 | -0.391 | 102.324 | 92.845 | -9.479 |
| annotation-rendered-atoms | 10.449 | 10.551 | +0.101 | 36.883 | 49.871 | +12.988 |

Cumulative results against original #182 on the same annotated fixture:

| Case | Original P50 ms | Candidate P50 ms | Delta ms | Original P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| keys-business-absent | 232.821 | 5.517 | -227.305 | 331.478 | 30.140 | -301.339 |
| keys-targeted-all | 483.359 | 461.240 | -22.119 | 627.741 | 569.506 | -58.235 |
| keys-dense-all | 1446.912 | 1417.110 | -29.801 | 1561.622 | 1555.913 | -5.709 |
| keys-boundary-all | 807.351 | 798.755 | -8.597 | 918.693 | 917.272 | -1.421 |
| direct-absent | 0.409 | 0.549 | +0.139 | 0.522 | 0.725 | +0.202 |
| callsite-signature-absent | 39.334 | 0.716 | -38.618 | 113.629 | 6.217 | -107.412 |
| callsite-prefix-absent | 21.932 | 0.757 | -21.175 | 87.575 | 9.215 | -78.360 |
| return-type-absent | 4.022 | 0.781 | -3.241 | 47.456 | 33.922 | -13.534 |
| annotation-absent | 35.593 | 0.724 | -34.868 | 80.019 | 13.194 | -66.825 |
| annotation-space-boundary | 33.045 | 32.491 | -0.555 | 66.426 | 73.585 | +7.159 |
| indexed-tostring-absent | 0.603 | 0.701 | +0.097 | 24.108 | 18.646 | -5.463 |
| annotation-present | 55.230 | 53.147 | -2.083 | 96.653 | 92.845 | -3.808 |
| annotation-rendered-atoms | 10.675 | 10.551 | -0.124 | 44.343 | 49.871 | +5.528 |

| Run | Query window s | Harness wall s | Harness CPU s | Lifetime CPU s | Lifetime peak RSS MiB |
|---|---:|---:|---:|---:|---:|
| original A | 65.165 | 71.890 | 335.000 | 339.260 | 2854.672 |
| 044 A | 56.514 | 62.487 | 291.980 | 296.180 | 2875.922 |
| 045 A | 56.655 | 62.720 | 292.500 | 296.712 | 2849.688 |
| 045 B | 56.793 | 62.833 | 292.810 | 296.986 | 2863.500 |
| 044 B | 56.661 | 62.598 | 290.840 | 295.030 | 2946.438 |
| original B | 65.194 | 72.006 | 334.070 | 338.280 | 2936.500 |

Incremental CPU A/B +0.520/+1.970 s (+0.18%/+0.68%); RSS -26.234/-82.938 MiB
(-0.91%/-2.81%). Cumulative CPU -42.500/-41.260 s (-12.69%/-12.35%); RSS
-4.984/-73.000 MiB (-0.17%/-2.49%). Every paired CPU/RSS boundary satisfies+5%
against these matching comparators. CPU includes warmup/validation; RSS is process
lifetime including load/C4 readiness. No pipeline E2E, construction/loading,
cold-cache or accepted pre-regression recovery is established.

**Variability and tradeoffs:** candidate business per-run P50 5.438–5.517 ms,
P95 18.591–34.624 ms; direct-indexed P50 0.541–0.552 ms, P95 0.658–0.787 ms.
All other run ranges remain in JSON. Only two repeats: no confidence intervals
or saturation evidence. The target routing control P95 improves by11.200 ms
against044, but incremental business P95+14.114 ms and boundary P95+53.360 ms
worsen; unchanged broad-query paths can still experience scheduling contention.
Cumulative direct-indexed P50/P95 +0.139/+0.202 ms, Annotation space-boundary
P95+7.159 ms and rendered-atoms P95+5.528 ms remain regressions. Do not hide these
using pooled slow-case gains, small percentages or resource savings. The eager
serial proof cost is bounded/cancellable, not assumed zero.

**Validation:** the production candidate passed160 Cypher,120 explore and42
storage library tests without a fixture override (fixture-gated tests skip in
that mode), workspace/all-target/all-feature Clippy with warnings denied, format
and diff checks. Fourteen targeted signature/descriptor tests also passed against
the new real annotation-bearing Tika shard. The final test-only heterogeneous
source addition then passed all161 Cypher library tests, all11 signature tests
on the real annotated Tika fixture, workspace Clippy, formatting and diff checks.

**Decision:** retain the verified routing benefit and all correctness protections,
as a positive intermediate increment, not all-case performance acceptance. The
cumulative integration preserves material slow-search gains and satisfies the
paired resource limits on this workload, but mixed P95s and the separate historical
Attempt042 RSS+5.96% limitation remain. Do not spend additional stabilization runs
on tiny controls, expand allowances or claim pre-regression recovery. Hosted
correctness/completion/OOM CI must independently pass on the pushed head.

### 2026-10-26 - Attempt 046: Check Annotation property names before literal arena searches

**Hypothesis/review:** review of045 identified unnecessary full-arena scans before
the common indexed CallSite schedule. A direct Annotation property whose key is
absent from the sorted dictionary cannot match. Check that structural condition
first, including whole AND/OR subtrees, before any literal arena proof. Both the
batched and general schedule share the preflight through `annotation::cannot_match`.
Preserve built-ins, type fallback, open-ended `keys(n)` leaves and cross-graph
identities. Do not confuse a CallSite bitmap with Annotation key coverage.

**Identity:** parent `131b80c4de00bbf760db7ecd475fc2914d2ffda7`; candidate is the
commit containing this record. Parent release SHA is in045. The rejected prototype
release SHA is `5b9f181092da59ca2ff4dd8414aa095c2c90e0a406cbba04c5b2a15098d3db02`;
the corrected candidate identity is recorded with the final results below.
No cross-stage memo-retention or indexed-toString bitmap change is bundled here.
Those independent optional optimizations remain separate proposals, not claimed
benefits. Common missing-key paths now avoid literal memo consumption altogether.

**Protocol:** `/tmp/graphite-181-integration-wM3kwK/protocol-key-presence.md`,
declared before measurement; fixed13case catalog, same12distinct real annotated
graphs as044/045, every request spans all12graphs, C4 closed-loop, Rayon/admission4,
2warmup+20measured rounds/worker, full-body consumption and complete-response hash
oracle. ABBA directories `key-{base,candidate}-{a,b}` retain every sample/body and
resource log; `key-comparison.json` retains all per-run ranges. Nearest-rank P50/P95
are repeated requests within each case,80samples/case/run,160/revision. This is a
single bounded regression check for the review fix, not repeated fast-control
stabilization. The review's copied-core fixture timings are not acceptance evidence.

**Correctness:**10 Annotation tests passed, including zero-slot memo sentinels that
would panic if a missing-key proof attempted any literal lookup. They cover nested
AND/OR, empty literals, null conversion, numeric and IN-list predicates, key-present
Annotation matches, built-in/synthetic/from_keys distinctions, cancellation and
heterogeneous-source LIMIT/provenance against an independent generic executor.
All162 Cypher,120 explore and42 storage library tests passed without overrides;
14 targeted signature/descriptor tests passed with the real annotation-bearing
Tika fixture. Workspace/all-target/all-feature Clippy with warnings denied, fmt
and diff checks passed before measurement; no compilation overlapped load runs.

**Rejected prototype / correctness discovery:** after the checks above, independent
review identified a new interaction with inherited lossy `coalesce` extraction:
`coalesce(n.absent_attribute, 'Marker') CONTAINS 'Marker' OR
n.caller_class CONTAINS 'MissingAtom'` can still match through its fallback.
The parent may retain Generic evaluation due to the second dynamic property;
the new key proof plus literal proof can instead prune both OR branches. The
prototype is rejected, not accepted on its passing existing tests. `key-base-a`
completed and `key-candidate-a` was deliberately interrupted by SIGINT; logs and
partial failures remain, with no latency/resource acceptance claim from either.
No prototype production changes were pushed. Corrected pushdown eligibility and
an explicit regression must precede the fresh `protocol-key-safe.md` ABBA run;
all original samples remain separate and no post-hoc favorable pooling is allowed.

The regression was reproduced as optimized `[]` versus independently evaluated
and hardcoded `[0,1]`; exact failure output is in
`coalesce-prototype-failure.txt`. Corrected `property_operand` retains only NULL
fallbacks, or empty strings when the actual predicate requires a nonempty literal.
All fallback arguments and nested wrappers are checked; unsafe alternatives use
the existing generic evaluator. Regex must first have a nonempty required literal;
numeric/member collectors already require bare properties. No existing feature is
disabled. Safe empty-fallback/nonempty-term plans remain optimized.

Corrected candidate SHA-256:
`9fa30c65943607e5e119ab58e728ec026f55d1a07f1e03713f093a41a53db78e`.
Independent review approved the corrected guard. Twelve Annotation tests include
25 coalesce AST/plan/execution cases; all164 Cypher,120 explore and42 storage lib
tests then passed, plus14 targeted signature/descriptor tests on annotated real
Tika, workspace Clippy, fmt and diff checks. Saved binary hash matches a rebuild
after final edits. Fresh `key-safe-{base,candidate}-{a,b}` runs use the unchanged
catalog and settings under `protocol-key-safe.md`; no prototype data is included.
The frozen load catalog does not exercise the intentionally corrected unsafe
fallback shapes, so no performance claim is made for their generic fallback.

All4,160 measured and416 warmup requests succeeded with identical complete
parsed-response hashes. Evidence is in `key-safe-comparison.json`, each fresh
run's `resource.json`, and all retained load bodies/samples. No aborted prototype
observations enter these statistics.

| Case | Parent P50 ms | Candidate P50 ms | Delta ms | Parent P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| keys-business-absent | 4.798 | 5.326 | +0.527 | 37.916 | 31.309 | -6.607 |
| keys-targeted-all | 461.441 | 465.373 | +3.932 | 566.318 | 557.518 | -8.800 |
| keys-dense-all | 1404.834 | 1396.899 | -7.935 | 1523.337 | 1516.754 | -6.583 |
| keys-boundary-all | 780.248 | 790.138 | +9.890 | 883.402 | 879.469 | -3.933 |
| direct-absent | 0.584 | 0.418 | -0.166 | 0.745 | 0.536 | -0.209 |
| callsite-signature-absent | 0.757 | 0.847 | +0.090 | 11.485 | 37.216 | +25.731 |
| callsite-prefix-absent | 0.791 | 0.795 | +0.005 | 14.255 | 35.046 | +20.791 |
| return-type-absent | 0.804 | 0.837 | +0.033 | 6.426 | 14.999 | +8.574 |
| annotation-absent | 0.819 | 0.751 | -0.068 | 8.359 | 6.309 | -2.050 |
| annotation-space-boundary | 32.937 | 33.055 | +0.118 | 71.540 | 74.987 | +3.447 |
| indexed-tostring-absent | 0.747 | 0.568 | -0.178 | 15.267 | 5.208 | -10.059 |
| annotation-present | 53.492 | 53.831 | +0.339 | 95.979 | 96.338 | +0.359 |
| annotation-rendered-atoms | 10.618 | 10.950 | +0.332 | 39.988 | 46.130 | +6.142 |

| Run | Query window s | Harness wall s | Harness CPU s | Lifetime CPU s | Lifetime peak RSS MiB |
|---|---:|---:|---:|---:|---:|
| base-a | 56.229 | 62.172 | 291.470 | 295.649 | 2867.969 |
| candidate-a | 56.494 | 62.400 | 292.420 | 296.704 | 2920.453 |
| candidate-b | 56.230 | 62.275 | 292.640 | 296.827 | 2829.922 |
| base-b | 56.372 | 62.305 | 291.440 | 295.610 | 2910.438 |

CPU A/B +0.950/+1.200 s (+0.33%/+0.41%); RSS +52.484/-80.516 MiB
(+1.83%/-2.77%). Each paired CPU and RSS remains within+5% versus131b80c4.
CPU includes warmup/validation; RSS includes graph loading/C4 readiness. Query
window/harness durations have mixed signs, not pipeline E2E evidence. No loading,
construction, cold-cache, unsafe-coalesce timing or pre-regression recovery claim.

**Tradeoffs/uncertainty:** direct-indexed P50/P95 drop0.166/0.209 ms; this tiny
absolute control benefit is not a material broad-workload speedup claim. Missing
dynamic-key tests independently prove avoided arena access without timings.
Slow-case P95s improve3.933–8.800 ms, but their P50s are mixed. CallSite signature
P95+25.731 ms, prefix P95+20.791 ms, Return P95+8.574 ms, Annotation boundary
P95+3.447 ms and rendered-atoms P95+6.142 ms regress. No causal attribution to
unchanged paths is asserted from this concurrent mixed workload. All per-run
ranges remain in JSON; two runs are not confidence intervals or saturation proof.

**Decision:** retain the reviewed structural work reduction and its necessary
coalesce correctness guard as an intermediate candidate. The resource limits pass
against this parent, but the mixed concurrent tails prevent all-case performance
acceptance. This does not erase Attempts042–045, compound unmatched percentages,
or certify recovery against the accepted pre-regression baseline. No further
stabilization or optional bitmap/memo optimization is inferred from these numbers.
Fresh remote CI is required for the new commit; the preceding131b80c4's six green
checks and complete correctness/OOM artifact do not certify this head.

### 2026-11-03 - Attempt 047: Stop scalar WITH filters after enough accepted rows

**Hypothesis:** the real64 scalar WITH/filter/LIMIT query projects every CallSite
before filtering and returning 200 rows. For a proven total scalar projection,
evaluate the original projected predicate during streaming and count only accepted
rows toward the existing LIMIT/probe budget. Restrict eligibility to a single
CallSite match, total built-in scalar properties, unique ordinary aliases,
`alias IS NOT NULL`, plain alias RETURN and a trailing nonnegative literal LIMIT.
Aggregation, DISTINCT, sorting, extra clauses, volatile/error-capable expressions
and ambiguous aliases retain their existing execution paths. This is an AST
optimization, not a query-text or benchmark-case special case.

**Identity:** parent `6d8d7cf1be17ee2aea665351a399186930e8e981`; its production
Rust sources match `3a127f70cdfdd74754f2ef05f3b0d318f65f038f`, whose frozen release
binary SHA-256 is
`e0d1bc183a0e81d1c287e2b1cea2fc2d2b16b7344c326371959db029e097929f`.
Accepted feature baseline is main `a5c96f71de349ac5aabd5fbcdb5ba6345a14e4ff`,
binary SHA-256 `d792f4587c357f3b04b48fec16ac7eb72042b10d5d48d831bf61c93a51d7a5b6`.
Candidate is the commit containing this attempt. Source revision and frozen
release hash must be recorded before measurement; no performance result is
inferred from the correctness checks below.

**Protocol:** unchanged trusted a5c96f71 native controller and fixed 73-case
catalog; each measured request targets all 64 real JAR graphs. Use the exact same
historical saved graph files in every arm, manifest SHA-256
`5fe9bc158351962fb46c57083bb0a33788bb34b24fc5b4c8c31defeeb8a8b177`, with
1,408-file inventory SHA-256
`e81d726dc213c454da5fca10727f809ff2d12efe5e605e4cca553d0b7658f978`.
One oracle and two warmups per case, 20 pressure samples at concurrency four;
the unchanged controller additionally takes 40 isolated samples at concurrency
one for cases below its 100 ms p50 threshold. Consume complete HTTP responses,
validate every result and retain all bodies, failures and samples. Compare parent
then candidate for attribution, and main then candidate for cumulative results.
Do not pool these different-baseline pairs or select a favorable run.

The external protocol in `/tmp/graphite-js-artifact-validation/attempt047/`
will freeze commands, binaries and controls before execution. A separately
verified read-only cache helper must hold the same fixture pages resident for
all arms; if that fails, report the missing control rather than claiming matched
warm-cache measurements. No compilation or other validation load overlaps the
measurements. The controller-only Darwin wait4 observer supplies kernel lifetime
CPU and peak RSS, with unchanged server children; existing sampled phase
observations remain explicitly weaker than exact phase measurements. Report
per-case p50/p95 and absolute millisecond differences before percentages, loading
readiness and complete request boundaries, and CPU/RSS separately. Keep all prior
confounded and uncontrolled-cache runs as historical observations, not comparable
performance baselines for this controlled run.

**Correctness before measurement:** six focused tests verify eligibility,
hardcoded result order and duplicate values, cross-graph provenance, null rejection,
zero/exact/over limits, HTTP extra-row probing, injected result caps, empty results,
late errors and ineligible aggregate/sort/DISTINCT fallbacks. Cancellation and
expired deadlines are checked at LIMIT zero and one; long rejected prefixes still
poll cancellation. An independent generic pipeline and deterministic property
access counts check result equivalence and avoided work without synthetic timings.
All 595 workspace tests passed (one existing ignored test); workspace/all-target/
all-feature Clippy with warnings denied, formatting and diff checks passed.

**Tradeoffs/limits:** this is a query-only experiment. Historical fixtures do not
prove current frontend build/save performance. Darwin lifetime resources do not
prove independent per-operation bounds or Linux OOM behavior. Twenty concurrent
samples make p95 the second-largest observation; retain the full distribution
and do not present this as precise tail estimation or saturation evidence.

**Decision:** candidate pending independent review and real64 measurements.
Correctness and deterministic work reduction alone do not establish performance
acceptance. Fresh final-revision correctness/completion/OOM CI remains required.

**Measured candidate:** `d27e054c7f39edb1ec0f7c837fc18331f63c63f4`, release
SHA-256 `3a78fa0c4658dec52c19fe8dd7afa736d614a2eadd3f294584bc86032b7b6e0d`.
Independent review found no concrete semantic defect. A subsequent correctness
replay passed 52 checks on both real Next/React applications: complete saved node
and relationship results, application operations, and changed WITH/filter HTTP
queries against both the parent and an independent generic pipeline. All servers
and validation work stopped before measurement.

**Execution/evidence:** the two predeclared pairs completed without errors;
all 1,408 files remained byte-identical. One verified cache helper held all
647,282 fixture pages resident across the four arms and released every mapping
and lock afterward. Kernel wait4 records joined to all eight independently
observed production server PIDs. Each pair passed all eight trusted controller
checks; all 17,356 complete request bodies matched their own and cross-revision
oracles, with zero scope, sample-count or percentile-recomputation errors.
Each unoptimized arm issued 4,319 requests and each optimized arm 4,359:
the unchanged controller adds 40 isolated samples once the filter case falls
below its 100 ms selection threshold. This difference was declared before the
run. Raw evidence is in `attempt047/run`; complete separate analyses and every
positive delta are retained in `attempt047-analysis` under the validation root.

**Parent attribution (3a127f70 to d27e054c):**

| Case | Base P50 ms | Candidate P50 ms | Delta ms | Base P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| WITH filter | 2927.137 | 0.500 | -2926.636 | 3450.237 | 0.570 | -3449.667 |
| Sort | 2515.344 | 2467.353 | -47.991 | 2559.821 | 2519.551 | -40.270 |
| Descending sort | 2606.854 | 2558.498 | -48.356 | 2661.498 | 2619.791 | -41.707 |
| Collect | 2004.158 | 1896.134 | -108.023 | 2150.299 | 1976.447 | -173.851 |
| WITH aggregate | 671.527 | 652.149 | -19.378 | 697.742 | 669.425 | -28.317 |
| Group count | 352.217 | 324.610 | -27.607 | 374.336 | 336.024 | -38.312 |
| Distinct | 315.595 | 285.892 | -29.702 | 346.102 | 297.487 | -48.615 |

**Cumulative main comparison (a5c96f71 to d27e054c):**

| Case | Base P50 ms | Candidate P50 ms | Delta ms | Base P95 ms | Candidate P95 ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| WITH filter | 2706.350 | 0.467 | -2705.883 | 3381.610 | 0.580 | -3381.029 |
| Sort | 2454.534 | 2647.910 | +193.376 | 2564.151 | 2839.790 | +275.638 |
| Descending sort | 2547.118 | 2739.374 | +192.256 | 2593.889 | 2840.789 | +246.900 |
| Collect | 1918.783 | 2007.168 | +88.385 | 1985.413 | 2122.977 | +137.564 |
| WITH aggregate | 677.310 | 675.661 | -1.649 | 711.286 | 707.826 | -3.460 |
| Group count | 359.860 | 347.116 | -12.744 | 390.367 | 378.436 | -11.931 |
| Distinct | 320.438 | 299.889 | -20.549 | 384.333 | 330.665 | -53.668 |

| Pair / server | Base lifetime CPU s | Candidate CPU s | Delta s | Base lifetime peak RSS MiB | Candidate RSS MiB | Delta MiB |
|---|---:|---:|---:|---:|---:|---:|
| Parent / primary | 326.675 | 251.331 | -75.344 | 10022.109 | 7047.391 | -2974.719 |
| Parent / capacity recovery | 21.080 | 21.016 | -0.064 | 3384.125 | 4187.406 | +803.281 |
| Main / primary | 318.986 | 267.109 | -51.877 | 10282.984 | 6414.500 | -3868.484 |
| Main / capacity recovery | 20.682 | 20.973 | +0.291 | 5882.250 | 4006.422 | -1875.828 |

Primary lifetime CPU/RSS decreased in both comparisons; these totals do not
prove independent loading/query operation bounds. Auxiliary lifetime RSS rose
803.281 MiB (+23.74%) against the parent and fell 1,875.828 MiB (-31.89%)
against main. Keep both observations; primary savings do not offset the first
overrun, and neither observation establishes its cause. This auxiliary check
loads all 64 graphs but executes constant `RETURN 1` requests plus validation
errors. It is correctness coverage, not a representative graph-query performance
workload. Both arms have matching replies and final counters; no forced
saturation, timeout or cancellation occurred in these auxiliary requests.

| Pair | Base ready ms | Candidate ready ms | Delta ms | Base pressure-stage ms | Candidate pressure-stage ms | Delta ms |
|---|---:|---:|---:|---:|---:|---:|
| Parent | 22294.405 | 20529.509 | -1764.896 | 60404.625 | 42447.918 | -17956.707 |
| Main | 20212.872 | 19562.033 | -650.839 | 56433.490 | 44924.090 | -11509.400 |

Pressure-stage spans include controller validation/write gaps; they are not
full build/save/query end-to-end measurements or substitutes for p50/p95.
All first-use, isolated and pressure samples remain separate. Sampled loading
RSS increased by 162,152,448 bytes (+5.0016%) in the parent pair and
1,958,002,688 bytes (+60.68%) in the main pair. These are observations from
the existing polling boundary, not independently delimited loading peaks;
they cannot establish resource acceptance. Read-only boundary audit found that
the parent pair's candidate maximum and main pair's baseline maximum were sampled
after registry readiness, so their labels can include first-query work. However,
the main pair's candidate maximum of 5,184,700,416 bytes occurs at least 2.468 s
before registry readiness. That observation survives the boundary audit; it
cannot be removed by relabeling the last sample. Exact lifecycle counters do not
repair the missing exact phase peaks. The separate capacity check also overwrites
its intermediate idle snapshot with the final snapshot; runtime assertions passed,
but that intermediate raw counter snapshot is not retained by the trusted harness.

**Bounded timeline audit:** existing request-cycle windows show that removing the
long filter request changes the mix of overlapping queries. Both optimized arms
have the same cross-round sort overlap pattern, while the second optimized arm's
sort/descending-sort/collect p95 exceeds the first identical binary's by
320.239/220.998/146.530 ms. The slowdown develops around pressure rounds 5–6;
the overlap pattern changes from round 1. Thus the changed overlap alone does not
explain the difference, and client-cycle windows are not server admission times.
The shared scalar row consumer adds an optional-filter check; sort passes None,
while collect's aggregation loop returns before that per-row branch. Source
similarity does not prove equal generated code or runtime cost. The audit retains
all request vectors and is not a new performance run or causal exoneration.

**Decision after measurement:** retain the independently verified reduction in
work and large filter-query latency improvement as a positive intermediate
candidate, not cumulative acceptance. The main comparison still has materially
higher sort/descending-sort/collect p50 and p95, despite lower total CPU, peak
RSS and pressure-stage time. All smaller positive deltas also remain recorded.
Do not pool the two pairs, offset adverse metrics, infer causation from one
ordered comparison or repeat runs to choose a favorable statistic. Per-operation
resources, current construction/build/save coverage and final Linux CI remain
unverified. No new PR or no-regression claim follows from this experiment.

### 2026-11-03 - Attempt 048: Specialize filtered and ordinary row consumers

**Hypothesis:** release disassembly of047 confirms that ordinary sorted queries
still execute two pointer loads and a null branch per projected row, despite
passing no projected filter. Select a const-generic filtered/unfiltered consumer
once per query so the ordinary loop has no new per-row filter check. Preserve
047's eligibility proof, predicate evaluation, accepted-row counting, probing,
errors and cancellation. This does not change the sort algorithm, aggregation,
storage schema or loading behavior, and does not presume to explain collect or
the difference between047's two runs of the same optimized binary.

**Identity:** parent `6b95214980263c509170e9c3f317877bab81b7b6`, whose production
code is047's `d27e054c`; accepted main remains
`a5c96f71de349ac5aabd5fbcdb5ba6345a14e4ff`. Candidate is the commit containing
this record. The precommit release binary SHA-256 is
`0b1832b411155522da79ce4ac2c11ad1d9dbf85b58347c685d03c5459aeb09f3`;
final committed-source/binary identity must be verified before measurement.

**Correctness and compiled evidence:** all233 Cypher unit tests and six focused
filter tests passed, with strict module/all-target/all-feature Clippy, formatting
and diff checks. The optional Java fixture was unavailable, not newly exercised.
Independent review checked all six call sites: the sole true specialization is
guarded by a present predicate; all false callers pass None. The release ordinary
consumer now branches directly from projection to bounded ordering without the
filter loads/check/evaluator block. The filtered consumer retains tick and
predicate evaluation. The ordinary closure shrinks from2216 to2004 bytes, while
the complete executable grows18208 bytes (+0.190%) and its text segment grows
16384 bytes. Code-size/cache tradeoffs remain subject to real workload checks.
Exact symbols, disassembly, binary hashes and call sites are retained under
`/tmp/graphite-js-artifact-validation/attempt048-disassembly/`.

Full workspace validation reported595 passing tests and one existing ignored
test; optional external-Java fixture bodies remain unavailable. Strict workspace
all-target/all-feature Clippy passed. Preserve the first workspace failure:
`prepare::tests::root_owned_policy_cannot_follow_source_or_trusted_symlink_parents`
received filesystem `EINVAL` from fixture `create_dir_all`, before the symlink
assertion. That source is identical to main. The original test executable passed
both the focused test and the concurrent benchmark module, and the subsequent
full workspace run passed without edits. This establishes current coverage but
does not identify or claim to fix the first filesystem failure. The original
log and subsequent logs remain under `attempt048-workspace-tests*.log` and
`attempt048-prepare-*.log`; independent Linux coverage is still required.

**Protocol before measurement:** preserve the trusted main controller, all73
real64 cases, original complete-response checks, concurrency and sampling rules.
Use the separate Linux environment for the full trusted current-revision JVM
build/save/readback and native correctness/OOM pipeline, retaining4 GiB JAR heaps
and every failure. Existing2 GiB VMs cannot host that pipeline; the dedicated
24 GiB/4CPU environment is separate and does not raise any JVM heap ceiling.
Freeze exact product/controller identities, input provenance and full commands
before launch; exercise environment and producer/consumer handoff first. Linux
correctness evidence does not itself establish performance recovery. Any separate
parent-relative and accepted-main performance comparison must declare matched
real persisted inputs, cache state, boundaries and resources before measurement;
neither047's Darwin timings nor compiler output substitutes for that comparison.

**Decision:** experimental candidate pending full verification and representative
multi-graph measurements. Removing confirmed instructions is not a measured
latency benefit, and existing047 regressions and resource gaps remain open.

**Measured result (`b18d6fd0`):** The unchanged main controller completed on
Linux arm64. Both arms built, saved and read back all 64 shards and the whole
Tika, Hive and Kotlin compiler JARs. All 14 heap receipts recorded 4 GiB,
all OOM counters stayed zero, and all 8,518 complete native responses matched
across 73 cases. The candidate Linux workspace reported 595 passes and one
existing ignored test; strict Clippy passed. External fixture-dependent test
bodies were not counted as newly exercised. The two actual JMH archives had
identical uncompressed contents for all 31,722 entries; only ZIP timestamps
differed. Real64 construction was 224,118 → 228,136 ms and registry readiness
26,099 → 27,204 ms, one fresh-build observation per arm with uncontrolled file
residency. These are observations, not a resource or causal conclusion.

The supplemental fixed-input comparison used the same main-produced files for
both releases: 64 graphs, 1,408 files, 10,591,394,466 bytes, manifest SHA-256
`de82420c4a0f23bfcfc1260b55ecf27804664bfe4ab939c966f33a57d168997f`.
The main and candidate Linux binary hashes were `f29f5a153598756f7b3b6ee89a6d6b7154282997d5dd883f215c7885f1c27304`
and `ac97a3456c6ed2da23457740bc745fe55fb5aba5c9dccee8be58dea9c59208c5`.
One cache holder kept all 2,586,606 pages resident before and after each arm.
The predeclared order was AB / BA / AB. Each fresh server ran all 73 global
queries: one oracle, two warmups and twenty pressure requests per case at four
workers. All 10,074 complete responses matched the trusted baseline. The derived
resource driver used the trusted request and validation code; it excluded the
variable-count isolated and separate capacity stages. Those remained covered
by the original trusted run. This is a warm-filesystem comparison, not a
measurement of cold disk access or every case's independent resource demand.

| Pair | Load CPU s: main → candidate | Load RSS MiB: main → candidate | Mixed query CPU s: main → candidate | Mixed query RSS MiB: main → candidate |
|---|---:|---:|---:|---:|
| AB | 27.826 → 26.203 | 6,214.28 → 6,211.34 | 264.518 → 194.270 | 12,076.94 → 8,872.56 |
| BA | 29.704 → 29.448 | 6,216.33 → 6,215.67 | 267.341 → 195.359 | 11,729.80 → 9,155.10 |
| AB | 29.338 → 29.910 | 6,212.50 → 6,215.28 | 266.884 → 196.768 | 11,963.80 → 9,142.09 |

Each resource comparison was within the 5% limit. CPU is user + system time
for the exclusive server cgroup; RSS is the kernel-accounted process high-water
mark. Loading ends after validated readiness and a confirmed freeze, before any
query. The HWM was reset there and checked again after final result consumption.
Background work and the boundary gaps are included. The observation process and
query driver ran outside the measured cgroup. This does not establish exact
physical page-table peaks or JVM construction CPU/RSS.

For pressure latency, use nearest-rank percentiles of the twenty complete
requests for each case/arm. Report the median of the three paired deltas with
their full range; do not pool cases. Filter p95 fell by 3,075.5 ms (reductions
3,026.3–3,111.3 ms). Ascending sort improved in every pair. Collect p95 had
mixed deltas: median −10.2 ms, range −27.9 to +46.4 ms. Two adverse results
repeated: `shape-count-traversal` p95 was 172.7 → 202.6, 173.7 → 205.8 and
192.2 → 201.8 ms; `schema-relationship-histogram` p50 was 118.5 → 134.5,
119.5 → 138.7 and 136.2 → 140.9 ms. Do not attribute those differences to the
removed filter branch: both queries use the partitioned edge scan, which has
identical source in the two releases. All cases, adverse deltas, raw samples
and failures are retained under `/private/tmp/graphite-js-linux-acceptance/`
(`resume01` and `resource-results-b18-01`). The initial user-interrupted run
stopped in preparation and supplied no timing samples.

**Decision:** retain the specialized consumer and verified filtered-query gain;
this exact candidate passes correctness and the measured mixed-load resource
limits. The two repeatable latency regressions still preclude cumulative
acceptance. Removing work in their shared edge scan is the next hypothesis.

### 2026-11-03 - Attempt 049: Skip the empty prefix of the hop target-tag table

**Trigger and hypothesis:** Traversal count and the relationship histogram both
partition one-hop matches by source tag, raw edge label and target tag. The
sweep builds a byte table indexed by target node ID. With sparse global IDs,
it writes `NO_TAG` over all positions below the first possible target before
examining any edges. This work is present on both main and 048; identifying it
is not evidence that 048 caused the observed latency differences.

On the actual 64 Java shards from the Linux run, the sum of node capacities is
679,587,444, while the populated intervals contain exactly 19,438,199 IDs.
All tag lists are strictly increasing, and the last populated ID in each shard
is its capacity minus one. Thus trimming just the leading gap eliminates
660,149,245 bytes (97.14%) of logical scratch initialization for a full sweep.
This is a property of the input data, not a measured RSS or latency delta.
For example, the last Kotlin shard has capacity 19,438,200 but its first node
ID is 19,235,118. The manifest and unmodified graph-file inventory are the same
as in the measured 048 comparison.

**Change:** Start the temporary table at the lowest first ID among the target
lists when their persisted order is known to be nondecreasing. A lower ID
cannot match. Any unsorted target list retains the original zero-based range.
The upper bound, assignment order for overlapping/duplicate IDs, gaps,
relationship bits, traversal direction, representative-edge selection,
provenance, weights and cancellation checks remain unchanged. The table is
still per query; there is no persistent cache or loading work.

**Identity and protocol:** Parent `f5e241a7` retains the 048 native implementation
and the separate JavaScript numeric literal fix `42031d8d`. Main/trusted baseline
is `a5c96f71de349ac5aabd5fbcdb5ba6345a14e4ff`. The experimental candidate is the
commit containing this record. Freeze its exact commit/tree/binary identity
before measuring. Use the same locked Linux environment, 64 main-produced
filesets, fixed 73-case oracle and complete responses, concurrency four, and
fresh-process AB / BA / AB pairs against main with verified file residency.
Retain every sample, failure and adverse metric. Compare count-traversal and
relationship-histogram first, then report every case separately, including the
other slow cases. Check loading and mixed-query CPU and kernel-accounted process
RSS independently in each pair. The native suite and full JVM correctness/OOM
controller remain separate; no single-graph performance measurements.

**Decision before measurement:** candidate only. Reduced logical initialization
is verified from the inputs; its practical benefit and final acceptance are open.

**Correctness before measurement:** 598 default workspace tests passed, one
existing test was ignored, and strict workspace Clippy/formatting checks passed.
All 30 partition tests passed with the CI core-JAR graph (27,904 nodes, 1,671
annotations). They exercise the generic oracle, reversed type-index order,
representative edge positions, counts and provenance across two graphs. The new
tests also cover gaps, overlapping/duplicate IDs, empty lists, malformed upper
bounds and the zero-based fallback for unsorted indices. A prior test build had
a test-only comparison type error, corrected before execution. A run with the
CRUD graph passed the new tests but failed two pre-existing assertions requiring
annotation nodes; that graph contains none. The failure is retained and the
fixture-enabled result above uses the intended JVM graph, without weakening
those assertions. These tests are correctness evidence only.

**Measured result (`8f11662d`):** The Linux CLI SHA-256 was
`2e54a43d0458499144644c92f95538d3fddb4a59276da7e0e6c5c314a6fb2d8d`, built from an empty target.
The initial transport attempts failed before building the candidate (ambiguous
cached Rust libraries, a stale copied binary, and a missing transitive dependency
in a direct rustc link). They supplied no performance samples. A clean Cargo
build with locked dependencies verified the committed identity. The real Next
client/server build/save/query checks passed again in all four storage forms.
Another 32 complete HTTP responses matched 048; directed edge counts and histogram
counts/provenance matched independent reads of the saved data. The CRUD client
and server had 85,276 edges combined, and Taskboard had 315,572.

Under the predeclared protocol, all 10,074 requests matched the complete trusted
oracles. The same 2,586,606 pages were resident at every boundary. All samples,
checks and failures remain in `/private/tmp/graphite-js-linux-acceptance/attempt049-resource/`
(plan SHA-256 `1a27584aa0eb162eed3d89c3c619e64524752a87e32942e1987b4c931b70d0ff`).

| Pair | Load CPU s: main → candidate | Load RSS MiB: main → candidate | Mixed query CPU s: main → candidate | Mixed query RSS MiB: main → candidate |
|---|---:|---:|---:|---:|
| AB | 30.808 → 25.962 | 6,213.84 → 6,213.70 | 265.154 → 191.421 | 12,438.39 → 8,918.95 |
| BA | 26.066 → 25.223 | 6,212.63 → 6,216.36 | 263.294 → 196.463 | 12,042.28 → 9,262.23 |
| AB | 26.983 → 26.335 | 6,220.11 → 6,222.61 | 262.885 → 191.449 | 12,284.93 → 9,089.69 |

| Target case | Metric | Pair 1: main → candidate ms | Pair 2: main → candidate ms | Pair 3: main → candidate ms |
|---|---|---:|---:|---:|
| Traversal count | p50 | 125.25 → 83.92 | 124.59 → 84.29 | 135.27 → 83.47 |
| Traversal count | p95 | 159.26 → 130.83 | 183.86 → 128.97 | 170.37 → 129.00 |
| Relationship histogram | p50 | 127.23 → 82.92 | 127.86 → 90.28 | 126.79 → 89.71 |
| Relationship histogram | p95 | 152.82 → 109.74 | 151.03 → 99.61 | 146.58 → 98.88 |

All 12 independent resource comparisons satisfied the 5% limit for loading
and the mixed query workload; both target queries improved on main at p50 and
p95 in every pair. These measurements do not establish single-case CPU/RSS or
JVM construction resource bounds. Other slow queries remain mixed: collect
p95 was 1917.21 → 1976.82, 1932.40 → 2066.05 and 1912.14 → 1859.86 ms;
its median paired delta was +59.60 ms. Sort p50 median deltas were +7.73 and
+32.74 ms (each range includes an improvement), while both sort p95 medians
improved. The largest positive median delta among cases adverse in every pair
was +2.00 ms for the fast dense aliased query's p95 (3.31 → 5.31, 2.91 → 5.51,
3.22 → 3.36 ms). These observations are retained without pooling cases or
selecting a favorable run.

**Decision:** keep the verified reduction in scratch space and the repeatable
latency recovery of the two target cases. This is not blanket acceptance.
Mixed sort results and the positive median collect p95 delta remain explicit.
The collect query reads 5,051,914 call sites; its aggregate finalizer copies an
owned vector and clones surviving values into a second list. That concrete
work is the next hypothesis, not a claim about the cause of run-to-run variation.

### 2026-11-03 - Attempt 050: Consume completed aggregate input buffers

**Hypothesis:** The `collect` pressure case still had a positive median p95
delta in 049. Its input includes all 5,051,914 call sites. Each finished group
owns its vectors, but the finalizer cloned every input `Value` into another
vector before applying the aggregate. `collect` then filtered nulls into a
vector of references and cloned the surviving values again. Remove these copies
at the ownership boundary, without truncating the input, skipping expressions
or assuming that the final list will only be sliced.

**Change:** Take each per-aggregate vector from the consumed group. The
unweighted and DISTINCT `collect` paths retain non-null values in encounter
order and move the resulting vector into the list. Shrinking it avoids holding
millions of unused slots when null filtering or DISTINCT removed most inputs;
that operation can reallocate, so net latency/RSS must be measured. DISTINCT
still deduplicates by the original keys before aggregate evaluation. Other
aggregates use the existing functions, and weighted non-DISTINCT dispatch,
including its errors, is unchanged. Input evaluation, row weights, group order,
provenance and cancellation points are unchanged.

**Verification:** 601 default workspace tests passed (one existing ignored),
with strict workspace Clippy, formatting and diff checks. All six targeted
WITH-prefix/aggregation tests passed on the CI JVM core fixture, including the
real two-source collect slice against the generic path. Literal oracles cover
`[2, null, 2, 1]` with collect, DISTINCT and counts; empty input with/without a
group; and weighted DISTINCT/unsupported weighted non-DISTINCT behavior.

**Identity and protocol before measurement:** Parent `5ecf8836`, whose native
production code is 049's `8f11662d`; accepted main remains `a5c96f71`. Candidate
is the commit containing this record. Reuse the verified Linux real64 manifest
and oracle described in 048/049. Freeze exact binaries, source trees and the
plan before execution. Use AB / BA / AB pairs vs main with fresh processes,
verified pinned residency around each arm, four workers and all 73 cases
(first-use, two warmups, twenty pressure samples each). Preserve all raw samples
and failures. Report per-case p50/p95 and median/range of the three paired
deltas; do not pool cases. Prioritize collect p95 while retaining both sort
directions, the earlier filter/edge-scan improvements and all adverse cases.
Verify the independent 5% CPU/RSS limits separately for loading and the fixed
mixed-query workload in each pair. No single-graph performance measurements.

**Decision before measurement:** experimental candidate. Eliminating confirmed
copies does not establish a latency or RSS gain; final exact-head correctness
and the full trusted Linux/CI gate are separate requirements.

**Measured result (`5a608699`):** The clean Linux CLI SHA-256 is
`413154b24907230d46c10ff6c677a83bd0feffddbc591f389ff7866a86c3603f`.
Both real applications passed build/save/query in all four forms. A separate
replay compared 28 complete aggregate HTTP responses with 049 and with the
saved node records; list order, DISTINCT, null/empty results, per-graph counts
and provenance matched. The 64-graph comparison passed all 10,074 complete
response checks. Raw samples and all adverse cases are retained in
`/private/tmp/graphite-js-linux-acceptance/attempt050-resource/` (plan
`cf3f56a2b3cf71c98ea23182559e469d0b65c37031c1d8649d4cc54f7bca3cee`).

| Pair | Load CPU s: main → candidate | Load RSS MiB: main → candidate | Mixed query CPU s: main → candidate | Mixed query RSS MiB: main → candidate |
|---|---:|---:|---:|---:|
| AB | 25.686 → 25.584 | 6,221.30 → 6,211.59 | 260.672 → 188.957 | 12,858.19 → 9,002.83 |
| BA | 24.518 → 25.509 | 6,211.27 → 6,209.81 | 260.221 → 190.007 | 11,991.39 → 8,896.49 |
| AB | **26.283 → 27.793** | 6,222.02 → 6,212.16 | 262.441 → 196.643 | 11,900.53 → 8,861.71 |

Collect p95 decreased by 29.23–169.52 ms in all three pairs (median decrease
57.61 ms); p50 decreased by 13.27–43.52 ms. The filter and both edge scans
retained their p50/p95 improvements on main in every pair. Sort p50 was higher
in every pair: median +12.82 ms ascending (range +4.80 to +47.74), +43.16 ms
descending (+34.14 to +81.48). Ascending p95 decreased by 20.39–51.70 ms;
descending p95 remained mixed (median +9.75 ms). Group-count p95 increased by
4.02–18.72 ms. No query or pair is pooled or discarded.

**Decision:** retain the ownership change as a positive increment; do not accept
the cumulative candidate. In the last pair loading CPU increased by 1.510 s
(+5.745%), above the independent 5% ceiling. Neither lower query resources nor
other pairs offset this. The loader source did not change in this attempt;
the measurement alone does not establish a cause. Two concrete remaining
opportunities are the reverse-CSR builder's full-size cursor copy/empty-ID scans
and the ordered projection's repeated evaluation of the same scalar property.

### 2026-11-03 - Attempt 051: Build reverse CSR over occupied ranges

**Trigger and hypothesis:** 050 exceeded main's loading CPU by 5.745% in one
of three fixed pairs. The measured loader built a complete second copy of the
reverse offset array to use as write cursors. Across the canonical 64 inputs
that is 2,718,350,032 bytes copied in aggregate, up to 77,752,804 bytes for one
graph. These are logical byte counts, not an RSS peak or a timing claim.

**Change:** Count degrees at destination index + 1, using the occupied range
of destinations in the actual forward CSR. Initialize those offset slots as
write cursors; advancing each cursor during the ordered fill leaves its final
exclusive end in place. The untouched leading offsets remain zero and the
trailing offsets equal the edge count. Use the monotone forward offsets to skip
empty source prefixes/suffixes, without assuming that a type index describes
all edges. The result retains the full public offset length, ascending source
order, repeated/self edges and their raw labels. There is no persisted-format
change, additional cache or deferred query work.

**Correctness:** 605 default workspace tests passed, one existing ignored;
strict workspace Clippy and formatting passed. Against the CI core graph all
134 storage tests passed. An independent stable-sort inversion checked every
offset, predecessor and label on a late Kotlin compiler shard with 19,438,200
CSR rows and 223,904 edges. The shard's BV inputs/labels matched the current
fixture; its `forward.properties` differed only in the declaration binding.
Small oracles also cover empty graphs, sparse prefix/interior/trailing rows,
self edges, duplicates, both capacity bounds and invalid inputs. None of these
single-graph checks supplies performance evidence.

**Protocol:** Parent `75be740f`, native production code `5a608699`; candidate
is the commit containing this record. Use the same immutable Linux real64 graph
files and trusted 73-case oracles. Before measurement seal one common holder
and all comparison identities. One full-mix pair (050 then 051) measures the
increment; a distinct pair compares 052 and 051; three fresh main/final pairs
(AB / BA / AB) determine cumulative performance evidence. Every arm consumes
all 1,679 responses, including twenty concurrent pressure samples per case.
Verify residency around each arm; retain all samples/failures. Do not pool
attribution and main acceptance or use parent savings to offset a main overrun.
The complete trusted exact-head construction/readback, query and Linux OOM
checks remain a separate gate. Candidate pending measurement.

**Measured increment and decision — retain 051 for composition.** The one attribution pair ran `5a608699` (050) then `b842d902` (051). Its 3,358 complete responses matched the real64 oracles. Loading CPU was 25.484 → 23.523 s (−1.961 s). Loading peak process RSS was 6,222.227 → 3,767.770 MiB (−2,454.457 MiB). Query peak RSS was 8,797.805 → 6,379.422 MiB (−2,418.383 MiB). Query CPU went the other way, 186.323 → 195.426 s (+9.104 s, +4.89%), inside the independent 5% bound in this pair. ASC and DESC sort p95 increased 238.977 ms and 200.829 ms, collect p95 increased 101.615 ms, and WITH-aggregate p95 increased 78.063 ms. Keep the observed memory reduction, with those adverse observations intact. One pair does not establish repeatability, and 051 alone was not compared with main in three pairs. The resource limit checks against main apply to the cumulative 052 candidate below.

### 2026-11-03 - Attempt 052: Reuse projected scalar sort keys

**Trigger and hypothesis:** After 050, both real ORDER BY cases had higher
concurrent p50 than main in each pair. The ascending query projects and sorts
by `n.caller_class`, the descending query by `n.callee_name`. In the admitted
bounded-sort path, each matching CallSite evaluated that property to project
it, then evaluated the same property again to stash an order key. The heap and
final sort consumed the stash; neither needed a second property lookup.
The real fixture contains 5,051,914 call sites. This source-level observation
is not proof of how much of the measured delta the duplicate evaluation caused.

**Change:** After the existing bounded-order admission succeeds, rewrite only
an order key that is a variable's property and exactly matches one unique
projected expression. The internal key becomes the actual projected column
name (including its alias); heap selection and final sort use the same effective
order. This does not change query text or the shared parsed AST. Unsupported,
volatile, ambiguous, nonmatching, aggregate and DISTINCT paths retain their
previous behavior. Every candidate row is still projected and checked, including
losing rows and LIMIT-zero probes. Direction, ties, null semantics, pagination,
provenance, errors, cancellation and work checks are unchanged.

**Evidence before timing:** On the integrated candidate, all 607 default Rust
workspace tests passed (one original ignored), with strict workspace Clippy and
formatting. Fifteen bounded-order tests ran against the CI JVM graph, including
full-sort comparisons for the exact 200-row ascending/descending queries,
multiple graphs, aliases, ties/nulls, mixed order keys, rejecting ambiguous
names and preserving late errors. The JS frontend at `7f5b40a6` also passed
39 tests and the two-application build/save/query checks independently.

**Identity and protocol:** Parent `95d16cd6` includes 051's native change and
the separately verified JavaScript binding-state repair. Candidate is the commit
containing this record. Use the 050/051 attribution pair, the 052/051 attribution
pair (candidate first), then three main/052 pairs (AB / BA / AB), all on the same
64 committed-reference graph inputs, 73 trusted cases and continuously held
file pages. Each arm runs 1,679 verified requests at concurrency four with twenty
pressure samples per case. Seal all identities before the first arm. Keep the
one-pair incremental evidence separate from main acceptance and keep every
adverse case/failure. No timing from synthetic or single-graph fixtures.
Assess reverse-CSR loading, both sorts, collect, filter, edge scans and the rest
of the catalog; independently enforce CPU and RSS limits in each final pair.
Fresh full trusted Linux construction/readback, OOM and exact-final CI gates
remain separate. Candidate pending measurement.

**Measured increment and decision — retain 052 for composition.** One separate BA attribution pair ran `46ee8322` (052) first and `b842d902` (051) second. Expressed as 051 → 052, ASC p50 was 2,419.986 → 1,819.695 ms (−600.291) and p95 was 2,811.742 → 2,363.996 ms (−447.746). DESC p50 fell 673.649 ms and p95 fell 615.304 ms. Query CPU was 196.217 → 168.774 s (−27.443 s, −13.99%). Query peak RSS was 6,261.777 → 6,438.512 MiB (+176.734 MiB, +2.82%). Loading CPU and RSS also satisfied their separate bounds. The same pair had a 193.302 ms higher collect p95 and a 20.292 ms higher relationship-histogram p95. All 3,358 requests passed. These observations support the sort increment. they are not the comparison with the accepted baseline.

**Three direct comparisons with main.** Each fresh arm ran 1,679 complete requests against all 64 frozen main graphs (73 first-use, 146 warmup, 1,460 pressure, concurrency four during pressure). Main `a5c96f71` and 052 `46ee8322` ran AB / BA / AB. Each value below is a per-case nearest-rank percentile of 20 requests in one arm. All Δ values are candidate minus main. The summary is the median and range of the three paired deltas, without pooling samples.

| Query / percentile | Pair 1 main → 052 ms | Pair 2 main → 052 ms | Pair 3 main → 052 ms | Median Δ [range] ms |
|---|---:|---:|---:|---:|
| shape-order-by p50 | 2389.118 → 1775.900 | 2359.178 → 1836.257 | 2375.429 → 1851.308 | -524.121 [-613.218, -522.921] |
| shape-order-by p95 | 2646.180 → 1824.370 | 2450.558 → 1951.866 | 2582.027 → 1939.059 | -642.968 [-821.810, -498.692] |
| shape-order-by-desc p50 | 2437.767 → 1783.554 | 2406.362 → 1849.486 | 2441.875 → 1853.780 | -588.096 [-654.212, -556.876] |
| shape-order-by-desc p95 | 2681.196 → 1842.823 | 2484.589 → 1961.168 | 2697.783 → 1924.036 | -773.747 [-838.373, -523.421] |
| shape-collect p50 | 1822.386 → 1668.232 | 1780.936 → 1769.268 | 1836.468 → 1767.202 | -69.265 [-154.154, -11.668] |
| shape-collect p95 | 1918.251 → 1732.062 | 1913.868 → 1908.103 | 1944.701 → 1839.387 | -105.315 [-186.188, -5.766] |
| shape-with-aggregate p50 | 751.824 → 714.998 | 724.411 → 753.679 | 734.251 → 761.078 | +26.827 [-36.825, +29.267] |
| shape-with-aggregate p95 | 860.270 → 746.434 | 777.166 → 822.440 | 858.046 → 813.407 | -44.639 [-113.836, +45.274] |

Both sorts and collect improved at p50/p95 in each final pair. Count-traversal, relationship-histogram and WITH-filter p95 median deltas were −64.420, −44.912 and −3,123.299 ms, also favorable in every pair. The material mixed case was WITH-aggregate p50, with deltas of −36.825, +29.267 and +26.827 ms. P95 was lower in two pairs but higher by 45.274 ms in the other. Retain the beneficial candidate with that uncertainty recorded. Of 438 individual final pressure p50/p95 comparisons, 94 moved upward. The complete sample records cover all cases.

| Operation / metric | Pair 1 main → 052 | Pair 2 main → 052 | Pair 3 main → 052 |
|---|---:|---:|---:|
| loading / CPU seconds | 25.223 → 23.149 | 27.193 → 21.943 | 28.369 → 24.848 |
| loading / peak RSS MiB | 6216.500 → 3766.680 | 6211.832 → 3772.559 | 6214.332 → 3766.855 |
| query / CPU seconds | 265.119 → 156.420 | 258.768 → 166.978 | 265.437 → 165.190 |
| query / peak RSS MiB | 12408.551 → 6460.379 | 12766.949 → 6367.723 | 12009.605 → 6285.758 |

Loading CPU/RSS and mixed-query CPU/RSS decreased in all three final pairs, so all twelve independent 5% checks passed. Observed startup to registry readiness decreased by 1.941, 4.965 and 3.342 s. These are fixed-mix, warm-filesystem Linux observations. no individual-query resource or JVM construction bound follows from them. A final exact-revision full trusted build/save/readback, OOM and CI check remains separate. The repaired JS producer has its own unit and real-application gates.

**Evidence.** The ten-arm suite SHA-256 is `177552ffac39d02beb738a2adf3438a79aa637ed3abb9046d4fda48d144feae6`. The pre-first-request execution seal SHA-256 is `9d0930cbfe20d22dc617ebd7b4423cf3685e76d8b7c696891ad7560dbacb4113`. All 16,790 requests passed the fixed oracles. One holder retained all 2,586,606 pages throughout the three groups and their post-audits, and released all 1,408 locks. The run archive under `attempt052-ten-arm/frozen/results/{attribution-050-051,attribution-051-052,acceptance-main-052}` retains the three unpooled `run-result.json` files, the complete 73-case catalog, every exported request/receipt audit, phase observations, and raw-output volume identities. `graphite-p52-ten-arm-report` contains all per-pair percentile rows, every raw request observation and all upward changes.

### 2026-11-03 - Attempt 053: Store short column keys inline during partition scans

The grouped WITH query in the 73-case catalog counts CallSites by callee class,
keeps groups with more than five matches, and returns the first 50 groups. In
052 its concurrent p50 changed by −36.825, +29.267 and +26.827 ms relative to
main. The partition planner reaches the aggregated WITH and chooses a single
string column, with no index predicate. On each of 5,051,914 CallSites it
creates a vector of string IDs to look up the partition. Even a successful
lookup of a repeated class allocates a one-element vector.

Use a small vector in the existing map key. Its first four string IDs fit
inline, covering all four CallSite string fields. Longer keys can still grow.
The tag, all selected column IDs, the key set, the insertion-ordered map and
the polling and weight rules are unchanged. The direct dependency uses the
version of smallvec already present in the lockfile. Parent is `d64420ed`,
which also includes the separately tested JS output-publication fix.

On the CI JVM core fixture, a two-source oracle decodes actual call records
and verifies plan admission, every representative ID and weight, first-seen
order, all resulting counts and row provenance. All 31 partition tests passed
on that fixture. The default cypher suite passed 242 tests and strict cypher
Clippy passed. The targeted checks are correctness evidence.

The cumulative comparison uses the immutable 64-graph Linux inputs and
baseline `a5c96f71`. Freeze the clean candidate binary before running three
AB / BA / AB pairs. Each arm consumes all 1,679 queries, including twenty
concurrency-four pressure observations per case. Evaluate the grouping query's
p50 and p95 alongside the two sorts, collect, filter, relationship scans and
all other cases. Report the median and range of paired absolute changes.
Retain every failure and adverse sample. Loading and query CPU and peak RSS
each have an independent +5% ceiling in every pair. Construction/readback,
stability, OOM, the two real JS apps and the exact-revision trusted gate are
separate checks. Candidate pending measurement.

**Measured result and decision.** Clean Linux candidate `3a249350` passed all
10,074 complete responses on the fixed real64 workload. The two real JS
applications again passed all four saved forms and the global HTTP checks.
An independent grouped-query replay checked 14 HTTP responses per binary
against decoded client and server call records, including source-order
reversal, the exact count threshold, and pagination. The integrated workspace
passed 610 tests, with one existing test ignored. Strict Clippy passed.

| Pair | Grouped WITH p50 ms, main → 053 | Grouped WITH p95 ms, main → 053 |
|---|---:|---:|
| AB | 717.074 → 744.413 | 758.432 → 783.064 |
| BA | 757.248 → 740.228 | 829.317 → 786.215 |
| AB | 721.584 → 778.184 | 778.079 → 865.289 |

The median paired difference was +27.339 ms for p50 and +24.632 ms for
p95. Both percentiles improved in one pair and regressed in two. Removing
the transient column-vector allocation did not recover this query. Revert
the inline key and its direct dependency. Retain the independently decoded
partition and aggregate regression test. Other cumulative gains have separate
evidence. The concurrent filter, both sorts, traversal and relationship
histogram improved at both percentiles in all three pairs. Collect p50 also
improved in all three. Its p95 changes were −57.970, −156.008 and +109.081 ms.

| Pair | Load CPU s | Load RSS MiB | Query CPU s | Query RSS MiB |
|---|---:|---:|---:|---:|
| AB | 24.567 → 23.575 | 6213.102 → 3770.512 | 257.730 → 162.545 | 12229.430 → 6308.227 |
| BA | 24.645 → 21.891 | 6213.316 → 3771.449 | 268.080 → 159.688 | 13256.793 → 6414.418 |
| AB | 25.666 → 24.503 | 6214.766 → 3776.590 | 258.642 → 170.457 | 12035.262 → 6309.215 |

Every loading and mixed-query CPU and RSS observation remained inside its
own limit. The comparison seal was
`be59112341af08ccb23d92ae15d80be007c5742851cf6c3c39cb521cc99b41eb`.
The immutable `attempt053-resource/runs/053-3a24935017e4c2e106a34056d4559ab5c1862efe`
archive retains the raw output volume names, per-case sample vectors,
response audits and phase snapshots. `graphite-attempt053-offline-audit/053-final`
retains all 73 cases, per-arm values, absolute changes, extrema, boundaries
and input hashes. The measured candidate did not reach final acceptance.

### 2026-11-03 - Attempt 054: Count partitions from one CallSite column

Attempt 053 retained the per-node lookup of a compound key and did not
recover the grouped WITH latency. The general partition scan builds and
hashes a key containing a tag, a list of column IDs and a set of property
keys. For one CallSite tag and one scalar field, only the string ID varies.

Scan the raw field into a source-local insertion-ordered map keyed by that
ID. Store the first matching node and increment the weight on every match.
Only the distinct local groups enter the general partition map. Use the same
record accessor, order of first occurrence, per-node cancellation polling and
per-partition work accounting as the original scan. Keep the general path
for unsorted tag lists, predicates, multiple tags and other key shapes.
The scan reads recorded values directly, including on graphs with optional
indexes. No persisted graph format or loading work changes.

On the 64 frozen graphs the independent decoder counted 5,051,914 CallSites,
372,571 source-local groups and 124,987 distinct classes across sources.
There were 56,210 groups with counts above five. All 50 output rows,
their counts, graph provenance, and the pagination probe matched the
frozen HTTP oracle. The first decoder comparison emitted provenance in
source encounter order. Sorting the provenance IDs according to the
existing result contract made its full response equal to the frozen
response. The original mismatch is retained. On the CI core fixture all
32 partition tests passed, including the decoded-group oracle, the unsorted
fallback, cancellation and timeout checks. All 243 default cypher tests and
strict cypher Clippy passed.

Parent is `a00f9721`. Compare this cumulative candidate with main
`a5c96f71` using the same three AB / BA / AB pairs, 64 frozen graphs,
73 cases, concurrency four, twenty pressure requests per case per arm,
and complete response-body verification. Report p50 and p95 per case,
preserving all samples and uncertainties. Prioritize the grouped WITH
query and retain the prior slow query results. Enforce the +5% CPU and RSS
limits separately for loading and the fixed query mix in each pair.
Fresh trusted build/save/readback, OOM and CI verification remain separate.

**Matched Linux results.** All 10,074 responses matched the frozen oracles.
All six fresh servers completed without an OOM. Each case has twenty
pressure samples per arm at concurrency four. The table gives the actual
main/candidate pair whose absolute difference is the median of the three
paired differences. Brackets contain the full range of paired differences.
The p50 and p95 are the 10th and 19th nearest ranks respectively.

| Query | p50 ms, main → 054 (median Δ [range]) | p95 ms, main → 054 (median Δ [range]) |
|---|---:|---:|
| shape-with-aggregate | 686.44 → 535.28 (-151.16 [-160.48, -144.92]) | 722.66 → 552.82 (-169.85 [-204.13, -141.44]) |
| shape-order-by | 2338.38 → 1777.67 (-560.72 [-598.80, -513.22]) | 2432.80 → 1863.26 (-569.54 [-611.27, -561.74]) |
| shape-order-by-desc | 2382.11 → 1797.36 (-584.76 [-647.87, -551.81]) | 2498.06 → 1879.02 (-619.05 [-676.38, -599.43]) |
| shape-collect | 1736.21 → 1708.80 (-27.42 [-95.93, -19.67]) | 1826.87 → 1744.38 (-82.49 [-128.42, -56.23]) |
| shape-with-filter | 2763.61 → 0.28 (-2763.33 [-2804.47, -2729.01]) | 2965.98 → 0.96 (-2965.02 [-2972.38, -2921.79]) |
| shape-count-traversal | 131.51 → 80.92 (-50.60 [-62.69, -42.82]) | 171.32 → 125.64 (-45.68 [-64.51, -41.20]) |
| schema-relationship-histogram | 131.96 → 86.02 (-45.94 [-51.13, -39.81]) | 151.13 → 117.64 (-33.50 [-56.68, -20.13]) |

| Pair | Load CPU s | Load peak RSS MiB | Mixed query CPU s | Mixed query peak RSS MiB |
|---|---:|---:|---:|---:|
| AB | 24.524 → 23.244 | 6213.926 → 3765.176 | 253.445 → 154.288 | 11920.641 → 6350.203 |
| BA | 23.110 → 20.408 | 6222.168 → 3768.000 | 252.711 → 150.395 | 12604.598 → 6432.793 |
| AB | 24.372 → 19.980 | 6215.387 → 3768.191 | 252.245 → 151.138 | 12294.352 → 6437.469 |

Readiness improved by 1.230–4.285 s. The complete query mix finished
26.240–27.536 s sooner. Each phase's CPU and peak RSS fell in all three pairs.
Loading includes fresh server startup through verified readiness. Query timing
includes complete consumption of the requested results. CPU and kernel
high-water RSS use separate frozen process snapshots per phase. The measurements
cover warm resident graph files. The mixed-query phase does not provide CPU or
peak RSS for individual queries.

**Decision.** Keep the scalar scan. The grouped WITH query and the other slow
queries above improved at both percentiles in every pair. Across the full
catalog 123 of 438 individual p50/p95 comparisons increased. The largest
positive median p95 change was +2.179 ms for the targeted parameter-as-literal
query (paired changes +2.179, +2.580, −0.256 ms). The largest positive median
p50 change was +0.459 ms for SKIP. These observations remain in the record.
Three matched pairs describe the variation in this workload. They do not give
a confidence interval or establish a speedup for every request.

The exact candidate `4f08228a` passed 611 Rust workspace tests, with one
pre-existing ignored test, strict Clippy and formatting. The real CRUD and
Taskboard apps passed build, all four save forms and dual-graph HTTP queries.
All 14 grouped-query HTTP checks matched the independent record decoder
and the previous implementation. The clean Linux CLI SHA-256 was
`464125b1b72235e05b1b2418194aca16f1b7b221afe2c18c3a05b11b9649bf08`.
The comparison seal is
`d32c385fd51424616beebcec5515a31c212d29618f3037efde348da64dd61ae8`.
The complete result SHA-256 is
`9b456ae3f9611de2d44cea5d4fd5df89f3fc957ec8a4648f433f1249c7d54713`.
All per-case and per-request observations and phase snapshots are retained
under `attempt053-resource/runs/054-4f08228a31e85e1ac8da644addcc9fa66939f7eb`.
The independent decoded CSVs, hash manifest and adverse samples are in
`graphite-resource-offline-audit/054-final`. This comparison is acceptance
evidence for loading and multi-graph query execution. The complete trusted
pipeline on the final revision separately verifies graph construction,
readback, response integrity, stability and OOM behavior.

### 2026-11-04 - Attempt 055: Validate partition record offsets and reuse scalar grouping across tags

Review of attempt 054 identified two places where a missing node offset was
treated as the first bytes of the data file. Both the general masked-key scan
and the single-column scan now report the node ID and tag when a record is
missing. A sorted list for one tag can use the scalar scan for any declared
raw string field. Predicates, multiple columns, multi-tag scans and unsorted
lists retain the general path. Source encounter order, group weights and work
polling remain part of both implementations.

A two-source fixture checks grouped counts, row order and graph provenance for
a LocalVariable column. Corrupt type-index fixtures exercise both missing
offset paths. All 33 partition tests passed on the CI core fixture, and all
244 default Cypher tests and strict Clippy passed. For the integrated review
head, repeat the fixed three AB / BA / AB comparisons with main `a5c96f71`,
the same pinned 64 graphs, all 73 global queries, and complete response-body
oracles. Compare per-case p50 and p95 from twenty pressure observations per arm
at concurrency four. Preserve each paired observation and enforce separate
+5% CPU and RSS limits for loading and the full query mix in each pair.

**Matched result and decision.** Keep the checked scalar grouping path.
The integrated candidate `1e96a064` passed all 10,074 responses, with zero
OOM events. The tables show milliseconds for the actual main and candidate
pair giving each median paired difference, followed by the full range of
the three paired differences. Each arm contributes twenty observations
per query at concurrency four. The p50 and p95 are nearest ranks 10 and 19.

| Query | p50 main → candidate (Δ [range]) | p95 main → candidate (Δ [range]) |
|---|---:|---:|
| shape-with-aggregate | 680.56 → 525.78 (-154.78 [-163.62, -149.57]) | 765.80 → 616.05 (-149.75 [-214.15, -62.47]) |
| shape-order-by | 2337.87 → 1775.92 (-561.95 [-591.41, -550.43]) | 2493.42 → 1890.56 (-602.86 [-703.71, -549.11]) |
| shape-order-by-desc | 2382.21 → 1773.49 (-608.72 [-641.13, -585.33]) | 2487.37 → 1848.97 (-638.40 [-766.37, -586.58]) |
| shape-collect | 1778.49 → 1652.49 (-126.00 [-128.56, -80.81]) | 1973.50 → 1794.99 (-178.51 [-229.83, -59.21]) |
| shape-with-filter | 2858.53 → 0.28 (-2858.24 [-2866.20, -2800.67]) | 2974.93 → 0.65 (-2974.28 [-3022.68, -2950.95]) |
| shape-count-traversal | 130.19 → 84.17 (-46.02 [-49.99, -43.55]) | 182.50 → 127.55 (-54.95 [-94.76, -29.91]) |
| schema-relationship-histogram | 124.73 → 87.26 (-37.47 [-43.76, -34.24]) | 149.74 → 109.75 (-39.99 [-44.15, -25.43]) |

| Pair | Load CPU s | Load peak RSS MiB | Mixed query CPU s | Mixed query peak RSS MiB |
|---|---:|---:|---:|---:|
| AB | 26.632 → 22.838 | 6214.305 → 3769.039 | 257.885 → 151.595 | 12132.340 → 6555.496 |
| BA | 23.372 → 20.532 | 6226.133 → 3775.262 | 254.520 → 151.118 | 11984.602 → 6314.664 |
| AB | 24.819 → 22.822 | 6210.031 → 3765.871 | 256.759 → 153.981 | 12067.812 → 6278.223 |

All seven listed slow cases improved at both percentiles in every pair,
and all twelve phase-specific CPU/RSS checks were within the 5% limit.
Across all cases, 79 of 438 individual pair-percentile comparisons
increased. The largest positive median changes were 0.39 ms p50 and
1.39 ms p95. Three pairs describe the variation on these warm, pinned
inputs. The resource observations cover loading and the full mixed query
workload. The new JS importer and its two real applications have separate
construction and correctness evidence in the frontend guide.

The Linux binary SHA-256 is
`318c9d31335b599302ce52304fe1c3c45dbe5b7cc56ccd6c7fe2f3ddbb3ef34d`.
The seal SHA-256 is
`fa7eb718e29dd8ea1b589eea535498776b48351c8439933c677894e07c42f103`.
The complete result SHA-256 is
`1624112441c8919bda333bbb6e3b0543c5ee5b813e4296e72094fe537333ec9a`.
The sealed `attempt053-resource/runs/055-1e96a06481017ef52bf4f2b5d7414fc14a5a03c4`
archive retains every case, request receipt and phase resource snapshot.

### 2026-11-04 - Attempt 056: stop after enough rows pass a total projected filter

The existing shortcut recognizes one CallSite projection and a single null
test. The candidate applies the same cutoff to a single-tag scan when the
projected values have infallible scalar reads, the predicate only uses those
values and literals, and the final projection preserves them. Ordered,
aggregated or distinct results and potentially failing expressions retain their
normal execution path. One row predicate represents the chosen execution mode.
The ordinary path specializes to an always-true function.

Compare the integrated candidate against main `a5c96f71` using the fixed
attempt 055 protocol. Run three pairs in AB / BA / AB order, using 64 real
graphs in every request, all 73 query cases, complete response consumption and
the frozen result oracle. For each case and arm collect 20 pressure samples at
concurrency four, reporting nearest-rank p50 and p95 and every paired
difference. Keep loading and full-mix CPU and peak RSS separate and apply the
5% limit independently in each pair. The unit tests establish which additional
query shapes qualify and that late errors remain visible.

**Matched result and decision.** Retain the total-filter cutoff. All 10,074
responses matched the oracle, including 8,760 pressure requests, and all six
processes completed with zero OOM events. The table shows main and candidate
milliseconds for the pair producing the median difference, followed by the
range of differences across three pairs.

| Query | p50 main → candidate (Δ [range]) | p95 main → candidate (Δ [range]) |
|---|---:|---:|
| shape-with-filter | 2805.548 → 0.354 (−2805.194 [−2828.787, −2799.565]) | 2990.572 → 3.195 (−2987.377 [−3046.153, −2958.032]) |
| shape-order-by | 2367.064 → 1725.534 (−641.529 [−642.226, −630.295]) | 2480.463 → 1826.167 (−654.296 [−690.412, −641.356]) |
| shape-order-by-desc | 2415.210 → 1753.723 (−661.487 [−696.312, −656.397]) | 2500.244 → 1822.670 (−677.575 [−687.992, −639.662]) |
| shape-collect | 1793.378 → 1636.041 (−157.337 [−162.980, −134.893]) | 1865.743 → 1727.744 (−137.999 [−216.867, −88.977]) |
| shape-with-aggregate | 673.969 → 509.657 (−164.313 [−181.208, −163.154]) | 779.099 → 624.658 (−154.441 [−168.588, −85.051]) |
| shape-count-traversal | 129.140 → 79.744 (−49.396 [−50.102, −38.623]) | 173.282 → 128.120 (−45.162 [−61.119, −39.613]) |
| schema-relationship-histogram | 123.488 → 86.344 (−37.143 [−42.981, −36.164]) | 136.354 → 114.813 (−21.541 [−64.825, −11.944]) |

| Pair | Load CPU s | Load peak RSS MiB | Mixed query CPU s | Mixed query peak RSS MiB |
|---|---:|---:|---:|---:|
| AB | 26.510 → 22.149 | 6223.059 → 3765.305 | 258.207 → 149.459 | 12179.086 → 6276.188 |
| BA | 25.610 → 20.381 | 6212.898 → 3766.918 | 258.039 → 149.265 | 12221.352 → 6367.730 |
| AB | 26.887 → 23.865 | 6210.828 → 3772.074 | 256.585 → 149.892 | 11902.461 → 6492.727 |

All twelve loading and mixed-query CPU/RSS comparisons met their 5% limits.
Load readiness improved by 2.797–5.072 s and the complete query mix by
28.500–29.552 s. Across the catalog, 97 individual pair-percentile differences
were positive. The largest positive median differences were 0.119 ms p50 and
1.900 ms p95. The sample describes warm-cache loading and queries on the
integrated candidate. It does not isolate how much each review change
contributed. Tests on two-source fixtures separately checked the newly eligible
Field, Parameter and Return queries, row provenance, pagination and late errors.

Candidate `bd228a1a` produced binary SHA-256
`ecd7f324b7b8ecaeff93fa4d3dd5fdfdd31e05f6a6303baf055513ca2fa94420`.
The seal SHA-256 is
`39dd017db58af2a0fc157307591d547c8f6173cc9a13ae537aa4dbe4880f04da`.
The complete result SHA-256 is
`bad0e43556e1558e099d117f09fad6c9eea5c5390e9bb722be30cd8651374366`.

### 2026-11-04 - Attempt 057: check the representable CSR edge count during loading

The loader computes forward row offsets from cumulative decoded edge counts.
Its unsigned 32-bit offsets cannot represent a graph with more than
4,294,967,295 edges. An unchecked cast could wrap and invalidate the reverse
builder's monotonicity assumption. Check the declared count before reserving
capacity, cap that reservation by the available labels, and check each decoded
row boundary before appending it. This retains support for short label files
and avoids an additional scan of the offset array.

Boundary tests exercise the largest representable count and its successor
without allocating a large graph. A persisted fixture checks inaccurate count
hints and rejection of an oversized declaration. For the cumulative candidate,
repeat the attempt 056 protocol against main `a5c96f71`: the same 64 pinned
graphs in every request, 73 cases, three AB / BA / AB pairs, 20 pressure
samples per case per arm at concurrency four, complete response consumption,
and separate 5% CPU and peak RSS limits for loading and for the query mix.

**Result.** All 10,074 requests matched their complete expected responses and
all six server processes finished with zero OOM events. Per case and arm, p50
and p95 are nearest ranks 10 and 19 of the 20 concurrent pressure samples.
The table gives main and candidate milliseconds for the pair producing the
median difference, followed by the full three-pair difference range.

| Case | p50 A→B (Δ) [min,max] ms | p95 A→B (Δ) [min,max] ms |
|---|---|---|
| `shape-with-filter` | 2,884.846→0.373 / -2,884.473 [-2,919.972, -2,826.730] | 3,045.321→1.954 / -3,043.367 [-3,215.976, -2,984.762] |
| `shape-order-by` | 2,376.472→1,750.321 / -626.151 [-676.400, -597.635] | 2,460.052→1,809.671 / -650.380 [-847.508, -578.892] |
| `shape-order-by-desc` | 2,433.119→1,750.345 / -682.774 [-715.682, -643.892] | 2,512.744→1,824.170 / -688.575 [-936.364, -595.545] |
| `shape-collect` | 1,793.113→1,681.790 / -111.323 [-186.751, -102.870] | 1,850.589→1,781.262 / -69.327 [-227.057, -41.842] |
| `shape-with-aggregate` | 729.779→557.167 / -172.612 [-187.816, -168.318] | 768.979→596.845 / -172.133 [-261.017, -127.073] |
| `shape-group-count` | 333.539→311.276 / -22.262 [-25.661, -21.415] | 361.727→338.863 / -22.864 [-50.501, -21.859] |
| `shape-distinct` | 350.284→327.965 / -22.319 [-37.630, -21.386] | 396.729→354.224 / -42.505 [-119.781, -37.758] |
| `shape-count-traversal` | 124.314→82.319 / -41.995 [-50.670, -37.934] | 162.802→93.506 / -69.296 [-91.175, -46.303] |
| `schema-relationship-histogram` | 120.994→87.301 / -33.693 [-46.702, -29.422] | 157.048→107.817 / -49.231 [-72.613, -45.542] |

| Pair | Phase | CPU s, A→B (Δ) | Kernel peak RSS MiB, A→B (Δ) |
|---:|---|---:|---:|
| 1 | loading | 26.458→23.520 (-11.105%) | 6,213.699→3,768.488 (-39.352%) |
| 1 | query | 265.327→152.672 (-42.459%) | 12,381.410→6,169.207 (-50.174%) |
| 2 | loading | 24.972→21.943 (-12.129%) | 6,223.125→3,777.137 (-39.305%) |
| 2 | query | 262.224→152.031 (-42.023%) | 12,071.691→6,657.945 (-44.847%) |
| 3 | loading | 26.093→22.948 (-12.054%) | 6,214.688→3,764.496 (-39.426%) |
| 3 | query | 256.635→152.165 (-40.708%) | 12,127.629→6,425.008 (-47.022%) |

All twelve CPU and peak RSS comparisons met their independent 5% bounds.
Time to readiness fell by 2.873–3.078 s and the full query mix completed
28.439–30.432 s sooner. All seven predeclared slow queries improved at both
percentiles in each pair. Of the 73 cases, 11 had a positive paired median
difference at p50 and 14 at p95. Five had higher p95 in all three pairs. The
largest median p95 increase was 0.574 → 2.884 ms (+2.310 ms) on
`targeted/global-wide-parameterized-as-literal`. The largest median p50
increase was 1.338 → 2.080 ms (+0.742 ms). In total 97 of the 438 individual
paired percentile differences were positive.

Retain the CSR check for correctness. This warm-cache comparison measures the
cumulative PR against main. It does not isolate the effect of the CSR check
or establish equal or better latency for every query. The Linux executable
from `e56c4ada` has SHA-256
`0122ea5440f2969020feda5f83d0a80f64cd8fd813086bf49d27d8b6c6984db6`.
The run seal is
`b106f030611c857828ebb4aadfdd6dd09290a4d0dd2917004bf12a5eec6689ee`.
The full result is
`000613784af999ed7149446c343dbb8a1c7b35ff1695a1d8d545170668110f54`.

### 2026-11-30 - Attempt 058: stream directory fingerprints without populating retained query mappings

The universal-schema candidate pins directory publications so lazy readers retain
one graph generation after replacement. On `dd9b10f4` this captures every legacy
component as a persistent mapping, then computes the registry fingerprint by
hashing those mappings. This faults all mapped bytes into the server's RSS,
including sparse node-offset and label-prefix files that query loading does not
otherwise fully touch. The accepted `a65c8cb6` baseline fingerprints by streaming
files into a small buffer instead.

The existing Linux/arm64 run `a65-dd9-b372-20261130-a` used the same 64 real graph
inputs in both arms, the independently pinned `b372b054` controller, concurrency
four and complete HTTP responses. Both arms completed all seven frontend and
eight native checks. Its resource observations expose an unresolved regression:

| Phase | CPU s, baseline → dd9 (absolute Δ) | Peak process RSS bytes, baseline → dd9 (absolute Δ) |
|---|---:|---:|
| loading | 24.07 → 24.11 (+0.04) | 3,958,075,392 → 14,371,168,256 (+10,413,092,864) |
| first-use oracle | 1.51 → 1.55 (+0.04) | 5,136,424,960 → 14,421,762,048 (+9,285,337,088) |
| pressure | 8.30 → 8.29 (-0.01) | 5,199,253,504 → 14,450,245,632 (+9,250,992,128) |

A read-only inventory of those saved fixtures finds exactly 10,604,676,420 bytes
of legacy components in each arm, including 5,436,672,816 node-offset bytes and
2,718,336,408 label-prefix bytes. The candidate adds 989,234,137 fact bytes; those
already use pinned file handles rather than persistent mappings. This points to
fingerprinting the retained legacy mappings as the dominant RSS cause. The file
sizes explain the hypothesis; they are not an additional performance run.

The first local implementation retained a file descriptor beside each mapping
and streamed that descriptor. Its 213 storage library tests passed, but it was
rejected before workload execution: another 23 descriptors per graph would
exceed the same guest's soft descriptor limit of 1,024 across 64 graphs. Raising
the limit would hide an availability regression. A cached content fingerprint
was also rejected because repeated calls must continue to observe in-place
content changes rather than return a stale digest.

The replacement keeps the original mapping and its inode identity. On Unix it
opens the path without blocking on a replacement FIFO, checks the opened
handle's device/inode against the captured identity, and streams through that
same handle. No persistent descriptor is added. A missing or replaced path falls
back to the original captured mapping; unsupported identity platforms keep the
same fallback. A matching inode with a changed length fails explicitly before
reading a potentially truncated mapping. The code neither changes cache advice
nor drops live query mappings. Exact fingerprint/copy semantics, rename/unlink
pinning, in-place rewrites, and replacement after handle validation have
deterministic correctness tests; no single-graph timing or RSS test is used.

Correctness verification passed 216 storage library tests and 25 integration
checks with no failures or ignored tests, including the bounded FIFO child
check. Fixture-dependent integration checks retain their own input requirements;
this local invocation does not replace the sealed production-fixture gate.
All-target storage Clippy and formatting passed. Logs are
`/private/tmp/graphite-snapshot-stream-storage-final3.log` and
`/private/tmp/graphite-snapshot-stream-clippy-final3.log`. The preceding
`final2` logs retain the macOS compilation failure from using an unavailable
`mkfifoat` test helper; the fixture now uses the platform's `mkfifo` executable.

**Retain; cumulative acceptance not achieved.** Candidate `f212a640` includes
the earlier `8bb27a95` fact-response fix. The native-only pair
`a65-f212-native-20261130-a` compared it with the original `a65c8cb6` baseline.
It reused each arm's independently produced real64 graphs after checking the
original manifest hashes, earlier candidate catalogue seals and a newly recorded
post-run file inventory. A standalone driver invoked the unchanged `b372b054`
native suite: 73 cases, four workers, one oracle, two warmups and twenty pressure
requests per case, plus the original isolated/capacity checks. Integrity hashing
preceded execution; this is not an OS-cold comparison or saturation test.

All eight native correctness, comparability, capacity/recovery and OOM checks
passed. Pre/post source, binary and reused-file integrity checks also passed.
The source-built candidate binary SHA-256 is
`2095f8a48701011b4f3eaea081192b18d8f8ddf7f876f52b51bf0b2dab8e84ff`.

| Phase | CPU s, baseline → candidate (absolute Δ) | Peak process RSS bytes, baseline → candidate (absolute Δ) |
|---|---:|---:|
| loading | 25.18 → 25.03 (-0.15) | 3,964,469,248 → 4,814,516,224 (+850,046,976) |
| first-use oracle | 1.64 → 1.95 (+0.31) | 5,139,144,704 → 5,995,626,496 (+856,481,792) |
| pressure | 8.53 → 8.65 (+0.12) | 5,214,859,264 → 6,046,277,632 (+831,418,368) |

Loading RSS is substantially below the previous candidate's 14,371,168,256-byte
observation, but remains 21.44% above this pair's baseline. First-use and pressure
RSS remain 16.67% and 15.94% higher. First-use CPU increases 18.90%; loading and
pressure CPU stay within 5%. These independent limits remain unmet. Registry
readiness is 24,034.254 → 24,235.706 ms (+201.452 ms); startup through the complete
first-use pass is 24,850.912 → 25,509.433 ms (+658.520 ms).

Pressure p50 increased in 29 of 73 cases and p95 in 31. For slow cases,
relationship-histogram p95 is 108.045 → 103.164 ms (-4.881 ms), aggregate p95
93.288 → 86.709 ms (-6.579 ms), and group-count p95 91.168 → 97.225 ms
(+6.057 ms). The mixed results from twenty samples per case do not establish
latency recovery. Host background activity is retained in
`/private/tmp/graphite-native-f212-host-monitor.log`; source/lock/build records,
configuration, raw responses and resource receipts are retained in the guest
`evidence/a65-f212-native-completed.tar.gz`. The local comparison is
`/private/tmp/graphite-a65-f212-native/comparison.json`.

Unchanged JVM construction evidence remains attached to its original revision;
its CPU regression is unresolved. Retain this verified large RSS reduction and
continue composition, without claiming that the cumulative candidate meets the
resource or latency requirements.

### 2026-11-30 - Attempt 059: release decoded input mappings while retaining the captured inode

Retain attempt 058. Its matched `a65c8cb6` → `f212a640` run removes the dominant
fingerprint-driven residency but still adds 850,046,976 bytes at readiness,
856,481,792 at first use and 831,418,368 during pressure. The parsed raw input
components across those same 64 graphs total 847,713,517 bytes:

| Component | Bytes across 64 graphs |
|---|---:|
| `forward.offsets` | 262,292,844 |
| `graph.metadata` | 156,435,264 |
| `forward.graph` | 106,019,651 |
| `graph.strings` | 105,232,898 |
| `graph.typeindex` | 77,767,052 |
| `graph.types` | 74,534,176 |
| comparisons, labels, resources, class overview and forward properties | 65,431,632 |

The loader parses these inputs into owned structures and drops its byte handles.
However, `DirectorySnapshot::bytes` clones the snapshot's retained mapping, so
the original raw pages remain resident alongside their decoded representations.
This is a source-lifetime explanation supported by the saved file inventory,
not a new single-graph memory measurement. The earlier server had exited before
inspection, so no live `smaps` attribution is claimed.

Apply the existing identity-checked temporary-open path to byte readers too.
When the opened file matches the captured device/inode and length, return a new
caller-owned mapping of that handle. A temporary decoder can then release its
mapping; long-lived node/index consumers retain theirs normally. The original
anchor mapping remains alive to pin the generation, but ordinary parsing does
not touch it. Missing/replaced paths and unsupported identity platforms retain
the original-mapping fallback. There are no extra persistent descriptors,
removed integrity checks or cache-advice calls. Fact-specific pinned readers
and their corruption checks retain their existing path.

The deterministic ownership regression uses `Arc`/`Weak` lifetimes to prove that
the returned decoder mapping differs from the anchor and is released while the
anchor survives. It also checks a live reader and the fallback after rename,
replacement and unlink. Existing fingerprint and exact-byte tests remain;
truncation and replacement-FIFO cases also exercise byte reads. These are
correctness checks, with no timing or RSS assertions.

Correctness checks on the final local increment passed 217 storage library
tests, 25 storage integration checks and 165 Explore library tests, with no
failures or ignored tests. Optional fixture-dependent checks retain their input
requirements; this invocation does not replace the sealed production-fixture
gate. Combined storage/Explore all-target Clippy, formatting and diff checks
passed. Logs are `/private/tmp/graphite-decoder-map-{storage,explore,clippy}-final.log`.
The returned mapping length is checked after creation as well as before it;
this does not promise safety under unsupported concurrent in-place mutation.

**Retain; remaining first-use CPU and latency acceptance is unresolved.**
Frozen candidate `f78f924f` completed `a65-f78-native-20261130-a` using the
same trusted suite and sealed graph inputs as attempt 058. All eight native
checks and driver pre/post integrity checks passed. Independent archive
inspection verified 9,218 complete-body receipts, the exact 73 query/response
hash pairs and actual 64-graph scope for all measured requests.

| Phase | CPU s, baseline → candidate (absolute Δ) | Peak process RSS bytes, baseline → candidate (absolute Δ) |
|---|---:|---:|
| loading | 25.14 → 25.07 (-0.07) | 3,960,225,792 → 3,965,607,936 (+5,382,144) |
| first-use oracle | 1.34 → 1.83 (+0.49) | 5,137,772,544 → 5,143,625,728 (+5,853,184) |
| pressure | 8.55 → 8.37 (-0.18) | 5,184,393,216 → 5,207,633,920 (+23,240,704) |

RSS increases are 0.14%, 0.11% and 0.45%, all within their independent 5%
bounds. Loading and pressure CPU also meet their bounds; first-use CPU is
36.57% higher. Registry readiness is 23,947.918 → 23,990.429 ms (+42.511 ms);
startup through first-use is 24,511.047 → 24,744.527 ms (+233.480 ms).
Pressure p50 increases in 32 of 73 cases and p95 in 31. Slow-case p95 examples
are aggregate 121.384 → 83.996 ms (-37.388 ms), group-count
103.300 → 92.705 ms (-10.595 ms), and relationship-histogram
104.055 → 109.857 ms (+5.802 ms). These mixed results do not prove latency recovery.

All 1,472 legacy component files match byte for byte. Source inspection found
unchanged cold-proof functions on these ordinary query routes. The host monitor
recorded newly active `mediaanalysisd` at 121.4% CPU near the candidate oracle,
absent in baseline-adjacent snapshots. This observed environmental difference
does not prove causality or waive the CPU limit. A same-binary/same-input control
investigates first-use variance and cannot establish candidate acceptance alone.

Archive: `/private/tmp/graphite-a65-f78-native/completed-evidence.tar.gz`,
SHA-256 `b4a12826926243e8d8cf3124c9f1fc8cbca796747b23cfd6e829514eaebb85ee`.
Candidate binary SHA-256:
`b8874fe043056f2665f9dc63c77e003b3a090d3902fa8ad54195601e9080dfa6`.
The same binary subsequently passed the separate real64 fact timeout,
disconnect, capacity-release and exact recovery probe, as correctness evidence.
Keep both verified memory improvements. Keep
`a65c8cb6` as the accepted baseline, the same 64 persisted real inputs, the fixed
73-case complete-response protocol and independent phase CPU/RSS limits.
Resource acceptance, query p50/p95, end-to-end time and stability remain pending;
attempt 058's first-use CPU and latency findings are not waived. Unchanged JVM
construction evidence is reusable at its original source identity, and its
separately observed CPU regression remains unresolved.

**Follow-up controls for attempt 059.** The same-binary/same-input a65 control
`a65-aa-native-control-20261130-a` passed the fixed suite. Its first-use CPU was
1.42 → 1.30 seconds; pressure p50 increased in 32 cases and p95 in 34 despite
identical product binaries and inputs. This demonstrates variability, but does
not explain or waive the candidate's CPU increase. Archive SHA-256:
`81a944191d30f3444e44cf551b8f49f8b492e237861bd71bbdd63137a0d8f86a`.

The earlier f78 binary used Cargo's implicit host target. Rebuilding unchanged
f78 with the baseline's explicit `aarch64-unknown-linux-gnu` target produced
binary SHA-256
`320e05dfd80e7f16ee93f03228ec90b8f16d682e427617e61324aff26c1cd3ec`.
`a65-f78-explicit-native-20261130-a` passed the fixed suite and retained the
first-use CPU increase: 1.32 → 1.81 seconds (+0.49 seconds, +37.12%). Loading CPU
was 25.00 → 25.24 seconds and pressure CPU 8.21 → 8.38 seconds. Loading,
first-use and pressure RSS were respectively 3,960,139,776 → 3,965,341,696,
5,143,638,016 → 5,148,864,512 and 5,175,721,984 → 5,191,098,368 bytes, all within
the independent 5% bounds. Pressure p50 increased in 50 cases and p95 in 39;
relationship-histogram p95 was 105.070 → 106.318 ms (+1.248 ms, rounded).
Matching the build target did not resolve first-use CPU or establish latency
acceptance. Archive SHA-256:
`db2da96986be4a70a8df42d2e46873b25e4cada358bee285c4c1571a8d62662e`.

Independent inspection of each archive verified 9,218 complete-body receipts,
73 exact query/response pairs and actual 64-graph request scope. Local archives
and verification records are in `/private/tmp/graphite-a65-aa-native-control/`
and `/private/tmp/graphite-a65-f78-explicit-native/`. Original samples remain
unchanged. Cold-proof work counters in isolated diagnostic builds are the next
investigation; their instrumentation cannot serve as performance acceptance.

That diagnostic subsequently completed with both original 73-case complete
response sets and all input seals unchanged. Both arms used the same isolated
counter overlay (SHA-256
`040a8ec26e0bdbd2892715534a1b65724750c83a1910e3a60bf436d38e25362a`).
Ordered-property-2 initialization attempts were 128 → 127, with 64 → 63 lost
publications and 10,103,828 → 10,003,173 postings scanned. Other ordered-property,
scalar and trigram work counts matched: scalar scanned 5,051,914 records and
trigram initialization scanned 31,588,503 postings per arm. Dictionary
initialization had already finished before this window in both arms. These
observations do not support attributing the regression to additional repeated
cold initialization. No cache-lock change follows from them. Counter receipts
are `/private/tmp/graphite-cold-diagnostic/{receipt,counts,validation}.json`;
uninstrumented performance observations remain separate and unresolved.

### Attempt060 — investigate reuse of the retained nodedata mapping (2026-11-30)

**Evidence and hypothesis.** An isolated software CPU-clock profile of the
original a65/f78 explicit-target binaries retained all 73 complete responses per
arm, unchanged input seals and zero lost samples. Most additional scalar-decoder
samples landed at its first record-data load, `+0x28: ldrb w11,[x9,#4]`
(224 → 808 samples). Work counters and decoder instructions otherwise agree.
Software sampling has skid and this environment has no hardware PMU; this is
evidence to investigate memory access, not proof of a cache/TLB cause. Profile
periods are not substituted for the uninstrumented CPU observations. Receipts
and instruction comparisons are in `/private/tmp/graphite-profile-diagnostic/`.

Attempt059 gives every reader a separate mapping so temporary decoders can
release their input. `Graph.nodedata`, however, is retained for the Graph's whole
lifetime alongside its source. The isolated candidate returns the captured
anchor for this one component, retaining the identity/length checks and old
generation after replacement. Other decoders still receive independent mappings;
fingerprints still stream through an identity-verified temporary descriptor.
The filename branch is only a hypothesis probe, not a proposed final storage API.

The candidate is `f78f924f` plus patch SHA-256
`e142bf6f13fb9b307ee0b410ab876efbcc66f9ffd81010a53f89cc5228c8dbb3`,
binary SHA-256
`448b662511a70f230aa74ffdce8f162e1b2798fbe8c9a9f9ab50c02aca45157f`.
Seven directory tests and the replacement-FIFO child check passed, including
anchor ownership, generation retention, truncation rejection and the unchanged
temporary-decoder release test. Root product sources are unchanged. Build/test
overlapped the separate JVM JFR diagnostic from 07:04:08 to 07:07:20 UTC; this
limitation belongs to that diagnostic, not to a claimed performance gain.

**Declared comparison.** After JVM execution, compilation and JFR export ended,
`a65-f78-nodedata-anchor-native-20261130-a` started the unchanged b372 native
suite against accepted a65, with the original sealed real64 graphs. Keep all
73 cases, actual 64-graph request scope, concurrency four, complete response
consumption, original warmup/pressure/isolated/capacity protocol and independent
phase CPU/RSS constraints. The original driver is unchanged; its candidate
identity explicitly records the source patch. No perf recorder runs during this
comparison. Results and any decision to integrate an interface-based version
remain pending; no improvement or regression recovery is claimed.

**Do not integrate: the hypothesis is unsupported.** The original run ended
with exit 1 and `suitePassed:false`. Its diagnostic launcher supplied a readable
composite product identity rather than the required full lowercase SHA-256;
the reviewed-semantics top-level gate rejected that metadata. Keep that failure,
including every timing's `comparable:false`; do not relabel this as a passing
suite or performance acceptance. The pre/post input seals and the other seven
checks passed. Separate host inspection of all 73 pairs of original complete
responses verified typed values, array order, query hashes, row counts and
64-graph scope. That independent response evidence does not override the
top-level failure.

| Diagnostic phase | CPU seconds, baseline → candidate | Peak process RSS bytes, baseline → candidate |
| --- | ---: | ---: |
| loading | 35.03 → 36.46 | 3,965,489,152 → 3,965,833,216 |
| first-use | 2.33 → 3.80 | 5,147,254,784 → 5,147,693,056 |
| pressure | 10.45 → 8.82 | 5,196,365,824 → 5,199,347,712 |

First-use CPU increased by 1.47 seconds; the proposed mapping reuse did not
produce the intended recovery. Pressure p50 increased in 24 of 73 cases and
p95 in 32. Group-count p95 was 147.780 → 93.981 ms (-53.799 ms), but
broad-all-64/four-properties p95 was 7.072 → 42.750 ms (+35.678 ms).
These are retained diagnostic observations, not accepted improvements. The a65
arm itself differs materially from earlier runs; that variation neither
isolates the patch's effect nor proves the remaining regression environmental.
There is no follow-up run solely to repair metadata or obtain favorable values.
The filename-based candidate remains outside the product branch.

The original archive is
`/private/tmp/graphite-nodedata-anchor-native/native-run.tar`, SHA-256
`9fe326544846353a7b10b38612b2d0863d1ac7adc0a4f3c1852675a7d0dd5e7a`.
`independent-analysis.json` alongside it retains every case and the distinct
response-verification and failed-suite conclusions.


**Follow-up page-state diagnosis; no product change (2026-11-30).** Original
sealed a65/f78 explicit-target binaries ran the unchanged 73-case, all-64-graph
first-use catalog at concurrency four. An isolated observer captured raw
`stat → smaps → stat` at readiness and final complete response body. Both arms'
73 typed responses matched the original exact-target run; all 3,533 input seals,
source/binary identities and 146 reference responses passed pre/post checks.

Readiness `graph.nodedata` RSS was 4,096 KiB on both sides. After the queries it
was 784,756 → 784,912 KiB (+156 KiB); `graph.nodeoffsets` was 158,028 → 158,020
KiB and call-site index 327,900 → 327,900 KiB. The head's 64 retained string
anchor mappings had zero RSS in both observations, consistent with released
temporary decoder mappings. Mapping ownership is conditional source-backed
inference, not an exported pointer identity. These observations do not support
a large pre-query nodedata residency deficit, and do not prove equal PTE,
CPU-cache or TLB behavior. No further mapping-policy change follows from them.

Process-wide minor faults were 53,850 → 55,595 and major faults 311 → 29;
these cannot be attributed to individual mappings. Diagnostic stat CPU was
1.24 → 1.30 seconds, not formal phase-resource/performance acceptance. Snapshot
captures took 36–59 ms, below the two-second C4 idle threshold, without proving
that no other background work occurred. No heartbeat, prewarming or feature
disabling was added. Performance recovery and query p50/p95 remain unproved.

The whole-host/guest checks found no new heavy benchmark before this run.
A supplemental basename-only filter nevertheless rejected three long-lived,
zero-CPU Gradle/Kotlin/homebrew-server processes; its outer shell failed to stop
and launched the authorized diagnostic. Retain that failure rather than claim
a clean filter pass. Follow-up snapshots confirmed these were idle existing
services, and no other task was stopped. The completed run was not restarted.
A separate future launcher now fails closed; an offline exit-7 probe prevented
its downstream command. This does not repair this run's original preflight.

Raw evidence and the limitation are under
`/private/tmp/graphite-page-state-results/`, including `summary.json`, full
`analysis.json` and `manifest.json`. Raw archive SHA-256:
`c58f60946fbe45348adb7ebba3bc3ff02b155d45311816553bca0740b06b7ae1`.
Manifest SHA-256:
`6f92d8d9970873b1ee13a3697740f69768ee6e7a03eeba233aa77ed1b899e07c`.


**Current cumulative native measurement: cde07c1b (2026-11-30).** After the
external benchmark ended, one original-protocol pair compared accepted a65
with exact `cde07c1b53a75e65b0b3bdb0a6541089fa5b5aff`. The latter adds the
verified Handler-type correction; it does not integrate the rejected mapping
probe. Both binaries use the explicit aarch64 release target and matching
compiler settings. Trusted driver/harness remains `b372b054`; original saved
real64 graphs are reused, with 3,535 pre/post seals (the original 3,533 plus two
current-candidate identity files). No JVM build or concurrent local experiment
ran during the measurement. Host observations retain ordinary background work;
they are not a claim of an absolutely idle machine.

All eight correctness/coverage/OOM checks passed. Independent checking verified
9,218 complete responses, all 73 exact base/head query-response pairs, actual
64-graph scopes, capacity recovery and unchanged OOM counts. Every raw resource
window and all 584 per-arm/per-case/stage p50/p95 values were independently
recomputed. Sampling was the original first-use sequence once, warmup twice,
C4 pressure 20 times per case, then C1 isolated 40 times for each qualifying
case. Percentiles use nearest rank per case; response timing ends at complete
body consumption. First use is not an independent cold start for each query,
and no disk-cold claim is made.

| Stage | CPU seconds, base → head | Absolute CPU change | Peak process RSS bytes, base → head |
| --- | ---: | ---: | ---: |
| loading | 23.31 → 24.21 | +0.90 (+3.8610%) | 3,954,196,480 → 3,966,394,368 |
| first-use | 1.33 → 1.79 | +0.46 (+34.5865%) | 5,137,248,256 → 5,146,427,392 |
| C4 pressure | 8.56 → 8.27 | -0.29 (-3.3879%) | 5,178,417,152 → 5,185,335,296 |

RSS increases were +12,197,888/+9,179,136/+6,918,144 bytes respectively
(+0.3085%/+0.1787%/+0.1336%). First-use CPU still fails its independent 5%
limit; the other measured CPU/RSS windows satisfy theirs. C4 p50 increased
in 37 cases and p95 in 32. The largest C4 p95 increase was
`broad-all-64/global-wide-four-properties`, 3.558823 → 22.867182 ms
(+19.308359 ms); `shape-distinct` p50 was 7.435451 → 10.912653 ms
(+3.477202 ms). C1 isolated p50 increased in 22 cases and p95 in 19;
`shape-with-aggregate` p95 was 46.009458 → 71.058896 ms (+25.049438 ms).
Retain all faster and slower cases; counts of favorable cases are not an
acceptance rule. There is no performance recovery claim or immediate rerun to
obtain favorable values. Construction CPU/RSS remains separately unresolved.

Evidence: `/private/tmp/graphite-a65-cde07c1b-explicit-native/`, including
`comparison.json`, `response-verification.json`,
`independent-metric-verification.json`, raw receipts and host observations.
Archive SHA-256:
`c2a3df0af9e2a783419356d1af8fac318bdfdbc1ab8cac65d17c832d21f4b458`.


Offline decomposition of the same first-use receipts attributes +0.41 s of the
+0.46 s to user ticks and +0.05 s to system ticks (100 Hz on both sides).
The largest cold single-request body-time increase is `shape-group-count`,
282.73 → 381.69 ms (+98.96 ms), with overlapping distinct/collect/order work.
Those are one-shot overlapping request observations, not per-request CPU or
latency distributions. Full 73-case timelines and overlap bounds are retained
in `first-use-analysis.json` and `.csv` alongside this run.

A read-only ownership audit found four long-lived mapped readers (nodedata,
nodeoffsets, callsite-string-index and callsite-ordinals); other normal graph
loaders decode owned values or release their input after CSR construction.
The already-captured a65/f78 page snapshots contain 439 → 1,908 total VMAs,
with 256 → 1,728 graph-file mappings. Reusing all four persistent-reader anchors
could remove 256 mappings but would leave 1,216 additional cold anchors.
These are structural counts, not performance evidence. The mapped loader code
is unchanged from f78 to cde, but no cde VMA capture is claimed. The mostly
user-mode increase, unsupported nodedata-only probe and similar residency do
not justify implementing a shared-anchor candidate. Continue attribution of
cold user-mode work; no new code or run was introduced by this audit.


**Low-frequency user call-chain diagnosis, not recovery.** The existing private
perf passed a small non-Graphite DWARF-unwind smoke without rebuilding either
sealed product. A single a65/cde first-use pair then used `cpu-clock:u -F 199
--call-graph dwarf,16384 -m 256` with enable/disable ACKs bracketing the original
73 complete responses at concurrency four across all 64 graphs. All typed
responses and 3,535 pre/post seals passed. Lost/throttle records were zero.
There were 278/266 total samples and 104/90 scalar-decoder samples: 91/80 through
`validate_property → bounded_call_site_groups` and 13/10 through
`scalar_records_valid → collect_prefix`. All 194 decoder stacks had actual
`routes::run_cypher` ancestry and identifiable direct callers. Unknown leaf
symbols affected 7.19%/11.28% of all samples, primarily libc; this is not the
same as unwind failure. No single-frame stacks occurred. Absent inline frames
or unsampled background work cannot be treated as proof of absence.

This run did **not** reproduce the formal CPU regression: process user/system
were 148/13 versus 145/11 ticks at 100 Hz. Recorder startup introduced
123.368/121.893 ms between readiness and enable ACK; ACK to first send marker
was 0.354/0.495 ms. These additional gaps and profiling overhead mean this run
supports caller identification, not performance recovery or a causal cost
allocation. The next specific question is whether the readiness-to-request
gap changes the observation; no product delay or mapping change is introduced.
Evidence is `/private/tmp/graphite-callchain-diagnostic/`, including full
per-thread samples, period weights, stacks and timing markers. Raw archive
SHA-256: `b996305912dcc1d34d1463cfa2624e6c212596ab0e7d095d20f98fc74b222203`.


**Readiness-delay control (same cde binary; diagnostic only).** A predeclared
four-process sequence used delay targets 0/125/125/0 ms, the same sealed cde
binary and head real64 inputs, with no profiler, metrics request, smaps capture,
prewarming or C4 disabling. Actual readiness-to-dispatch intervals were
0.454/135.324/136.121/2.013 ms. All 292 complete typed responses matched the
formal cde oracle; all 3,535 source/input/binary seals passed before and after.

| Trial / target delay | First-use user/system ticks (100 Hz) | First-use CPU |
| --- | ---: | ---: |
| 1 / 0 ms | 127 / 19 | 1.46 s |
| 2 / 125 ms | 140 / 10 | 1.50 s |
| 3 / 125 ms | 140 / 13 | 1.53 s |
| 4 / 0 ms | 142 / 11 | 1.53 s |

All delay windows recorded zero user/system tick changes, whose 10 ms
resolution cannot prove absence of all execution. Added waiting did not
consistently reduce CPU: both delayed observations lie within the two
zero-delay observations. Zero delay also did not reproduce the formal 1.79 s.
The host monitor retained ordinary supervisor/system-service CPU variability;
this is not an isolated-run performance claim. No trial was discarded or rerun,
no delay is introduced into the product, and formal acceptance remains failed.
Evidence: `/private/tmp/graphite-ready-delay-diagnostic/result.json` and raw
archive SHA-256 `6c52e86c5e118a76135e15dc8c828ac59f6615843570f6970e427786eb255114`.


### Attempt061 — reuse completed scalar framing proof during ordered validation (2026-11-30)

**Hypothesis and scope.** The sampled cold query path spends substantial work
in `validate_property → bounded_call_site_groups → read_call_site_scalar_strings`.
A loaded immutable Graph may already have a completed true scalar-domain
certificate from an earlier query. Ordered validation nevertheless repeats the
complete variable-length framing and four string-ID bounds checks for each
posting. Reusing that existing proof can remove redundant decoding without
changing persisted facts or bypassing CSR-to-graph correspondence. This is a
specific reduction of already-proven work, not an established explanation of
the entire cde CPU regression. A cold ordered query that arrives before the
certificate is available receives no such shortcut.

The candidate observes only an already-published true certificate; it does
not initiate or wait for another full scan. In that mode the existing local
bitmap represents expected/unvisited type-index members. Every posting must
pass range and membership checks before the existing fast scalar reader is
used. Strictly ordered unique expected IDs, one consumed bit per valid posting,
CSR structural/order checks, matching property value and exact cardinality
prove complete correspondence. There is no additional maximum-ID allocation.
Without a true certificate, the original complete reader and string-ID checks
remain. Cancellation before completion publishes neither true nor false;
final publication still follows the final checkpoint. Negative counts and
lookup/header-ID differences retain their existing semantics.

**Validation plan and decision.** Independent semantic review found no blocking
issue under the existing immutable-loaded-Graph contract. New correctness
cases cover true-certificate nonmember/truncated/absent/duplicate/missing/wrong
SID postings, negative counts, header IDs, cancellation at every proof checkpoint
with retry, and unchanged complete validation without a true certificate.
Tests must bind an actual `GRAPHITE_INDEX_FIXTURE`; their optional-fixture early
return is not evidence. Focused and complete storage library checks plus lint
ran in an isolated checkout with a private cached target. The eight ordered
tests (including four new groups) passed with the original real64 Android-00
fixture explicitly supplied; 221 storage library tests passed and all-target
storage Clippy passed with warnings denied. Optional GTY fixture variants were
not configured, so those integration paths are not claimed covered. The three
tested source files match the working tree byte-for-byte. Evidence is
`/private/tmp/graphite-certified-reader/receipt.json`; source patch SHA-256 is
`a524d70c96a669a961748adfd7ca342d3ea714bfa3be68264c0c22073c9fc0ce`.

Before any performance claim, freeze the candidate and use the unchanged
trusted b372 real64 protocol against accepted a65: all 73 queries actually
span 64 graphs, complete bodies and correctness must pass, per-stage CPU and
peak process RSS retain independent 5% limits, and per-case p50/p95 remain
separate requirements. Preserve every sample and failure. No additional
single-graph timing or altered readiness delay is permitted as evidence.
No performance gain or final acceptance is claimed at this point.

#### Frozen candidate and paired result

The `b372b054` driver paired accepted baseline `a65c8cb6` with candidate `b28e38e8`. Every query used all 64 graphs. Each arm ran the original 73 cases once at first use, twice for warmup, 20 times under four-way concurrency and 40 times in isolation. All eight correctness, scope and OOM checks passed. Independent verification matched 9,218 complete responses to their receipts, confirmed exact first-use responses for all 73 cases, reproduced all 584 per-case percentile values, and checked all six resource windows against raw CPU ticks and RSS readings. All 3,537 input seals passed before and after execution.

| Phase | CPU seconds, a65 → b28 (change) | Peak process RSS bytes, a65 → b28 (change) |
| --- | --- | --- |
| Load to registry readiness | 25.83 → 24.01 (−1.82, −7.05%) | 3,956,731,904 → 3,970,523,136 (+13,791,232, +0.35%) |
| First use | 1.31 → 1.75 (+0.44, +33.59%) | 5,140,205,568 → 5,141,127,168 (+921,600, +0.018%) |
| Four concurrent queries | 8.42 → 8.48 (+0.06, +0.71%) | 5,192,810,496 → 5,197,557,760 (+4,747,264, +0.091%) |

First-use CPU exceeded its independent 5% limit. User CPU rose from 1.23 to 1.64 s, and system CPU rose from 0.08 to 0.11 s. Registry readiness took 24,740.845 → 22,897.491 ms. Startup through consumption of all first-use bodies took 25,250.602 → 23,576.791 ms. Under concurrency, p50 was slower in 41 of 73 cases and p95 in 38. The largest p50 increase was `shape-traverse-filtered`, 15.968 → 23.286 ms (+7.318 ms). The largest p95 increase was `targeted/global-wide-class-pair`, 17.027 → 25.327 ms (+8.300 ms). In isolation, p50 was slower in 41 cases and p95 in 39.

**Decision.** Cumulative native performance acceptance failed. Attempt 061 remains under investigation. Its first-use user CPU excess over a65 was +0.41 s, the same as in the separate `cde07c1b` pair. The two runs used separate baseline observations and do not establish an incremental benefit. Build/save remains a separate acceptance boundary. Raw responses, per-case samples and host activity are retained in `/private/tmp/graphite-a65-b28e38e8-explicit-native/`. Archive SHA-256 is `519c1425fda31641bb1660cd653e7d430cb9e3053479cb3a02a6ff566b4702d0`.

#### Crossed graph directories

A second run exchanged the two original 64-graph manifests. Their paths and hashes traded places, while each binary retained its original SHA-256, source tree and product identity. Combining the two runs gives one first-use CPU observation per cell.

| Binary | Original BASE64 directories | Original HEAD64 directories |
| --- | ---: | ---: |
| `a65c8cb6` | 1.31 s | 1.46 s |
| `b28e38e8` | 1.30 s | 1.75 s |

Both binaries used more CPU on HEAD64. Physical file placement, supplemental fact files, run timing and fixed arm order limit causal attribution. The crossed run verified all 3,537 input seals before and after execution, all 9,218 response receipts and 73 exact query pairs. Each binary’s 73 first-use response hashes also matched its original run. The original performance acceptance failure stands. Evidence is in `/private/tmp/graphite-a65-b28-crossed-inputs/`. Raw archive SHA-256 is `dda4439ab9e0bdfe97bc3ed649c837dcc091f3f9a26f6d0baf10a1d9c0439f9a`.

### Same binary with byte-identical graph files

The sealed `b28e38e8` binary read the original HEAD64 directories first, then 64 private directories. Each private directory hardlinked 23 legacy files from BASE64 and nine fact files from HEAD64. All 2,048 files matched their HEAD64 counterparts in length and SHA-256. First-use CPU went from 1.63 to 1.41 s (0.22 s less user CPU, system CPU unchanged), load CPU from 22.88 to 24.00 s, and pressure CPU from 8.49 to 8.31 s. This single fixed-order pair cannot isolate the effect of file placement from run order or cache state. Attempt 061 still has no verified performance gain, and cumulative performance acceptance remains open.

All 5,587 input seals passed before and after execution. All 9,218 complete-response receipts passed, and both arms matched the 73 formal query results across all 64 graphs. Creating the hardlinks increased the link count by one and changed `ctime` on 2,048 original files. The preparation archive SHA-256 is `d41a2a4237558a8dda0b185b5cd79c379a1af573b31ef4dad7b2633703167b6b`. The completed evidence archive SHA-256 is `0989f10c7cb1a44fe2ed7505dd815e8ff08e4f324a537b6b3a756fa173dc9343`.

### Attempt062 — publish scalar validity from a completed ordered proof (2026-11-30)

**Hypothesis and scope.** Attempt061 consumes an existing scalar certificate but
ordered validation does not publish one, even after proving the same record
framing and string-ID facts over the exact CallSite domain. Publish a positive
scalar certificate at that existing completion boundary so later scalar and
ordered requests can reuse the proof. This removes potentially repeated work;
it does not explain the whole first-use regression or guarantee a gain when
concurrent proofs finish before they can observe one another's publication.

The candidate starts from `22b48f7f`, retaining Attempt061 and the hosted fixture
coverage correction. Accepted performance baseline remains `a65c8cb6`; `b28e38e8`
is the preceding measured candidate, not a substitute acceptance baseline.
After the original final cancellation check, a successful ordered proof that
did not already consume a scalar certificate publishes scalar `true` before
its ordered slot. Exact domain coverage, complete framing and all four valid
string IDs imply the scalar contract. A failed CSR never implies scalar
`false`; malformed nodes still decline the optimization and leave encounter-
ordered errors to the existing evaluator. Cancellation adds no publication.
There is no new scan, allocation, waiting lock, loading work or readiness delay.

The earlier cold-count diagnostic recorded 128 attempts and 64 lost publications
for ordered property 2, not for scalar validity. Scalar validity had 64 attempts
and 64 publications without duplication. This attempt may reduce repeated
framing checks but does not eliminate concurrent duplicate CSR proofs. It is
not a cache-locking change.

**Rejected alternative.** An eager scalar scan in server registry preparation,
after fingerprinting and before publication, would explicitly charge the work
to loading but also touch previously cold permanent mappings. The retained
page-state diagnostic observed candidate readiness RSS of 3,817,324,544 bytes;
the matching baseline loading peak of 3,959,185,408 bytes leaves approximately
339,820,134 bytes under its 5% ceiling. Across first use, candidate nodedata RSS
increased from 4,096 to 784,912 KiB, with offsets also growing. Those observations
include other queries and do not measure a scalar-only scan, so they do not
prove an eager candidate would violate the limit. They provide no basis to
assume that scan fits the loading headroom. Registry preparation also has no
cancellation token; another full scan would extend its uncancellable work.
The eager alternative was not implemented or measured. Reusing the existing
successful proof avoids introducing either cost.

**Correctness and acceptance plan.** Added tests cover cold ordered success and
concrete results, scalar cache reuse and hot cancellation, cancellation at every
cold proof checkpoint with neither certificate published and successful retry,
bad CSR with independently valid scalar records, and malformed records or
invalid unselected string IDs that must not certify. Tests use the existing
fixture shell and honor its CI fixture requirement; an optional-fixture early
return is not execution evidence. Independent review passed, followed by 12/12
fixture-backed ordered tests, 225/225 storage library tests and all-target
Clippy with warnings denied. Host and private guest source hashes matched
before and after verification. Other optional external fixtures were not
configured and are not claimed covered. Evidence is
`/private/tmp/graphite-reciprocal-proof/receipt.json`; log SHA-256 is
`d5e0f7f533ab3a5a9c8336fba6c3431d4ce1ed78e2c329ab1179f4edf844cd88`.

**Pre-run expectations.**

| Boundary or requirement | Evidence / decision |
| --- | --- |
| Correctness and cancellation | Independent review, 12 fixture-backed ordered tests, 225 library tests and Clippy passed; production stability measurement pending |
| Loading CPU and peak RSS | No new loading work by design; representative measurement pending |
| First-use CPU and peak RSS | Pending; each retains its independent 5% limit against a65 |
| Multi-graph query p50/p95 | Pending; no latency gain claimed |
| Startup through complete first-use bodies | Pending; cannot hide work moved between phases |
| Construction/save | Separate boundary; no construction/save changes in this attempt |
| Keep/revert | Pre-run decision. The completed pair and acceptance decision are recorded below |

Performance validation follows correctness checks using the unchanged
trusted b372 real64 protocol with the original persisted 64-graph manifests:
73 cases, actual 64-graph request scope, four concurrent requests, complete body
consumption, original warmup/pressure/isolated stages and all input seals. Keep
all samples and failures; compare per-case p50/p95 and each operation's CPU/RSS
independently. The crossed-input and hybrid diagnostics do not replace these
acceptance inputs or limits.

### Original 64-graph pair for `0434df9b`

The frozen release CLI and a65 ran the trusted b372 protocol once on the original BASE64 and HEAD64 manifests. Each of the 73 queries addressed all 64 graphs. All 73 response pairs matched exactly, all 9,218 complete-body receipts passed length and SHA-256 checks, and capacity and OOM checks passed. Independent verification reproduced 584 per-case quantiles and six CPU/RSS windows. The driver verified all 3,539 input seals before and after execution.

| Stage | CPU seconds, a65 → 0434 | Peak process RSS bytes, a65 → 0434 |
| --- | --- | --- |
| Load to registry readiness | 24.87 → 26.21 | 3,958,415,360 → 3,967,209,472 (+0.222%) |
| First use | 1.75 → 1.72 | 5,134,155,776 → 5,143,830,528 (+0.188%) |
| Pressure | 8.55 → 8.22 | 5,183,717,376 → 5,184,061,440 (+0.007%) |

**Cumulative native performance acceptance failed.** Loading CPU increased by 1.34 s (+5.388%), above the 5% limit. User CPU fell from 19.11 to 18.70 s while system CPU rose from 5.76 to 7.51 s. Registry readiness took 23,670.97 → 26,314.76 ms, and startup through complete first-use bodies took 24,386.89 → 26,980.19 ms. This comparison cannot attribute the loading difference to the proof change or establish an incremental gain over b28. The run recorded host background activity and used uncontrolled filesystem cache state.

Under four-way pressure, 40 cases were faster and 33 slower at p50, and 39 were faster and 34 slower at p95. Relationship histogram p95 went from 98.02 to 108.65 ms (+10.63 ms), and wide wrapped case-insensitive distinct from 50.39 to 57.06 ms (+6.67 ms). In isolated repeats, 43 cases were faster and 30 slower at p50, and 47 were faster and 26 slower at p95. The `shape-with-aggregate` p95 went from 45.39 to 69.36 ms (+23.97 ms). Construction and save were outside this pair. The complete evidence archive SHA-256 is `fc8f9bbb5ca8f75a37b431d2b1b4fb5e68c14b16e214e9a97bb378884f5e9f28`.

### First-use proof work on the same 64 graphs

In one instrumented four-concurrent-request execution of the 73 first-use queries on HEAD64, the ordered and scalar proof methods together performed 17,240,027 full record-framing checks on `b28e38e8` and 11,906,284 on `0434df9b` (5,333,743 fewer). Ordered full checks went from 12,188,113 to 7,100,826 and independent scalar checks from 5,051,914 to 4,805,458. Ordered prefix reads increased from 7,597,277 to 13,245,773. Full checks decreased on 41 graphs, were unchanged on 20 and increased on three. On 44 graphs the ordered proof published the scalar certificate first. All 60 scalar scans on the candidate counted toward its total, including the 40 whose result another proof had already published.

Both binaries returned all 73 expected responses, verified against the formal oracle (146 complete bodies). All 3,539 original input seals passed before and after execution. All proof events mapped to the 64 graphs with no overflow or incomplete attempt. Retain Attempt 062 for the verified reduction in full checks in these two methods during this execution. Instrumentation can affect scheduling. Incremental CPU and latency benefits remain unproven, and cumulative performance acceptance remains open. Raw evidence archive SHA-256 is `66fdbadeb6311873b2914ae701c3c3b76086e9f5c3635f9f0e9b4400083b4b8b`.

### Attempt063 — let an in-flight scalar scan reuse a completed positive proof (2026-11-30)

In the instrumented Attempt 062 run, 40 of 60 scalar scans finished after another validator had already published the result. Those counts do not establish how many rows remained when publication occurred. This prototype checks for a completed positive certificate before rows 0, 1,024, 2,048 and so on, after the existing per-record cancellation and work-budget check. On a hit it skips the remaining record reads and reaches the original final check. A concurrent negative result leaves the scan's encounter order intact. The new branch also runs on scans that receive no concurrent certificate.

The fixture-backed tests use a controlled 1,100-row domain. A poll callback invokes the actual ordered validator after the first probe. The cases cover takeover, errors at the takeover and final checkpoints, full polling without publication, and encountering a late malformed row after another scalar scan has published a negative result. Independent semantic review passed. All 15 ordered tests ran against the explicitly supplied real fixture, all 228 storage library tests passed, and all-target Clippy passed with warnings denied. The three source hashes match the private guest before and after validation. Other optional external fixtures are not claimed covered. Evidence: `/private/tmp/graphite-scalar-handoff/receipt.json`; log SHA-256 `7d439a08a1c05ddb95e23fb363b5e790bcff815a498a4a7861aeb4eefbd3e5e3`. The original protocol results follow below. Loading, first-use CPU/RSS, complete-response p50/p95 and startup through first use retain their existing boundaries. Construction and save are outside this hypothesis. Future work-count diagnostics must count the rows actually decoded on an early exit. Multiplying completed scans by domain size would overstate their work.

### Original 64-graph pair for `c0a17eaa`

The uninstrumented candidate and a65 ran the trusted b372 protocol once on the original HEAD64 and BASE64 graph directories respectively. All 73 query pairs matched exactly across the actual 64-graph scope. All 9,218 complete-response receipts passed length and SHA-256 checks, all 3,541 input seals passed before and after execution, and capacity and OOM checks passed. Independent verification reproduced 584 per-case percentiles and all six CPU/RSS measurements.

| Stage | CPU seconds, a65 → candidate (change) | Peak process RSS bytes, a65 → candidate (change) |
| --- | --- | --- |
| Load to registry readiness | 24.83 → 25.44 (+0.61 s, +2.46%) | 3,968,176,128 → 3,974,778,880 (+6,602,752 B, +0.166%) |
| First use | 1.75 → 1.69 (−0.06 s, −3.43%) | 5,143,482,368 → 5,153,882,112 (+10,399,744 B, +0.202%) |
| Pressure | 8.43 → 8.68 (+0.25 s, +2.97%) | 5,197,242,368 → 5,198,680,064 (+1,437,696 B, +0.028%) |

**All six native resource measurements met their individual 5% limits. Query latency acceptance failed.** Registry readiness took 24,377.51 → 25,028.02 ms, and startup through complete first-use bodies took 25,089.51 → 25,675.17 ms. Under four-way pressure, 29 cases were faster and 44 slower at p50, and 25 were faster and 48 slower at p95. Group-count p95 went from 89.88 to 110.03 ms (+20.15 ms), relationship histogram from 102.00 to 114.30 ms (+12.30 ms), and WITH aggregation from 101.14 to 108.50 ms (+7.36 ms). In isolated repeats across the same 64 graphs, 24 cases were faster and 49 slower at p50, and 35 were faster and 38 slower at p95. Traversal count had the largest isolated p95 increase, 34.99 → 36.44 ms (+1.45 ms).

This cumulative a65 comparison does not isolate Attempt 063's effect. Filesystem cache state was uncontrolled, and the run retained host background activity. Construction and save have a separate measurement boundary. Complete evidence archive SHA-256 is `3ddf5f44e1f7e12f3b0b003b832dd29af70730cec29476cd20f6767b55c7dac6`.

### Warm four-concurrent-request callchain diagnostic for `c0a17eaa`

The sealed a65 and c0 binaries ran the original first-use and warmup stages, followed by the same 73 cases repeated 20 times at concurrency four on the original BASE64 and HEAD64 inputs. Sampling used `cpu-clock:u` at 199 Hz with DWARF stacks, enabled only for pressure through consumption of the last response body. All 3,358 complete bodies matched the formal oracle and actual 64-graph scope; all 3,541 original input seals passed before and after execution. This private diagnostic stopped after pressure and did not replace the full acceptance protocol.

The two arms retained 1,580 and 1,604 samples, all inside the complete-body pressure window, with no reported lost or throttled samples. Their dominant leaf was the `PartitionPlan::rows` source closure (1,009 and 1,040 samples). Address mapping against the sealed ELF and recorded executable mappings places 918/940 samples in the inlined `sweep_edges` loop and 42/44 in the source-ID ascending check. This is an instruction/source inference without line-number DWARF; sampled instruction positions are not precise cycle accounting. Group-key hashing was another shared hotspot. These distributions locate work but do not establish the cause of the formal latency regression or a candidate improvement.

Request intervals use CLOCK_MONOTONIC from pre-send through body EOF. Of all samples, 1,576/1,595 overlap multiple active requests, so intervals cannot attribute CPU to a particular query or server thread. Enable acknowledgement to first send was 0.276/0.661 ms, and last EOF to disable acknowledgement was 1.071/1.176 ms. Unknown leaves numbered 17 in each arm; 1,563/1,591 stacks contained an unknown frame, mostly deeper libc frames. There were no single-frame samples, but that does not prove perfect unwinding. User-CPU sampling cannot diagnose off-CPU waits. Profiler attachment, read-ahead/cache state and recorded host background activity remain limitations. Both recorders exited after SIGINT without escalation and were reaped. Evidence is retained at `/private/tmp/graphite-warm-pressure-c0/`; raw archive SHA-256 is `3b7f03675e055868d04dc69f6e22575beef8b11f6eceed71ed1ef583c3d8481b`.

## Attempt 064 — retain the first representative of a sorted edge partition (2026-11-30)

The warm a65/c0 diagnostic above locates most sampled user CPU in the edge sweep. Its rank-selection/packed-first comparison region contained 85/108 samples across the two arms; this includes work that must remain and is not an estimate of possible savings. The hypothesis is to avoid comparing each later edge against a slot's representative when the traversal already proves the first edge is earliest.

The existing caller supplies `rank=None` only after every selected source-tag list passes its strict ascending-ID check. A slot includes the source tag, edge label and destination tag; within that slot, source IDs and then original CSR positions increase. The candidate records the representative on the first accepted edge and counts subsequent edges without recomputing its position. The explicit-rank fallback retains its minimum comparison for every edge. Filtering, count accumulation, source-node cancellation polling, final ordering and provenance remain unchanged. The existing strict check is retained: the storage sorted flag permits equality and is not substituted for it.

Independent source review found the shortcut valid for loaded graphs. The extended correctness test covers later source nodes sharing a slot, a filtered edge leaving a position gap, explicit reverse ranks selecting a later visited source, and outgoing/incoming multi-graph results against the retained matcher. Valid IDs and derived ranks are bounded by the signed-32-bit node capacity, so the packed-zero sentinel is not reachable. All 29 partition tests passed with the real 48,553-node core-JAR fixture, including the existing reversed-index cases. The full Cypher library passed all 414 tests and all-target Clippy passed with warnings denied. The first full-library run passed 395 tests and failed 19 while creating fixture hardlinks across filesystems (EXDEV); the original failure log is retained. Moving only the temporary output directory onto the fixture filesystem allowed the complete suite to run; the passed targeted suite was not repeated. All 30 fixture file seals and the source hash matched afterward. Other optional external fixtures are not claimed covered. Evidence: `/private/tmp/graphite-partition064-verify/receipt.json`; successful full-library/Clippy log SHA-256 `057b2771fe2a88ee49559de5c41b17bb695a739f76021e3c6e49cad5eefdb5bd`. The completed cumulative pair against a65 is recorded below.

### Original 64-graph native pair for `691c7734`

The frozen release CLI and a65 used the original HEAD64 and BASE64 directories and trusted b372 driver. All 73 paired query results matched across their actual 64-graph scope. All 9,218 complete-body receipts, 3,543 pre/post input seals, capacity and OOM checks passed. Independent verification reproduced 584 per-case percentiles and all six CPU/RSS measurements.

| Stage | CPU seconds, a65 → candidate | Peak process RSS bytes, a65 → candidate |
| --- | --- | --- |
| Registry readiness | 24.40 → 22.44 (−1.96 s, −8.03%) | 3,970,670,592 → 3,979,632,640 (+8,962,048 B, +0.226%) |
| First use | 1.50 → 1.56 (+0.06 s, +4.00%) | 5,146,394,624 → 5,148,614,656 (+2,220,032 B, +0.043%) |
| Pressure | 8.29 → 8.26 (−0.03 s, −0.36%) | 5,189,738,496 → 5,194,092,544 (+4,354,048 B, +0.084%) |

**All six resource measurements met their independent limits. Query latency acceptance failed.** Registry readiness took 23,409.19 → 21,673.23 ms, and startup through complete first-use bodies took 24,103.68 → 22,373.61 ms. Under four-way pressure, 34 cases were faster and 39 slower at each of p50 and p95. In isolated repeats, 17 were faster and 56 slower at p50, and 20 were faster and 53 slower at p95. The relationship histogram pressure p95 was 102.696 → 101.403 ms and group count was 101.128 → 101.150 ms. Isolated group-count p95 rose from 50.871 to 54.302 ms.

Two cases illustrate the remaining tails. For the broad four-property query, four-way p95 was 2.948 → 48.551 ms (+45.603 ms). One baseline request and two candidate requests exceeded 40 ms out of 20 repeats per arm. The second-slowest repeat determines p95 here. The maximum was 46.850 → 48.602 ms and isolated p95 was 0.757 → 0.756 ms. For WITH aggregation, four-way p95 was 86.682 → 98.052 ms (+11.370 ms) and isolated p95 was 65.628 → 65.638 ms. Response bodies were identical across all repeats in both arms for each case (42,038 and 45,026 bytes respectively). Other queries were in flight during the slow responses. Client receipts do not separate dispatch waits, engine work and serialization. The host recorded background activity and filesystem cache state was uncontrolled. This cumulative comparison cannot establish an incremental latency gain from Attempt 064. Complete evidence archive SHA-256 is `1ff44b6ffc4bf3b46568ac71c4ce0b3798ae43d096a6039b6d874590fe7b5fc2`.

### Request stages under four-way pressure

A private diagnostic instrumented the same handler, blocking-pool, executor and response-construction boundaries on a65 and 691. Both used their original 64-graph inputs. Per arm, the driver ran 73 first-use, 146 warmup and 1,460 pressure requests. All 3,358 complete typed bodies matched their original oracles. Every request had a unique completed server slot and ordered client timestamps through EOF. All 3,543 original input seals passed before and after. During preparation, a bytewise patch check stopped before compilation because Git abbreviated blob IDs to seven digits on the guest and eight on the host. Fixing the abbreviation at eight made both full source patches and the driver patch match exactly.

The four-property pressure p95 reversed the formal pair's direction, from 39.507 to 3.107 ms in the diagnostic. The slowest requests on both arms still took 48.356 and 45.131 ms. Of these, 47.908 and 44.726 ms elapsed between the blocking worker starting and the executor returning. The owner thread consumed 0.314 and 0.293 ms of CPU in that interval. The actual query searches four fields for `get` and returns at most 200 rows. All 200 returned rows came from the first source, `fixture-android-00`. Its identical dictionaries and indexes in both arms contain 27,759 matching postings over 100,655 CallSite nodes. This exceeds the 12,581-posting threshold for a dense scan. The first 65,536-record chunk takes the Rayon parallel filter. Owner-thread CPU excludes that work, and the timestamps do not separate Rayon execution, scheduling or time waiting for the result.

For WITH aggregation, diagnostic p95 was 101.810 → 106.207 ms. In the two requests at that rank, worker start through executor return took 101.453 → 105.522 ms, including 56.678 → 84.244 ms of owner-thread CPU. Blocking-pool dispatch took 0.007 → 0.013 ms, and response construction took 0.074 → 0.091 ms. The certified grouped-WITH path traverses the 64 sources on the owner thread, combines posting counts by string, selects the bounded output and reconstructs its provenance. Other queries share that grouping code, so the earlier whole-pressure hash samples cannot establish how much of this WITH request any one operation consumed. Instrumentation can affect scheduling. Handler entry follows request-body extraction; first-read time means completion of the first successful client chunk read, and the post-encoding interval also includes cleanup and runtime dispatch. The diagnostic locates work inside execution and leaves the formal latency failure in place. All per-request stages, identities and complete bodies are retained in the archive with SHA-256 `c0d2824f6aafeb17512b1ef7b146f5ba3d0988fade1f178835c8dfea68f0721d`.

## Attempt 065 — bounded serial prefixes for certified dense CallSite scans (2026-11-30)

The request-stage diagnostic above identifies a dense raw sweep that prepares 65,536 records for a compact output of 200 rows plus its continuation probe. In the original first Android source, the 201st matching row is the 690th CallSite; successive 256- and 512-record chunks contain 207 matches. The hypothesis is to avoid preparing the rest of the first large chunk when a small output bound already permits termination. This is a work-reduction hypothesis, not a measured latency gain.

Against parent `29ff3aff6f9da1be0212d64a343c06e61a7a37b1` (product code equivalent to `691c7734`), only the existing compact simple-property projection can enable the new prefix. It requires no aggregation, ORDER BY or DISTINCT, one empty seed, a non-relaxed predicate and a total skip/limit/probe bound of 1–256. A local or inherited work budget disables it, preserving the original checkpoint accounting. Within that projection, only a flat indexed OR that selected the dense raw-sweep fallback qualifies. A completed positive scalar-domain certificate on that exact immutable Graph is also required. The new certificate accessor only inspects the cached proof; it never initiates a cold domain scan. Missing or negative certificates retain the original chunk size and error behavior.

Qualifying raw sweeps start at 256 records and double up to the existing 65,536 cap. Posting-merge streams retain their existing growth policy; ordinary raw and materialized scans retain their previous chunk size. Filtering, encounter order, projection, continuation probing and cross-source provenance are unchanged. The shared inherited-budget predicate replaces equivalent copies in the optional/unwind paths.

Independent review and source-sealed verification passed. Five dense-prefix tests exercised cold and certified behavior, exact row values and provenance across two sources, continuation, cancellation, local/ancestor budgets and a malformed late record that must decline certification. The fixture-backed cases actually ran against the persisted core-JAR graph, with all 30 files sealed. Its smaller CallSite domain is not evidence of a 65,536-record read. Two scalar-certificate tests and all 15 ordered tests also ran with that fixture; the complete Cypher and storage libraries passed 419 and 228 tests respectively, followed by all-target Clippy for both packages with warnings denied. All eight source hashes and 30 fixture hashes matched after validation. Other optional external fixtures are not claimed covered. Evidence: `/private/tmp/graphite-dense-prefix065-verify/receipt.json`; check-log SHA-256 `5da5d7a56d97ced161bbd10b82693edf681ab0bee458ff8eb94d97dc4882ccd7`.

### Original 64-graph native pair for `7c5ac178`

The a65 baseline and `7c5ac178` candidate used the original BASE64 and HEAD64 inputs and the trusted b372 driver. All 73 paired typed results matched over their actual 64-graph scope. Independent checks verified 9,218 complete-body receipts, 584 per-case percentiles, all six resource windows, capacity and OOM. All 3,545 input seals passed before and after. The measured CLI has SHA-256 `5cb8238a4a7a79fa54d0787b02a41c2662bf67d99b81a583161efed23302aafa`. The later hosted head `d5db8258` changed three documents and the Rust workflow. It has the same product source, but the identity algorithm includes those files, so the canonical identities differ. This measurement belongs to `7c5ac178`.

| Stage | CPU seconds, a65 → candidate | Peak process RSS bytes, a65 → candidate |
| --- | --- | --- |
| Registry readiness | 23.25 → 23.14 (−0.11 s, −0.47%) | 3,965,554,688 → 3,965,583,360 (+28,672 B, +0.0007%) |
| First use | 1.39 → 1.80 (+0.41 s, +29.50%) | 5,138,153,472 → 5,139,275,776 (+1,122,304 B, +0.022%) |
| Pressure | 8.11 → 7.68 (−0.43 s, −5.30%) | 5,192,253,440 → 5,194,764,288 (+2,510,848 B, +0.048%) |

**Five of six resource limits passed. First-use CPU and per-case query latency failed acceptance.** At 100 ticks/s, first-use user ticks rose from 121 to 162 and system ticks stayed at 18. Readiness took 22,486.514 → 22,436.660 ms. Startup through the last first-use body took 23,122.358 → 23,161.623 ms.

For the broad four-property query, four-way p50/p95 were 1.421/2.541 → 0.895/1.677 ms, and isolated p50/p95 were 0.675/0.703 → 0.549/0.594 ms. The largest four-way p95 increases were group count, 85.632 → 92.490 ms (+6.859 ms), and Cartesian product, 2.684 → 8.863 ms (+6.179 ms). Group-count four-way p50 was 63.357 → 65.402 ms and isolated p95 was 41.776 → 41.467 ms. Four-way p95 for WITH aggregation was 88.123 → 84.611 ms and for the relationship histogram it was 104.751 → 99.226 ms. Across all 73 cases, faster/slower counts were 44/29 at four-way p50 and 38/35 at p95, and 30/43 at isolated p50 and 26/47 at p95.

This single cumulative pair cannot attribute those changes to Attempt 065. Filesystem cache state was uncontrolled and the host preflight recorded the identified long-running supervisor at 58.3% CPU. Construction was outside this pair. Raw evidence archive SHA-256 is `187218abce8df7f23b81cafacb81ba189af8135d7c3e97529b954c7676ac3e69`; the independent checks are in `/private/tmp/graphite-a65-7c5ac178-explicit-native/`.

### Post-065 group-count callchain diagnostic (no product change)

A separate diagnostic used the same sealed a65 and `7c5ac178` release binaries, original BASE64/HEAD64 inputs and all 3,545 input seals. It retained the original 73 first-use and 146 warmup requests per arm, then issued a predeclared 256 `shape-group-count` requests at concurrency four, each querying all 64 graphs. All 475 complete bodies per arm matched typed oracles; the 73 initial raw-body hashes also matched the corresponding formal run. Source, binary and input checks passed before and after. The private driver exited zero and its processes were reaped. No product was rebuilt or changed.

Only the 256-request pressure window was sampled, using `cpu-clock:u` at 199 Hz with DWARF stacks (16,384 bytes). Enable ACK preceded the first send by 0.270/0.618 ms (base/head); disable ACK followed the final complete body by 1.284/0.789 ms. All 2,085/2,092 samples were inside that window. Both recorded ELF build IDs matched the sealed server binaries. Lost-sample, throttle and unthrottle records were zero. There were 5/7 unknown leaf symbols and zero empty or single-frame stacks. Every stack contained an unknown bottom frame; this is not evidence that every unwind failed. Only 1/0 stacks contained an unknown frame before the observed bounded-grouping caller. Raw stacks, per-thread counts and period weights remain available.

| Disjoint leaf classification | a65 samples | 7c samples |
|---|---:|---:|
| SipHash write | 886 | 928 |
| HashMap entry | 344 | 365 |
| hash_one | 309 | 281 |
| PropertyValues next | 150 | 158 |
| bounded groups body | 108 | 98 |
| memcmp | 86 | 62 |
| HashMap reserve/rehash | 63 | 57 |
| Other (including unknown leaves) | 139 | 143 |

The actual stacks connect hashing and map operations through `bounded_call_site_groups`, `grouped_call_site_property`, the executor and `query_job`; attribution does not rely on thread names or overlapping execution. The bounded-grouping caller appeared in 2,076/2,084 samples. Inclusive rehash counts (568/575) overlap other classifications and must not be added to the leaf table. Period sums correspond to **sampling estimates** of 10.477/10.513 user CPU seconds, not exact process CPU measurements. Both arms spend similar sampled work in the same grouping/hash path. This does not identify the cause of the formal regression.

The homogeneous 256-request sequence changes competition from the original mixed workload and sampling adds overhead. It neither replaces mixed-workload p50/p95 acceptance nor establishes first-use, CPU, RSS, construction or stability recovery. No optimization was selected from these sample differences. The first non-root archive attempt failed because raw perf files were root-owned; its partial archive was retained. A read-only privileged archive succeeded without rerunning the measurement. Evidence is under `/private/tmp/graphite-group-count-7c/`, including `summary.json`, raw stacks and `raw.tar.gz` (SHA-256 `f0a2af2d3c303ef5d005c42694172dd3a0732d5939b27f1f1da81df367c6d4ab`). The reviewed private harness patch SHA-256 is `fdca3df3dc942e2e9ea75b0b1b26f5d8cfbd856b7f5c3b4bef3097d5cab065c6`.

### Concurrent ordered-proof observations during first use

A private diagnostic replayed the original 73 first-use queries at concurrency four on a65/BASE64, then on `7c5ac178`/HEAD64. Every request targeted all 64 graphs. At existing cancellation polls, each cold ordered-index validator observed whether another request had already validated the same graph and field. It continued its original scan and counted the remaining record reads.

| Arm and ordered field | Reader | Cold proofs | Lost publications | Observed positive at a poll | Record reads remaining when first observed |
| --- | --- | ---: | ---: | ---: | ---: |
| a65 `callee_class` | Full framing | 126 | 62 | 61 | 34,324 |
| 7c `callee_class` | Full framing | 65 | 30 | 30 | 551,405 |
| 7c `callee_class` | Prefix | 67 | 38 | 11 | 260,333 |

The `caller_class` and `callee_name` proofs each ran 64 times per arm with zero lost publications. On a65, five graphs had remaining reads when the positive proof was observed. On 7c, 24 observations on 23 graphs had **811,738 remaining reads** in total. Another 17 observations came during final membership or cancellation checks, after all reader calls. Of 63 cold scalar scans on 7c, 49 took the existing handoff, skipping 1,204,688 decodes. The actual decoder ran 3,746,571 times. All 64 a65 scalar scans ran to completion, totaling 5,051,914 decodes.

All 146 complete typed responses matched the corresponding formal oracles. All 3,545 input seals and source/binary identities passed before and after. An independent parser reconciled events with per-graph counts without overflow or missing events. The private patches added local counters and a bounded event buffer, with one metrics request after each arm's last body. This fixed-order execution shows an opportunity to reuse a completed ordered proof. The observations can change scheduling and cannot attribute the formal 0.41 s first-use CPU increase or establish a latency gain. Patches, protocol, `independent-audit.json` and raw evidence are in `/private/tmp/graphite-proof-opportunity-7c/`. The raw archive SHA-256 is `1801fe52912f48b89cd353d6a4a7affd9f22f2b6cc95f3af552b21fac6d05057`.

## Attempt 066 — merge certified source groups without a global hash table (2026-11-30)

The homogeneous 64-graph diagnostic above attributes most sampled user CPU to string hashing and HashMap entry work in the actual bounded-group query. The two arms have similar sampled work; this identifies a shared optimization target, not the cause of the mixed-load regression. The hypothesis is to merge the existing ordered CSR group headers across sources instead of hashing every local group into a global table.

The parent product is `7c5ac178`; intervening commits change documentation and CI selection. All source domains still pass the existing complete property/index/dictionary proof before aggregation. For requests without a direct or inherited work budget, a heap retains one header per source and merges equal text, summing checked counts and retaining the earliest source/node pair. Two ASCII headers use byte comparison; all other comparisons use Java UTF-16 order. Dictionary IDs are never compared across sources. The original bounded winner heap restores count/first-encounter output order, and original provenance lookup runs only for surviving groups. All groups are consumed even for a zero output limit. Aggregation auxiliary state is O(source count + output bound), excluding existing proof state and result provenance. Long common prefixes or UTF-16 comparisons may offset the saved hashing work; a performance gain is not assumed.

Requests with any work budget retain the previous HashMap loop and checkpoint order. The new merge polls through each header and at completion; it does not introduce caches, preload work or weaker hashing. Existing total-count/overflow guards, malformed-domain fallback, complete-count thresholds and output semantics remain required.

Root source review and final-source verification passed. All ten bounded-group tests actually ran against the sealed persisted core-JAR fixture. The new cases exercise supplementary/BMP-private-use ordering, equal text with different dictionary IDs, three interleaved sources and exhaustion, exact counts/provenance and first-encounter ties, zero limits, partial-progress cancellation/timeout, and direct/inherited budget fallback. Correctness-only variants preserve selected real CallSite records' method parameter/return text and local reference IDs through production Node decoding; they do not claim to remap every unselected graph node. The first focused run passed seven tests and failed three because the new fixture writer incorrectly treated variable-length CallSite scalar positions as contiguous. The original failure is retained. The writer was corrected and then strengthened to remap all selected method strings; the final ten focused tests, all 422 Cypher library tests and all-target Clippy passed on the same final source bytes. Both source hashes and all 30 fixture file seals matched afterward. Other optional external interoperability fixtures were not supplied and are not counted as executed coverage.

Evidence: `/private/tmp/graphite-attempt066/receipt.json`, SHA-256 `0e7349221ed3a2e1c3fc3a8ea872f6cd24e0f01835a9e85c82b0eec2c4c76bfa`; final full-library/lint log SHA-256 `0cefc5f414477cf38b168330cf638a87c445a00f845766ce74cbfa7ad64e7500`. Verification used checkout `b043eba2` plus the two source files, equivalent product sources to the current parent. The persisted-fixture CI stage now explicitly selects this ten-test module; hosted execution is pending. Workflow validation without ShellCheck passed; the two previously verified pre-existing ShellCheck warnings remain outside this change.

Retain this candidate for the original a65/real64 matched acceptance protocol: 73 queries each addressing all 64 graphs, complete responses, original first-use/warmup/four-way pressure/isolated stages, all original seals, per-case p50/p95 and separate CPU/RSS limits for loading, first use and pressure. The paired results follow below. The separate construction failures remain open.

### Original 64-graph native pair for `78c2364a`

The trusted b372 driver ran a65/BASE64 and `78c2364a`/HEAD64 using the original manifests. All 73 typed results matched across their actual 64-graph scope. Independent checks verified 9,218 complete response receipts, all 584 nearest-rank percentiles, all six resource measurements, capacity and unchanged OOM counters. All 3,547 input seals passed before and after. Each arm kept 73 first-use requests, 146 warmups, 20 pressure rounds at concurrency four and 40 isolated rounds. The candidate CLI SHA-256 is `c80679997ddf44f07b27a42bc908f684d3c50eb3a05a47ebfac5c49be6a6040b`.

| Phase | CPU seconds, a65 → candidate | Peak process RSS in bytes, a65 → candidate |
| --- | ---: | ---: |
| Load | 22.49 → 25.15 (+11.827%) | 3,957,907,456 → 3,973,033,984 (+0.382%) |
| First use | 1.30 → 1.37 (+5.385%) | 5,135,650,816 → 5,137,293,312 (+0.032%) |
| Pressure | 8.21 → 7.38 (-10.110%) | 5,183,373,312 → 5,139,726,336 (-0.842%) |

Four of six resource limits passed. Load CPU rose by 2.66 seconds and first-use CPU by 0.07 seconds, both above their independent 5% limits. Pressure CPU fell by 0.83 seconds. Registry readiness went from 21,343.121 to 24,117.416 ms.

| Query and concurrency | Complete-body p50 in ms, a65 → candidate | Complete-body p95 in ms, a65 → candidate |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 65.555 → 56.732 | 87.801 → 80.305 |
| `shape-group-count`, C1 | 39.520 → 43.828 | 52.217 → 46.865 |
| `shape-with-aggregate`, C4 | 77.585 → 64.247 | 88.225 → 74.425 |
| `shape-with-aggregate`, C1 | 40.875 → 44.757 | 45.715 → 45.994 |

At C4, 58 cases improved and 15 slowed at p50. At p95, 50 improved and 23 slowed. The largest C4 p95 increase was `dense/global-wide-wrapped-case-insensitive-distinct`, 52.883 → 59.227 ms (+6.345 ms). At C1, 39 improved and 34 slowed at p50, and 36 improved and 37 slowed at p95. Group count and WITH had the largest C1 p50 increases (+4.308 and +3.882 ms). WITH also slowed at C1 p95 (+0.279 ms). The largest C1 p95 increase was `dense/global-wide-callee-class`, 0.678 → 1.999 ms (+1.321 ms).

Retain the observed concurrent grouping and pressure CPU improvements. Per-case latency and the two CPU limits remain unresolved. This single cumulative comparison cannot isolate Attempt 066's contribution. Filesystem cache state was uncontrolled. Host preflight recorded the known supervisor at 81.2% CPU and the system media service at 71.5%. Construction was outside this pair. All samples, raw counters and independent audits are under `/private/tmp/graphite-a65-78c2364a-explicit-native/`. Raw archive SHA-256 is `991cc9e4ddaf2b9d0ba3a0f33f75e826092568bfed168a980b513b5ee73a895c`.

## Attempt 067 — reuse a completed same-property proof during a CSR scan (2026-11-30)

The preceding first-use opportunity diagnostic observed 811,738 record reads on 7c after another validator had already published the same immutable graph/property's positive proof. It identifies avoidable duplicate work in that execution, not the cause of the formal CPU delta or a guaranteed saving. This candidate retains Attempt 066 and allows eligible in-flight ordered validation to reuse that completed proof.

The existing public `validated_ordered_call_site` entry retains its original polling and publication behavior. A documented opt-in entry uses the same implementation with a compile-time reuse flag. Only after an original CSR checkpoint's poll succeeds does it inspect that exact property's positive slot. On success, a separate local flag distinguishes the visitor's deliberate stop from an invalid CSR. The handoff performs the final poll and returns the proven index before any local partial-coverage decision or scalar/property publication. Negative results, other fields/graphs, scalar-only certificates and cancelled publishers do not authorize it. Dictionary checks, expected-member bitmap initialization and other validation stages remain unchanged; there is no lock, preload or Graph layout change.

All five production Cypher callers use one Executor wrapper with their original cancellation callback. Direct or inherited work budgets choose the old entry, preserving checkpoint accounting. Requests without such a budget may choose the opt-in entry. Its public contract explicitly permits fewer polls during a cold handoff; warm-cache behavior is unchanged.

Root and independent source review passed. Deterministic tests trigger another real proof through a controlled callback, without sleeps or scheduler assumptions. A 3,100-record correctness domain covers handoff at the first CSR checkpoint and after 1,024 records, in both full-framing and scalar-certified modes. Success, cancellation at the original checkpoint and cancellation at the final poll are all checked against the old full path. Other cases exercise a different graph/property, scalar-only evidence, an interrupted publisher, negative CSR results and the original entry's continued polling. The Cypher test checks exact direct/ancestor budget exhaustion boundaries. All 18 ordered tests and the budget case actually ran with the required real persisted fixture; all 231 storage and 423 Cypher library tests and both packages' all-target Clippy passed on the final source. The storage suite's additional child-process invocation is not counted twice. All ten source hashes and 30 fixture seals matched before and after. Other optional external interoperability fixtures were not supplied and are not claimed covered.

Evidence: `/private/tmp/graphite-attempt067/receipt.json`, SHA-256 `1d5c45fda9efcbcf385355ac18e87afc4663ba423c6f9d5c9d30ba2991d4caa6`; full log SHA-256 `857c2f99541c2be6e410a5605ccb2003a11dedde328404df5a1196f9a4213709`. The tested checkout was `137aa4da` plus the sealed patch, whose parent product is `78c2364a`. The existing storage fixture selector includes the new cases; CI explicitly adds the Cypher budget case. Workflow validation without ShellCheck passed; the known pre-existing ShellCheck warnings were not altered.

Retain for the original a65/real64 matched protocol, with all 73 queries actually scoped to 64 graphs, full-body correctness, original stage boundaries and samples, per-case p50/p95, and separate CPU/RSS limits. The paired results follow below. The separate construction failures remain open.

### Original 64-graph native pair for `63804ae2`

The trusted b372 driver ran a65/BASE64 and `63804ae2`/HEAD64 using the original manifests. All 73 typed results matched across their actual 64-graph scope. Independent checks verified 9,218 complete response receipts, all 584 nearest-rank percentiles, all six resource measurements, capacity and unchanged OOM counters. All 3,549 input seals passed before and after. Each arm kept 73 first-use requests, 146 warmups, 20 pressure rounds at concurrency four and 40 isolated rounds. The candidate CLI SHA-256 is `309a22988394c0dd93d7aa86a9d4bd23238cd3342741f50ddf941f3d10f2fa82`.

| Phase | CPU seconds, a65 → candidate | Peak process RSS in bytes, a65 → candidate |
| --- | ---: | ---: |
| Load | 21.46 → 22.04 (+2.703%) | 3,967,639,552 → 3,976,052,736 (+0.212%) |
| First use | 1.24 → 1.32 (+6.452%) | 5,140,393,984 → 5,139,722,240 (-0.013%) |
| Pressure | 8.16 → 7.30 (-10.539%) | 5,185,327,104 → 5,138,550,784 (-0.902%) |

Five of six limits passed. First-use CPU increased by 0.08 s, from 117 to 125 user ticks with seven system ticks per arm (100 ticks/s). This 6.452% increase exceeds the 5% limit. Registry readiness went from 20,432.533 to 21,176.378 ms.

| Query and concurrency | Complete-body p50 in ms, a65 → candidate | Complete-body p95 in ms, a65 → candidate |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 69.856 → 54.514 | 100.403 → 77.628 |
| `shape-group-count`, C1 | 39.363 → 43.162 | 43.313 → 43.667 |
| `shape-with-aggregate`, C4 | 66.570 → 62.016 | 83.417 → 81.151 |
| `shape-with-aggregate`, C1 | 42.244 → 44.441 | 50.458 → 46.703 |

At C4, 53 cases improved and 20 slowed at p50, while 45 improved and 28 slowed at p95. The largest C4 p95 increases were `shape-all-nodes` (3.464 → 10.294 ms, +6.830) and `shape-cartesian` (3.348 → 8.651 ms, +5.303). At C1, 38 improved and 35 slowed at p50, while 37 improved and 36 slowed at p95. Group count was slower at both C1 percentiles (+3.800/+0.355 ms), and WITH p50 increased by 2.197 ms.

Retain the observed C4 group-count, WITH and pressure CPU results. First-use CPU and per-case latency remain unresolved. A single cumulative pair cannot attribute a timing change to Attempt 067. Filesystem cache state was uncontrolled. The host preflight recorded one long-running idle service as an exception. Construction was outside this pair. All samples, counters and audits are under `/private/tmp/graphite-a65-63804ae2-explicit-native/`. Raw archive SHA-256 is `5536204b5a6f2d55c4e3925c1c2e7db290e1356fe7ae26d98fc66102014db470`.

## Attempt 068 — replace the minimum group header with one heap repair (2026-11-30)

The original 64-graph pair for `63804ae2` retains concurrent grouping improvements but leaves group-count C1 p50 at 43.162 ms versus a65's 39.363 ms. The hypothesis is to reduce the merge's per-header heap maintenance: replace the current minimum with that source's next header through `BinaryHeap::peek_mut`, rather than separately popping and pushing. Exhausted sources are removed through `PeekMut::pop`. This targets the existing merge; the cumulative comparison does not establish that two heap repairs caused the regression.

The parent is `1bbd67484099d5b53fb874e766581591de4c75cd`, with product sources from `63804ae2`. Checked aggregation still precedes advancement, and the original cancellation checkpoints, malformed-header fallback, UTF-16/ASCII ordering, source/node provenance, and direct/inherited work-budget HashMap path remain unchanged. The guard restores heap order before the next text comparison. No proof, loading, storage or persisted format changes are included.

Source review and final-source verification passed. The ten bounded-group tests actually ran against the required persisted core-JAR fixture, covering interleaved sources and exhaustion, different dictionary IDs for equal text, Unicode ordering, checked results/provenance, cancellation and budget fallback. All 423 Cypher library tests and all-target Clippy passed. The source hash and 30 fixture seals matched before and after. Storage sources are unchanged; its suite was not repeated. Other optional external fixtures were not supplied and are not claimed covered.

Evidence: `/private/tmp/graphite-attempt068/receipt.json`, SHA-256 `34f8d60414c8fcb68a525ef9b209a0dd629b32a953d4ebbcffb9b4b72d50867c`; full log SHA-256 `9e760a040f9e78a7b71e6aea91d9bf036ea313294aeedd814c3bf170ea87f761`; tested source SHA-256 `bf433de5224195f00c9db6339bf4b3ca8dfa690ce0b38547cbd6aebed2a6acd8`.

The matched results follow below. The separate construction failures remain open.

### Original 64-graph native pair for `9a0ef380`

The trusted b372 driver ran a65/BASE64 and `9a0ef380`/HEAD64 using the original manifests. All 73 typed results matched across their actual 64-graph scope. Independent checks verified 9,218 complete response receipts, all 584 nearest-rank percentiles, all six resource measurements, capacity and unchanged OOM counters. All 3,551 input seals passed before and after. Each arm kept 73 first-use requests, 146 warmups, 20 pressure rounds at concurrency four and 40 isolated rounds. The candidate CLI SHA-256 is `0d2629b728febfa02ddeb8bac9b2e47e9832de391ec4cadd1f62b9e487eab57c`.

| Phase | CPU seconds, a65 → candidate | Peak process RSS in bytes, a65 → candidate |
| --- | ---: | ---: |
| Load | 22.73 → 26.46 (+16.410%) | 3,957,264,384 → 3,974,189,056 (+0.428%) |
| First use | 1.74 → 1.59 (-8.621%) | 5,133,250,560 → 5,139,206,144 (+0.116%) |
| Pressure | 8.90 → 7.38 (-17.079%) | 5,176,926,208 → 5,138,522,112 (-0.742%) |

Five of six limits passed. Load CPU increased by 3.73 seconds (0.76 user and 2.97 system), exceeding the 5% limit. Registry readiness went from 21,751.743 to 25,521.925 ms. First-use CPU fell by 0.15 seconds and pressure CPU fell by 1.52 seconds.

| Query and concurrency | Complete-body p50 in ms, a65 → candidate | Complete-body p95 in ms, a65 → candidate |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 65.693 → 56.650 | 106.385 → 77.141 |
| `shape-group-count`, C1 | 46.722 → 39.254 | 78.470 → 42.439 |
| `shape-with-aggregate`, C4 | 85.750 → 57.993 | 108.829 → 67.247 |
| `shape-with-aggregate`, C1 | 44.535 → 40.501 | 51.153 → 42.775 |

At C4, 33 cases improved and 40 slowed at p50, while 47 improved and 26 slowed at p95. The largest C4 p95 increases were `schema-relationship-histogram` (66.048 → 99.503 ms, +33.455) and `shape-traverse-filtered` (25.236 → 31.200 ms, +5.964). At C1, 50 improved and 23 slowed at p50, while 51 improved and 22 slowed at p95. The largest C1 p95 increase was `dense/global-wide-wrapped-case-insensitive-distinct` (2.754 → 3.004 ms, +0.250).

Retain the measured grouping, first-use CPU and pressure CPU gains. The load CPU limit and per-case query latency remain unresolved. A single cumulative comparison cannot isolate Attempt 068 or establish why the histogram tail increased. Filesystem cache state was uncontrolled. Host preflight recorded the virtualization process at 55.4% CPU and one long-running idle service. Construction was outside this pair. All samples, counters and audits are under `/private/tmp/graphite-a65-9a0ef380-explicit-native/`. Raw archive SHA-256 is `52a0a942353362fc5811b8d778c015a58ea93d715961f45a030d7550e4493669`.

## Attempt 069 — buffer captured-directory fingerprint reads (2026-11-30)

The a65/`9a0ef380` pair passed first-use and pressure CPU limits but failed loading CPU: 22.73 → 26.46 s (+3.73 s, +16.410%), including +0.76 s user and +2.97 s system CPU. Earlier sealed-ELF inspection found that a65's `digest_file` reads up to 1 MiB per call, whereas the current generic `io::copy` over `Positioned` or `Take<Positioned>` uses an 8 KiB buffer. The latter reaches positional `pread64` reads. This proves a request-size difference, not the actual syscall count or cause of the observed CPU delta. The fingerprint path was unchanged across the preceding candidates, whose measured load CPU varied. Disassembly evidence is retained at `/private/tmp/graphite-a65-63804ae2-explicit-native/digest-buffer.S` and `digest-disassembly.txt`.

The hypothesis is that matching the existing fingerprint reader's 1 MiB streaming batch reduces syscall overhead while preserving captured-generation semantics. Both file-reading branches of `Backing::copy_to` now wrap `Positioned` in a bounded `BufReader`. For a reopened mapped file, `Take(length)` remains inside the buffer so read-ahead cannot exceed the captured length. Opened-file identity, pre/post-copy length checks, captured-byte fallback, positional reads, hashing of unknown fact files and complete output consumption remain unchanged. There is no cached fingerprint, omitted validation or forced touch of the retained mapping. Each active file copy may use a 1 MiB heap buffer; RSS must still pass its independent limit.

The parent is `08bf9debdf95afe95a04286365d486cc915f97f3`, whose product sources are `9a0ef380`. Root source review passed. Seven focused directory tests and all 232 storage library tests passed, followed by all-target Clippy. Each suite's FIFO child result is separate and is not double-counted. The added Unix correctness test copies differently patterned components exceeding 2 MiB, including an unknown fact file, compares complete bytes and an independent fingerprint, checks repeated reads preserve the shared file cursor, and verifies the captured generation after directory replacement. Existing truncation, inode replacement and FIFO tests remain. No timings from these correctness fixtures are performance evidence. The full storage suite used the required persisted core-JAR fixture; one source hash and all 30 fixture seals matched before and after. Other optional external interoperability fixtures were not supplied and are not claimed covered.

Evidence: `/private/tmp/graphite-attempt069/receipt.json`, SHA-256 `1e8cccf2a4daa71a012812b13a3afaf9e83606c5bbcf4fb8d7c335a8bdc55593`; log SHA-256 `2dcfafea291985a2bd2ecf774a3be022c31909e3496d658adfc64f6cbc13ae00`; tested source SHA-256 `8d51b5578aa2e76458d10e78fbbedcf1a1af89c5afddc08fe227a4bcff1ea193`.

The matched results follow below. The separate construction failures remain open.

### Original 64-graph native pair for `26b87f7a`

The trusted b372 driver ran a65/BASE64 and `26b87f7a`/HEAD64 using the original manifests. All 73 typed results matched across their actual 64-graph scope. Independent checks verified 9,218 complete response receipts, all 584 nearest-rank percentiles, all six resource measurements, capacity and unchanged OOM counters. All 3,553 input seals passed before and after. Each arm kept 73 first-use requests, 146 warmups, 20 pressure rounds at concurrency four and 40 isolated rounds. The candidate CLI SHA-256 is `0a1e302523e9f73b3c2b8fb0d745543f88e297b6674a006a39df67b9bca2765e`.

| Phase | CPU seconds, a65 → candidate | Peak process RSS in bytes, a65 → candidate |
| --- | ---: | ---: |
| Load | 23.63 → 23.99 (+1.523%) | 3,959,631,872 → 3,982,008,320 (+0.565%) |
| First use | 1.47 → 1.65 (+12.245%) | 5,135,548,416 → 5,123,473,408 (-0.235%) |
| Pressure | 8.31 → 7.42 (-10.710%) | 5,191,942,144 → 5,134,548,992 (-1.105%) |

Five of six limits passed. Load CPU rose by 0.36 seconds (0.35 user and 0.01 system) and registry readiness went from 22,520.528 to 22,995.072 ms. First-use CPU rose by 0.18 seconds (17 user ticks and one system tick), exceeding its 5% limit. Pressure CPU fell by 0.89 seconds.

| Query and concurrency | Complete-body p50 in ms, a65 → candidate | Complete-body p95 in ms, a65 → candidate |
| --- | ---: | ---: |
| `shape-group-count`, C4 | 69.224 → 62.881 | 99.190 → 77.810 |
| `shape-group-count`, C1 | 42.340 → 39.585 | 48.307 → 40.875 |
| `shape-with-aggregate`, C4 | 76.504 → 58.973 | 90.055 → 67.083 |
| `shape-with-aggregate`, C1 | 43.809 → 41.181 | 47.544 → 43.254 |
| `schema-relationship-histogram`, C4 | 52.503 → 50.889 | 102.212 → 96.960 |
| `schema-relationship-histogram`, C1 | 35.224 → 33.242 | 38.861 → 36.075 |

At C4, 34 cases improved and 39 slowed at p50, while 35 improved and 38 slowed at p95. The largest C4 p95 increases were `dense/global-wide-wrapped-case-insensitive-distinct` (13.429 → 47.211 ms, +33.782) and `targeted/global-wide-class-pair` (16.209 → 22.424 ms, +6.216). At C1, 32 improved and 41 slowed at p50, while 40 improved and 33 slowed at p95. Of 73 cases, 20 passed both C4 percentiles, 29 passed both C1 percentiles and 12 passed all four. The evidence file `query-verdict.csv` records every case and percentile.

The cumulative pair passed both loading resource limits and showed lower pressure CPU and grouping latency. First-use CPU and per-case latency remain unresolved. A single a65 comparison cannot isolate the contribution of the larger fingerprint buffer. Filesystem cache state was uncontrolled. The host preflight recorded the identified supervisor at 91.9% CPU and the virtualization process at 52.9%. Construction was outside this pair. All samples, counters and audits are under `/private/tmp/graphite-a65-26b87f7a-explicit-native/`. Raw archive SHA-256 is `136943c2d547169bce7168caf7c235715e79c40b5a0c07a3a17fc096f7252aa3`.

### Work counted for the warmed wrapped DISTINCT query

Private builds of a65 and `26b87f7a` ran the original 73 first-use and 146 warmup requests at concurrency four against BASE64 and HEAD64 respectively. Each then ran one `dense/global-wide-wrapped-case-insensitive-distinct` request across all 64 graphs without competing queries. Counters covered only that fourth exact occurrence (trace 219). The earlier three occurrences supplied response checks.

Both arms counted the same work. The first pass opened one observed CallSite stream on `fixture-android-00`. Its first refill filtered 65,536 candidate IDs and found 15,702 hits. After it handed 262 hits to DISTINCT, the query had 201 unique tuples, including the extra probe row for `LIMIT 200`, and stopped with the stream unexhausted. **15,440 filtered hits remained undelivered.** The trace did not record the raw input position of the 262nd hit, so subtracting 262 from 65,536 cannot quantify avoidable reads. Preparation was unobserved for the other 63 graphs in this pass. The baseline reported an initial requested size of 256 and had no dense-mode marker. The candidate reported 65,536, dense mode, no small-prefix mode and a positive scalar certificate observed after the size decision. Both actually filtered 65,536 candidates.

The second pass used 23 caller-class values to complete provenance for the 201 selected tuples. It swept 64 sources, of which 62 explicitly had an empty stream. The two nonempty streams exhausted 873 inputs from `fixture-android-00` and 12 from `fixture-tika-00`. All 885 were projected and 274 matched a selected tuple. This accounts separately for the bounded first pass and the completed provenance pass.

All 440 complete typed responses matched their respective formal oracles. All 3,553 original input seals and the private source, binary and driver identities passed before and after. Each arm had exactly one completed trace without overflow. An offline decode reproduced the per-source counts. This one warmed observation identifies unconsumed work on both versions. It cannot establish the cause of a C4 latency tail, first-use CPU or a future optimization's timing effect. The patches, per-source counts and raw archive are under `/private/tmp/graphite-distinct-workcount-26b/`. Raw archive SHA-256 is `fcbcbbd880703123d193f38cef2675e601c91ba74a22cd5ca90d61e7ad32d147`.

## Attempt 070 — progressive certified prefixes for bounded DISTINCT (2026-11-30)

The preceding real64 work-count diagnostic found the same first-pass over-read opportunity in a65 and `26b87f7a`: 65,536 candidates filtered, 15,702 hits, but only 262 delivered before selecting 201 unique tuples. The mandatory second pass processed 885 rows. This identifies work to reduce, not a cause of the earlier C4 latency or first-use CPU difference.

The parent is `b35e573dc4e88311c37aa83da00a67e27cb619fa`, with product sources from `26b87f7a` and an unrelated pending Apple CI bootstrap repair. The existing small-prefix mechanism is renamed from compact-specific to bounded-prefix and reused only in fused RETURN for DISTINCT, no ordering/aggregation, one empty seed, direct projections of the four CallSite scalar string fields, and a bound of 1–256 including skip/probe. Cross-graph execution must support the existing targeted provenance completion. Non-relaxed planning, absence of direct/inherited work budgets, a dense indexed predicate and the graph's previously completed scalar certificate remain required. No new scanner or generic record materialization is introduced. WITH and the newly constructed provenance second-pass plan retain their existing behavior.

Eight real-fixture focused tests, all 426 Cypher library tests and all-target Clippy passed on the final three source files. Tests compare full typed rows, column names, probe state and late-source provenance against the cold full path; verify actual initial input slices and the unhinted second pass; and cover budgets, cancellation, excluded shapes and a negative certificate. Source hashes and all 30 fixture seals passed before/after; other optional external fixtures were not supplied and are not claimed covered. Storage source is unchanged, so its suite was not repeated. Receipt: `/private/tmp/graphite-attempt070/receipt.json`, SHA-256 `0586bca4ba394280cc0d9034d39a172e6a4d6d349b8e4e1c398441d5409e4a86`; final log SHA-256 `33f0ea98697518d76f8e6ef5da4a6d999617d1f9b98e7136cac121c2febe3a51`.

The initial focused run passed seven tests and failed one new assertion that a malformed trailing record would leave only one DISTINCT tuple. Full-result inspection instead confirmed the existing cold/negative behavior: `(small, small)` followed by `(null, null)`, each attributed to the source. The erroneous assertion and its failure log are retained; the corrected test characterizes that behavior rather than endorsing it. Review traced this to the P5 error-propagation gap: the full node reader turns decoding failure into absence, while specialized raw property access can still return values. Passing these tests does not close the required corruption/error contract. That correctness issue must be addressed explicitly, including its public before/after behavior, before further performance acceptance.

Retain this isolated candidate for composition, with no performance claim. No native performance run has been made for Attempt 070. The next priority is the shared integrity/error contract across specialized and generic paths; all previously unresolved native latency/resource and JVM construction limits remain open.

## Attempt 071 — reuse successful reference-target framing proofs (2026-12-01)

The P5 correction in `31f4a947` made malformed required records explicit failures, but its cumulative `294f301f` real64 run could not serve the first four concurrent zero-result queries. The original request bodies use unlabeled `MATCH (n)`, so their declared domain includes all node kinds, not only CallSites. Three returned the unchanged 100,000,000-checkpoint integrity-budget error and one connection closed before a complete response. a65 returned HTTP 200 for all four. The run stopped before candidate warmup/pressure; its retained failure is documented in the bilingual acceptance history. This is an availability blocker, not an accepted latency tradeoff.

The parent is `cd23ceff784f9121d73a9492248f14999353ebd5`; its production code is `294f301f`, with a separate TCK classifier/workflow correction and evidence documentation. The hypothesis is that reusing successfully validated non-recursive target framing removes repeated grammar walks for references to the same immutable physical record. `PhysicalFrames` owns an atomic bitmap sized by physical occurrence count, not maximum node ID. Reference lookup still checks cancellation/budget, existence and exact boundaries. A cold structural walk publishes its bit only after successful completion and a final control checkpoint. A successful full semantic record validation can publish the same structural bit. Required-record string IDs and references are still fully validated; a structural bit never implies a semantic domain certificate. Aliases share their physical ordinal, while graph generations retain separate bitmaps. The change neither increases the cap nor changes the checkpoint unit. It does not include the separate canonical-inventory fast-path hypothesis.

Fourteen checked-node cases, all 250 storage tests, all 436 Cypher tests and both all-target Clippy gates passed on a frozen `294f301f` plus exactly the two storage files. New cases check repeated references and physical aliases, retained semantic rejection of invalid string IDs, malformed/unsupported targets, cancellation at every cold checkpoint with safe retry, and cancellation on a cache hit. Exact callback observations demonstrate that repeated structural walks are skipped; these synthetic correctness observations are not performance evidence. Root independently verified both current source hashes, four evidence hashes and the successful test counts. All 30 real-fixture seals matched before and after. Receipt: `/private/tmp/graphite-attempt071/receipt.json`; log SHA-256 `5dc8a7eb86c21826a57d62f384bc74465f9500d1bcdbca39ad05069a3bd05f89`.

Actual callback savings depend on the target payloads. Fixed-size framing with no reference resolver can skip string/reference byte ranges without an internal checkpoint, while full semantic proof publication adds a final checkpoint per record. Removing repeated grammar walks therefore does not by itself establish a net checkpoint reduction on the real64 inputs.

This remains an intermediate candidate, with no performance or availability recovery claim yet. The next check uses the exact four failed requests against the original 64 candidate graphs, at concurrency four, with a fresh server, no prewarm and the unchanged default cap. It consumes complete responses and compares the existing zero-result oracle. A passing diagnostic would establish only those requests' availability; representative p50/p95, end-to-end time, CPU and RSS still require the declared matched multi-graph load test. The bitmap's memory and atomic costs remain subject to the same independent resource limits.

The hosted `09836165` run subsequently failed the same first four real64 requests: two complete HTTP 429 integrity-budget errors at 100,000,000 checks and two incomplete zero-byte responses. All four corresponding `b372b054` baseline requests succeeded with zero rows. Both frontend arms completed; candidate native warmup/pressure/isolated/capacity did not execute and its resource windows are invalid. This does not establish availability recovery or a performance result. Raw evidence SHA-256: `4f6c5b66f02de027fddd7587ec475dd9284e7902052f2a93548b7a5e162a5e44`; audit: `/private/tmp/graphite-09836165-ci/audit.json`. The original local diagnostic remains unrun because the host is occupied. The separate semantic-proof reuse hypothesis is undergoing correctness checks; it cannot inherit a pass from this failed run.

## Attempt 072 — reuse completed semantic frame proofs (2026-12-01)

This source-only candidate is based on `09836165bac7c0a9100958312632b42b0caaed85`, which contains Attempt 071. The hypothesis is that concurrent requests and retries repeat completed semantic validation before an entire kind domain can be published. A second atomic bitmap records successful full validation of each immutable physical frame, including its string IDs and one-hop reference checks. It is separate from the framing-only bitmap: a reference target whose framing has been checked still needs semantic validation when directly required. Reuse does not certify occurrence inventory, complete kind domains or current-unique layout eligibility. Aliases share their physical ordinal; duplicate and stale-kind occurrence semantics and graph-generation isolation remain unchanged.

The cold path retains the existing generated semantic walker and its final control checkpoint. Only after both succeed may it publish a semantic bit. A positive cache hit checks cancellation and the independent finite integrity budget before returning. Source review removed an initially proposed unconditional entry checkpoint, which would have added a charge to every cold record despite existing caller entry checks. Neither the 100,000,000-checkpoint cap nor the meaning of a checkpoint changes. Completed individual proofs may survive a later failed or cancelled domain traversal; the incomplete domain itself must remain unpublished. The additional bitmap uses `8 * ceil(physical_frame_count / 64)` bytes plus one vector header per graph. This bounded allocation formula is not RSS acceptance evidence.

Six new correctness tests have been authored but have **not been compiled or run**. They cover alias reuse without domain publication, cancellation at the semantic publication boundary, partial progress followed by corruption and isolation from another graph's bytes, missing references and duplicate/stale-kind layouts, cancelled domain publication with reusable completed records, and deterministic cross-thread publication followed by alias access. Channel handoff orders the cross-thread test without timing assertions; each endpoint moves into its worker. The existing Attempt 071 framing-reuse test now uses two distinct caller frames with the same references, preserving its exact eight-checkpoint structural-reuse assertion rather than allowing a same-caller semantic hit to obscure that distinction. Existing framing-only proof versus invalid-string-ID coverage remains in place. Only formatting and diff checks have passed at this stage.

The intended workload remains the original sealed HEAD64 real production inputs and the exact four failed unlabeled, all-kind requests at concurrency four, fresh server and no prewarm, with complete typed zero-result response comparison. Attempt 071's comparison is pending; this candidate has not run that diagnostic or any performance workload. Semantic reuse may reduce overlapping or repeated work, but it does not establish that a lone cold all-kind request across those 64 graphs fits the unchanged cap. Any availability diagnostic must precede the existing matched representative multi-graph acceptance workload; it cannot replace query p50/p95, end-to-end, CPU, RSS, correctness or stability evidence. No single-graph performance measurement is proposed. Construction is unchanged and its unresolved limits remain separate.

The candidate is pending independent source review and correctness validation. The keep/revert decision is undecided. No availability recovery, incremental performance benefit or cumulative acceptance is claimed.

The first remote correctness attempt used temporary branch `codex/schema-validation-072`: product commit `d0a5371e` followed by validation-only commit `243127e6` (an exact push trigger and one full storage-library run with the existing real fixture). It created no PR and did not alter #238 or its active benchmark. Rust run [46468692339](https://github.com/johnsonlee/graphite/actions/runs/46468692339) failed compilation on both platforms: three new test callbacks combined integer control errors with the string-error `ok()` helper. The correction uses inferred `Ok(())` in those success branches; production code and behavioral assertions are unchanged. No storage test execution or availability result is claimed for the failed run. The original failure log is retained at `/private/tmp/graphite-attempt072-push-fail.log`; the corrected remote run remains pending.

The second remote run [46469290966](https://github.com/johnsonlee/graphite/actions/runs/46469290966), on `b08d5523`, passed Windows and Linux compilation/Clippy. Linux storage tests reported 255 passes and one failure before reaching real-fixture execution. The existing cancelled-tail test cleared only the domain mask after measuring a completed cold traversal; newly retained record proofs made its subsequent traversal shorter, so its designated cancellation checkpoint was never reached. The correction measures a separate, identically initialized graph and injects cancellation into the untouched cold graph. It retains the explicit control error, verifies the exact injection point and unpublished domain/layout, and preserves retry/hot checks. Production code is unchanged. Failure log: `/private/tmp/graphite-attempt072-push-b08d-fail.log`. This is a test-state correction, not an availability or performance result.

The third remote correctness run [46470860250](https://github.com/johnsonlee/graphite/actions/runs/46470860250), on `15f76cc8`, passed both platforms. The actual real-fixture stage executed all 256 storage tests and 436 Cypher tests, with no failures or ignored tests. All 20 checked-node tests are explicitly recorded, including the six additions. Linux formatting, all-target Clippy, interoperability and Kotlin/Rust differential checks, plus Windows Check and no-clobber checks, passed. Root independently matched the 22 extracted test/count lines to the full log and verified the adopted source bytes. Dedicated preceding stages cover the optional type fixtures; a full library test count alone does not establish those paths. Evidence: `/private/tmp/graphite-attempt072-push-15f7/receipt.json`, SHA-256 `cf3a0efe665916c1c2fe5aa34d30b958051275bd340cf665c35a7c5865a6b32b`; Linux log SHA-256 `1e2af6960385984d46f8520c9c5320776d198bb485083ec821dfde72deaacb86`.

Retain the candidate for the next real64 availability check. The product implementation is unchanged from the first private candidate; only the test corrections above were needed. The main PR adopts the exact validated storage source/test files and the full real-fixture storage command, without the temporary branch trigger. No 64-graph availability recovery or performance acceptance has yet been demonstrated. In particular, the existing protocol's first-use requests run at C4; its later C1 phase is warm and does not prove standalone cold-request availability.

## Attempt 073 — reuse canonical selected-kind occurrence inventory (2026-12-01)

This source-only candidate starts from `b295f401`, the Attempt 072 completed-semantic-frame proof candidate, and awaits its real64 availability result. Attempt 071 already failed the hosted `09836165` availability check; that failure remains retained evidence. No Attempt 072 failure is assumed. The hypothesis is that concurrent domain admissions unnecessarily rebuild occurrence multiplicity maps, target sets and uniqueness sets even when the immutable graph has a simple current-unique inventory. A separate positive inventory mask in `PhysicalFrames` proves a narrow selected-kind layout using fixed per-kind cursors: every selected authoritative occurrence ID resolves to that exact physical frame, its per-kind posting sequence matches, and every selected posting is exhausted. Physical record header IDs remain advisory. Additional lookup aliases to already covered frames do not create additional semantic targets.

Only this proven layout uses direct physical-record visitation with the unchanged semantic validator and Attempt 072 proof reuse. Repeated IDs, stale-kind replacement, reordered postings and alternative alias postings fall back to the existing occurrence algorithm without being reclassified as invalid. Unselected unknown kinds or malformed type indexes cannot turn a labeled query into a broader error. Accumulated known-kind inventory bits do not imply the separate All marker. Inventory success alone publishes no semantic, domain or specialization eligibility proof. Publication follows the final control checkpoint; cached use still checks cancellation and the finite integrity budget. No waiting lock, eager load work, maximum-ID-sized allocation, cap increase or checkpoint-density change is introduced. Additional persistent state is one `AtomicU32` per physical inventory, with a fixed `TAG_COUNT` cursor array during a cold probe. An unsuccessful layout probe adds work before fallback; no universal improvement is presumed.

Six focused behavioral tests have been authored but **not compiled or run**. They cover advisory headers and aliases; duplicate, stale-kind, reordered and alternate-alias fallback; selected-kind isolation from unrelated invalid/unknown inventory; missing/extra/phantom inventory and semantic corruption; every inventory checkpoint interruption with retry and cross-thread reuse; and the distinct All marker and graph-generation boundary. Two existing tests that deliberately mutate type-index bytes in memory now reset their test-owned physical proof generation along with their domain proof before checking the malformed inventory. Production graphs remain immutable. Existing semantic cancellation, framing, historical occurrence and corrupted-record tests remain in place. Source formatting and diff checks are the only completed validation.

The intended availability diagnostic remains the original sealed real64 candidate inputs, exact four unlabeled all-kind requests, concurrency four, fresh server, unchanged default cap, complete response consumption and the retained zero-result oracle. No diagnostic or performance workload has run for this candidate. Any later performance decision must use the existing matched representative multi-graph protocol and independently assess correctness, stability, p50/p95, end-to-end, CPU and RSS; this source change does not establish cold single-request availability or alter acceptance standards. The keep/revert decision is undecided pending review and validation. No availability or performance recovery is claimed.

Pre-compilation review corrected the new cancellation callback to return `Ok(())`, allowing its integer control error to determine the result type instead of using the string-error `ok()` helper. The exact `Control(173)` assertion remains unchanged. The other new callbacks were inspected for the same mismatch. Each cold cancellation attempt resets its test-owned physical inventory through `install`; warm reuse intentionally keeps that inventory. This is source review, not compiler or test evidence.

The completed Attempt 072 hosted run on `b295f401` failed first-use real64 availability: one complete HTTP 429 integrity-budget error at the unchanged 100,000,000 cap and three incomplete zero-byte responses with unknown status. The latter are not three observed budget errors. All four matching baseline requests succeeded. The candidate has no later query phases or valid resource windows. Raw evidence SHA-256: `8071f797cf3b9fadc1351f3aff1381417f1b189197949339081a8c0d0dcbf8a9`; audit: `/private/tmp/graphite-b295-ci/benchmark/audit.json`.

Attempt 073 product commit `c3ffa390` passed [Rust run 46478681024](https://github.com/johnsonlee/graphite/actions/runs/46478681024) through validation commit `dce8a4c6`, whose only tree difference is the temporary push trigger. Root verified the exact product source bytes and all 26 checked-node test names in the actual real-fixture stage: storage 262 and Cypher 436 passed, with no failures, ignored tests or filters. Dedicated interoperability, Clippy, Windows checks, HTTP differential 1,042/1,042 and MCP 39 checks also passed. Receipt: `/private/tmp/graphite-attempt073-ci/receipt.json`, SHA-256 `51b390f2a96fc826b33a9c9b65cb4895cb5d925e0f0bfcc1e81b86006e8918c4`.

Retain this correctness-validated candidate for the next real64 diagnostic, adopting the exact tested storage files without the temporary trigger. This is provisional adoption for measurement, not a verified latency/resource gain or availability recovery. The pending fresh-process C1 check uses the original first all-kind query over all 64 graphs, with the default cap and no prewarm, to distinguish independent cold admission from C4 proof sharing. It supplements correctness evidence; the matched representative performance protocol remains required.

The exact adopted `d598ca1d` release CLI (SHA-256 `a2c66852fedcbe66d190ac0c6e5b4d11ab374363e8205c551c1099f0f68e4625`) has now failed both original real64 availability diagnostics at the unchanged default cap. C4 returned four complete HTTP 429 `cypher_integrity_budget_exceeded` responses. Independent fresh-process C1, issuing only the original four-property query, returned the same complete error; concurrent competition is therefore not required for reproduction. Each response has 169 bytes and SHA-256 `1303abc0086b925c885d537c13e60ba2079e728cbcca74a2e5c4271ee95143ab`. All 3,555 input seals and source/binary identities matched before and after both executions.

Both expression-only recovery requests succeeded. C4 omitted `--metrics`, so its two false permit observations reflect HTTP 404 and do not establish a leak. C1 enabled metrics, verified the endpoint before querying and observed zero active queries after failure and recovery. Earlier C4 preparation failures (scope ordering assertion and HTTP-module shadowing) are retained separately and issued no query. Evidence: `/private/tmp/graphite-d598-availability-evidence/` and `/private/tmp/graphite-d598-cold-c1-evidence/`. Background host CPU activity makes these correctness/availability diagnostics only; there are no accepted latency, CPU or RSS results. Retain the candidate provisionally while attributing actual budget consumption; no incremental benefit or cumulative recovery is yet established.

## Attempt 074 — share bounded SID polling across a record's fields (2026-12-01)

Parent: `b2e9b663` (production code d598). Uninstrumented d598 returned complete integrity-budget failures for all four original real64 C4 requests and for a cold C1 request; permit release and recovery worked. The private Layer 2 diagnostic attributed each request's 100m limit to node-domain admission by source 35/36, with approximately 56.6m semantic checkpoints, 12.5m canonical probes, 12.7m frame iterations, 12m publication checks and 5.75m reference checks. Canonical eligibility was true, fallback was absent, reference framing walks were zero, and full semantic walks greatly outnumbered hits. These are instrumented attribution observations, not performance evidence, and do not prove exact uninstrumented counts.

`NodeFrame::string_id` delegates to `string_ids(1)`, while each method signature invokes multiple string helpers. Previously each helper polled at its own first element. The candidate shares a record-local counter across those calls and nested values, polling before the first SID and after each 1024 successfully checked SIDs. Every SID still passes through the original cursor read and reference resolver; the record's other loops, reference checks and final publication checks remain unchanged. The counter is bounded to 0–1023 and each new record resets it. Reference-free framing still skips SID byte ranges without new polls.

This is deliberately a checkpoint granularity change, not a cache optimization or less semantic validation. It removes helper-boundary fragmentation of the existing bounded polling interval. The independent 100m cap is unchanged, but the amount of SID work admitted under that cap and asynchronous cancellation detection points may change. A concurrent cancellation and malformed SID need not retain their former error ordering. No validation is omitted, no work moves outside the request, and the legacy query-work counter is untouched. The bilingual implementation record states these limits explicitly.

Six focused behavior tests are authored for cross-helper and per-record counters, exact cancellation position at a boundary, malformed SIDs around boundaries, no-resolver behavior, nested strings retaining value-list polls, and short CallSites retaining the initial cancellation check and both method signatures. The existing reference-framing cold-minus-warm assertion remains eight; its resolver-free target walk is unchanged. Existing final-publication, per-checkpoint cancellation/retry, invalid-reference and legacy compatibility tests remain. The new tests have not been compiled or run. Formatting and diff checks alone are not correctness validation.

This isolated source candidate is pending review and validation; no commit, diagnostic or performance run is part of this entry. First revalidate correctness, then use the original sealed 64-graph inputs and unchanged default cap for cold C1 and exact four-query C4 complete-response/oracle checks. Any subsequent acceptance uses the existing full representative multi-graph protocol with separate correctness, stability, p50/p95, end-to-end, CPU and RSS conclusions. No single-graph performance run is proposed. Keep/revert is undecided, and no availability or performance recovery is claimed.

The exact frozen patch `900764af0027db29af1c3f935978d44a6a284585dcf2ab24ebf38df578082723` passed local release validation: all six SID behavior tests, all 26 checked-node cases, storage (268 reported passes), Cypher (436 passes) and both modules' all-target Clippy. The root independently checked the original logs, six test names, artifact hashes and final source/fixture seals. Receipt: `/private/tmp/graphite-attempt074-validation-evidence/receipt.json`, SHA-256 `79fe6e886acd5be1b193a67faf03ef5c3d1224f8eb2829e5f0a6b274ccbf2ce3`. The full-storage command permits optional fixture-dependent early returns; its reported count is not a claim that every such body ran. Exact-source CLI construction and original real64 availability diagnostics are next; this correctness evidence does not establish availability or performance recovery.

A source/environment audit identified seven early-returning storage tests: five single-type-fixture declared-summary tests, the dual-Java-wire declared-summary test and the dual-Java-wire CSR test. `GRAPHITE_INDEX_FIXTURE` was set, but `GRAPHITE_TYPES_FIXTURE` and its versioned companions were not. Those unchanged paths retain previous hosted evidence and require the normal published CI gate; the 268 reported passes must not be described as 268 fully exercised local test bodies. All six new SID tests and all 26 checked-node tests actually executed.

The uninstrumented original C4 availability check now passes: four complete HTTP 200 responses exactly match the original typed zero-result oracles over the same 64 graphs at the unchanged cap. Before/after source, binary and 3,555 input seals pass; metrics report released permits before and after the successful expression-only recovery. Binary SHA-256 `6b3aa8c5b4e98000f8184b898ed02537f2912369b36097e2b3c52c4eb86e5483`; evidence `/private/tmp/graphite-attempt074-c4-evidence/`. Root independently verified all four response hashes and original oracles. Retain this verified local availability benefit in the cumulative candidate. Cold C1 and full acceptance remain pending; background host activity precludes treating these diagnostic timings as performance acceptance.

The independent fresh-process cold C1 request also passes at the unchanged cap with a complete original-oracle-matching HTTP 200. Permit release, recovery, exact-source/binary identity and all 3,555 input seals pass. Evidence: `/private/tmp/graphite-attempt074-cold-c1-evidence/`; response SHA-256 `768eda6917c61c94622bb0bbedfc966ef424a1f0db23ffe4b97f7245eec125c0`. The earlier port-bind preparation failure issued no query and remains retained. Keep this verified availability benefit; neither diagnostic substitutes for published CI or cumulative resource/latency acceptance.

The full unchanged a65→85 native diagnostic subsequently failed candidate first-use at `schema-relationship-histogram`: 49 successes, one complete integrity-budget 429 and three transport-incomplete responses after controller shutdown; later candidate phases did not run. All 3,557 input/sidecar seals passed, but the suite failed. For the valid registry inventory, the existing dual-direction relationship admission has a warm lower bound of `2 * 19,438,099 + 6 * 21,081,153 = 165,363,116` checkpoints. This exposes a separate admission bottleneck; retain Attempt 074's demonstrated node-query availability benefit without claiming full recovery. Original evidence: `/private/tmp/graphite-a65-85a453d8-correctness-evidence/`; full archive SHA-256 `faa623a9d53a33c8c486f3690c6a55c6e1662efd88628185808ca0df72c52ca8`. No performance acceptance follows from the failed candidate.

A later audit of the exact85 hosted logs corrects the earlier broad coverage-reuse statement: the dedicated type interoperability step explicitly executes two of the seven local early-returning cases, not all seven. The other five cannot be treated as covered by the reported full-library count. The workflow now propagates the already-generated type fixtures and their strict flags into its existing full-library step, preserving the original index fixture; this verification repair is source-reviewed but awaits actual published CI execution. It adds no benchmark gate and does not change the workload.

## Attempt 075 — bounded adjacency checks after a complete node-domain proof

Baseline product `85a453d8` retains Attempt 074's validated SID polling correction. On the full real64 first-use workload its schema-relationship-histogram returned HTTP 429 at the unchanged 100 million integrity checkpoints. The head registry reports 19,438,099 nodes and 21,081,153 edges. With the representative indexes and forward/backward adjacency, every visited row costs a checkpoint and every matching arc costs three, including unconditional entry and exit of the already-proven endpoint lookup. This gives 165,363,116 checkpoints before additional request costs. LIMIT 40 does not narrow the declared integrity domain.

The candidate changes the fast path only when the same immutable graph has a completed all-node proof. That proof already includes the physical offset inventory, actual kinds, framing, and semantics. Each edge still reads the looked-up offset, header bounds, and actual tag. Historical aliases remain valid and holes remain missing. Both CSR directions are visited in their previous order, preserving range and label checks and relationship filtering. Rows (including empty rows) and arcs (including filtered arcs) share batches of up to 1024 constant-size steps per declared edge domain, with a checkpoint before the first step, at each subsequent batch and after successful traversal. A typed domain without a full node proof retains its previous checked traversal. No edge proof is cached. Cancellation racing with corruption can now be observed in a different order inside a batch. The work admitted per integrity checkpoint changes; the cap and row/result semantics remain unchanged.

Source and regression cases are prepared. Cold all-node validation, adjacency traversal and the remaining query still share a single budget. Full cold accounting, original complete-response correctness/availability, published CI and representative p50/p95, end-to-end, CPU and RSS remain unverified for this candidate. No performance or resource conclusion is drawn.

The exact frozen075 patch `b93d86411401d5300993383ce80ceb136f165d39e2a0dc572e6aaa3cea9dc664` passed local release checks: 27 checked-node cases, 10 node-integrity cases, storage269 reported passes (seven known optional-fixture early returns remain disclosed), Cypher437 and both packages' all-target Clippy. Root independently checked original logs, hashes and final seven-source/30-fixture seals. Receipt `/private/tmp/graphite-attempt075-validation-evidence/receipt.json`, SHA-256 `204b87b92c7f88c9b63dad027348328950a72f4f7a3bcb5802d40ef2c24619cc`. Cold case36 was bound before execution to its original query and an oracle byte-identical to the historical passing26b HEAD response (`e9c714d402bdf6c03d004064e68296f1a3ffc7ec0f9fbe2e6389719a31c5f7ca`); it was not derived from this candidate. Availability and cumulative performance remain pending.

The uninstrumented cold64 relationship-histogram request now passes: complete HTTP200, 56,813 bytes exactly equal to the fixed historical26b HEAD oracle (SHA-256 `e9c714d402bdf6c03d004064e68296f1a3ffc7ec0f9fbe2e6389719a31c5f7ca`), with no query prewarm and unchanged100m cap. Permit release, recovery, exact source/binary identity and all3,555 input seals pass. Root independently verified the raw response and historical oracle. Binary `c23e1a1cee545f8564e9149d931c489fbc88599adbb4f08df40ed50c8bfbde68`; evidence `/private/tmp/graphite-attempt075-cold-evidence/`. Retain this verified availability benefit. Full original73-case protocol and cumulative performance/resource acceptance remain unproven; no timing gain is inferred from this diagnostic.

### Attempt 075 complete native protocol

Clean `bc08801e` completed the original accepted-a65/native pair with all eight suite checks passing. Each arm consumed 73 first-use, 146 warmup and 1,460 C4 pressure responses across 64 graphs; the unchanged selection rule produced 2,920 baseline and 2,560 candidate isolated responses. All 73 complete typed first-use results match exactly across arms. The original scope assertions, separate fresh64 concurrent error/recovery probes and OOM checks passed, as did all 3,557 before/after input and sidecar seals. The recovery probes do not prove saturation or deterministic deadline expiry. Root independently verified evidence hashes, all 146 original first-use response hashes/statuses and the suite checks; the full raw-response audit covers every retained receipt. Archive SHA-256: `8e38a60f3a2c1fb0b198d09b719475b1cbbd45567ee8abd454c91fd546688423`; evidence: `/private/tmp/graphite-a65-bc08801e-correctness-evidence/`.

**Correctness and availability progress does not establish performance recovery.** Report-only observations show substantial remaining increases: first-use CPU 1.74→35.67 s, RSS 5,132,873,728→10,685,112,320 bytes; pressure CPU 8.16→113.63 s, RSS 5,200,543,744→10,690,736,128 bytes. Two-hop C4 p50 is 0.404→1,155.690 ms (+1,155.286 ms), p95 2.691→1,210.247 ms (+1,207.556 ms); relationship-histogram p50 is 53.174→688.768 ms, p95 105.714→740.764 ms. These per-case nearest-rank quantiles use all 20 pressure responses. Background host activity prevents formal acceptance but does not establish an environmental cause or waive these regressions. Retain the verified availability fix; investigate repeated query validation and memory before claiming cumulative recovery. Corrected fixture CI and all cumulative resource/latency requirements remain open.

## Attempt 076 — reuse complete adjacency checks within a registered graph generation

Attempt 075 (`bc08801e`) passed the 73 original cross-graph query cases. Its matched correctness diagnostic showed C4 two-hop p50 0.404 → 1155.690 ms and p95 2.691 → 1210.247 ms. Pressure CPU was 8.16 → 113.63 s, peak process RSS 5,200,543,744 → 10,690,736,128 bytes. The head process already reached 10,685,112,320 bytes during first use. The source traverses both CSRs for each untyped hop on every request, even after all endpoint nodes have been proved. Avoiding repeated successful adjacency scans is a CPU and latency hypothesis. These observations do not isolate the cause of the RSS increase.

A registered graph owns an initially empty positive proof with one bit per occurrence tag and CSR direction (34 bits). An unfiltered successful traversal publishes its requested directions and tags only after its final request checkpoint. A later matching traversal may reuse these bits for all labels or any narrower relationship predicate. A filtered traversal never certifies all labels. The original endpoint, range, label and error checks continue for every unproved component. A hit still checks cancellation, deadline and the integrity budget. Successful earlier domains can survive a later failure; the failing domain publishes no new bits. Concurrent cold misses can validate independently.

The proof owns the exact graph allocation. Each use verifies this identity against the executor's current source. Replacing or reloading a registered graph creates a new empty proof; a retained lease remains tied to the old graph. There is no global lookup, file-name key or cache of query strings. Construction does not inspect adjacency, and topology maintenance continues using its original execution path.

The source candidate and behavior tests are prepared for review. Correctness, availability, representative multi-graph p50/p95, end-to-end time, CPU and RSS for Attempt 076 remain unverified. The original 73-case oracle, complete consumption, existing budgets, error recovery and the same paired phase boundaries still apply.

The frozen patch `902a44ba0951efed2af021b1928480c3cdd6e3f2e16ddabb36cd2d151900f866` passed 14 node-integrity cases, the complete-body HTTP reload test, Cypher441/Explore174 and both packages' Clippy; source and30fixture seals passed. Optional type-fixture local coverage limitations remain disclosed in `/private/tmp/graphite-attempt076-validation-evidence/`. The original full accepted-a65 pair then passed all eight suite checks: each arm73first/146warm/1460C4pressure/2920isolated, exact73typed first-use results, original scope assertions, separate fresh64 recovery/OOM probes and3557before/afterseals. Root independently checked original146first-use body hashes/statuses and evidence seals. The source is explicitly e8d2 plus this reviewed overlay, not clean e8d2; binary SHA `979b9109c423e1e282eebb020bee79d7fdccbd68c94fcdfe11095a6e5ee0f67d`. Archive SHA `1f8faed66d72bfb92d9a8ddbfece9d4296346e08d8e639e5d9c8452f6ea747a2`, evidence `/private/tmp/graphite-a65-attempt076-correctness-evidence/`.

Retain the demonstrated improvement without claiming cumulative acceptance. Compared with the preceding075 run, two-hop C4 p50/p95 changed from1155.690/1210.247 to0.854/2.911ms, relationship-histogram688.768/740.764 to49.682/94.896ms, and pressure CPU113.63→7.11s (this run's a65:8.41s). These are report-only observations from sequential runs with background activity, not a controlled causal estimate. Current first-use CPU remains33.80s versus a65's1.78s; pressure peak RSS remains10,688,720,896 versus5,183,995,904bytes. Cold CPU, memory, all remaining case-specific latency constraints and construction acceptance remain open. Recovery probes are not saturation or deterministic timeout proofs.

## Attempt 077 — release full offset-scan mappings after validation

The isolated source candidate was reviewed against `c98ef621` (the Attempt075 product). This cumulative candidate applies the same reviewed production/test bytes unchanged on `8d2db612`, the retained Attempt076 adjacency-proof implementation. The hypotheses remain separate; validation must identify this composed source. The original64 input seals contain 5,436,672,816 bytes of node offsets: 679,584,038 slots across64 graphs, compared with19,438,099 physical occurrences. The latter is not a measured nonzero-slot count because aliases and repeated occurrences differ. The075 diagnostic identified approximately5.433GB of added offset-mapping RSS after first use, alongside approximately801MB of nodedata and267MB of anonymous RSS. These mapping observations explain a candidate direction, not acceptance or a measured benefit from this patch.

Both full offset scans now request temporary bytes from the same captured source: physical inventory validation and the noncanonical occurrence fallback. Every slot, including zero holes and unlisted aliases, is still visited with the original checkpoints and validation rules. Exact loaded length, header and capacity are checked. Point lookups retain the original graph mapping. A matching captured directory inode permits a fresh mapping which is dropped after that scan; the original generation remains pinned across path replacement/removal. Owned or reconstructed offsets retain their existing backing. Container and retired-anchor fallbacks can share a retained mapping and therefore have no promised RSS benefit. Neither graph loading nor fingerprinting changes.

The largest original graph offset component is155,504,808 bytes. One active scan per request bounds these temporary mappings by the active graphs rather than the sum of all64; C4 could temporarily map up to622,019,232 bytes at that size. This is not a prediction of RSS or an acceptance bound. Nodedata residency and retained proof arrays are unchanged. The hypothesis is reduced persistent offset-page residency, not fewer integrity checks or weakened alias validation.

Five behavior tests are authored for temporary map ownership/release and generation replacement/removal; sparse aliases, duplicate history and cancellation/retry; corruption in an otherwise empty slot; short/header-mismatched components; and container/reconstructed backings. They are not compiled or executed. Source formatting is complete; correctness, availability, original73-case complete responses, multi-graph p50/p95, end-to-end time, CPU and RSS remain unverified. Candidate keep/revert is undecided. No single-graph performance measurement is proposed or performed.

Source review correction: temporary remapping is optional. The scan-only captured-source accessor now falls back to its exact retained bytes for mapping resource failures (including injected out-of-memory), without changing ordinary byte access. Identity and pre/post length checks still apply; length/header/corruption errors remain fatal. A sixth deterministic behavior test injects mapping failure and checks allocation identity, corrupt mapping length, and component shortening before/during the failed remap. No OS resource limits are changed. This revision remains source-only and uncompiled.

The cumulative076+077 patch `22729d86c470e78cf169316d05869de218865753315f3783efdcecf0e4bf90a1` passed all32checked-node tests, the injected remapping-resource failure test, storage275 reported passes/Cypher441 and both packages' Clippy. Original logs and hashes were independently checked; the seven local optional-fixture early returns remain disclosed, with separate e8d2 hosted execution evidence. Validation: `/private/tmp/graphite-attempt077-validation-evidence/`. The original accepted-a65/native pair then passed all eight suite checks. Each arm consumed73first/146warm/1460C4pressure/2920isolated responses, with exact73typed first-use results and original scope, fresh64 recovery/OOM and3557pre/postseals passing. Root independently verified all146original first-use response bodies/statuses and evidence hashes. Source identity is8d2 plus the reviewed overlay, binary `18fcdcc10e102b1f58180ddf05cfa8da5f7123d3e73d41b3a5efc587a03d3ad6`; archive SHA `45d230554b9519e66c325bd98a1139a003efdbcd4042d671e9cd5ed65a49928b`. Evidence: `/private/tmp/graphite-a65-attempt077-correctness-evidence/`.

Retain the directory-mapping improvement. First-use peak RSS fell from076's10,682,179,584 to5,486,104,576bytes; this run's a65 was5,134,708,736bytes, leaving+6.84%, above the5% limit. Pressure RSS was5,414,490,112 versus a65's5,188,091,904bytes. First-use CPU remains32.59 versus1.50s, pressure7.28 versus8.39s, loading23.71 versus22.75s. C4 wrapped-DISTINCT p95 was43.993 versus6.791ms; prior076 reported44.726 versus41.179ms, so retain all samples and do not infer an environmental cause or formal recovery from these sequential report-only observations. Cold CPU, first-use RSS, remaining per-case latency constraints and construction acceptance remain unresolved. This result does not establish equivalent RSS gains for shared-container or retired-anchor fallback paths. Existing recovery probes do not prove saturation or deterministic deadline expiry.

## Attempt 078 — diagnose the required-read replacement on the original real64 workload

The cumulative Rust candidate is `101c33e5fdbf67b1e06782f8d75dd978c3673a41`, binary SHA-256 `277654f6f1840460018c78f5e4be807f32cfd91a4c627753c7a49cededf82305`. Subsequent commits through `cdad45aa` change only JVM sources and documentation. The comparator remains accepted `a65c8cb6`; the collector is `5a70adb78e9dfef930998504879dfa9008bad1c6`. The original two 64-graph manifests and 3,555 graph seals are reused, with two current candidate metadata seals. Every measured query selects all 64 graphs. Sampling, complete response consumption, C4 first-use/warmup/pressure and the original isolated-request selection rule are unchanged. This run does not measure construction.

The host preflight found an idle user-owned Graphite service and unrelated CPU-active `mediaanalysisd`/autopilot processes. They were preserved. Before starting, the run was explicitly restricted to correctness, availability and diagnosis: no formal latency, CPU or RSS acceptance follows from it. The guest had no competing build or workload. The environment review and process observations are retained under `/private/tmp/graphite-native-101c-plan/`; the guest run is `runs/a65-101c33e5-native-20261201-a` under the existing acceptance workspace.

The first completed candidate requests exposed substantial regression: the four initial zero/wide cases took approximately 32,497 ms versus 57 ms; later zero cases took approximately 29,187–29,190 ms versus 1.2–1.4 ms. The dense wrapped case-insensitive DISTINCT request completed successfully in 234,649.929 ms versus 5.007 ms. These are individual first-use observations, not request-distribution p50/p95. The complete first-use audit verified all 146 base/head HTTP 200 bodies, their hashes, strict JSON, row/column/provenance semantics and actual 64-graph scope; all 73 pairs are byte-identical. Candidate first-use C4 wall time was 482.805 s. Its phase CPU was 1,475.3 s versus 1.24 s, and peak RSS was 5,392,973,824 versus 5,142,974,464 bytes. These remain diagnostic observations under the stated environment and profiling limitations. Pre-run seals completed; warmup, pressure, capacity and final seal validation did not complete.

A 15-second live user-CPU profile at 99 Hz was added to this already diagnostic run, using Ubuntu perf 6.8.12 extracted with its dependencies into a task-local directory; no system packages were installed or upgraded. The profile retained about 3,000 samples and reported no lost samples. Approximately 81.63% inclusive samples involved `Evaluator::eval`, 68.98% involved `temporal::call`, and 65.13% involved formatting. Inclusive percentages overlap. The sample covers concurrent active requests and cannot assign these costs to a single query or pass. Its raw data remains in the guest lane's `profiler/live-first-use.data`; the local summary is `/private/tmp/graphite-native-101c-profile/`. Sampled timings cannot establish uninstrumented performance acceptance.

Source inspection explains a concrete plan regression introduced by the required-read replacement: `prepare_checked_source` retains generic whole-type streams when the old current/unique layout proof is absent, even for statically irrelevant historical types. Small bounded CallSite prefixes also discard their SID predicate when scalar certification is cold. The DISTINCT provenance pass must retain the conjunction of the original predicate and selected caller values; flattening it into one disjunction would be incorrect. The next candidate must restore the existing typed/SID filtering at checked consumption boundaries, preserving historical cross-kind replacements, duplicate postings, malformed-record errors, cancellation and prefix stopping. Optimizing the generic temporal dispatcher is outside this correction. The run was deliberately stopped after this evidence and source attribution, not because an observation timed out. Warmup still included 136–139 s wrapped queries; the remaining warmup and pressure were estimated at roughly 70–180 minutes, with isolated selection still unknown. The exact stop decision is `/private/tmp/graphite-native-101c-plan/stop-decision.json`; systemd confirmed MainPID 0 and inactive/dead afterward. This releases the exclusive window for corrective validation. All completed samples remain retained, and every unfinished gate remains open. A scoped corrective patch is prepared but uncompiled; no performance recovery is claimed.

### Attempt 078 corrective candidate: retain predicates during checked consumption

The candidate reuses the existing four-field string bitsets after a posting is selected from the merged streams and its current record is validated. It uses the current kind rather than the historical posting tag to decide whether the predicate is inapplicable. Conjunctive groups remain separate, preserving the DISTINCT provenance pass. An empty dictionary hit set cannot skip required posting reads, unproved CSR candidates are not used, and historical replacement kinds still reach the original predicate when needed. Work-budgeted execution retains its previous path. Dictionary preparation polls cancellation/deadlines at 8,192-entry chunks and before publishing results; it adds no per-string clock check, persistent proof or cache. The existing certified sweep retains its lookup behavior.

Sixteen focused tests passed, followed by all 451 Cypher and 172 Explore unit tests with the required persisted interoperability fixtures enabled and no ignored cases. Both packages' all-target/all-feature Clippy passed; existing Cargo manifest warnings remain in the log. New tests cover wrapped OR groups combined with selected-value predicates, a valid prefix before a damaged record, a zero-hit predicate still reaching corruption, and cancellation during dictionary chunk processing. Exact source hashes, fixture-environment identity and original logs are retained in `/private/tmp/graphite-consumed-sid-correctness/`. At this point, only local correctness was established; real64 measurement and cumulative acceptance remained pending.

The committed candidate `929d7c26dacc6f1b8bd7b089877acf9d024502cd` was then built as Linux ARM64 CLI SHA-256 `441946ed19f1f5e7d3b195c923c534f8fa811412db3f6e46a81ee0c702742f47`. A fresh-process diagnostic issued two concurrent copies each of original case 0 (zero/global-wide-four-properties) and case 29 (dense/global-wide-wrapped-case-insensitive-distinct), all selecting 64 graphs. All four complete HTTP 200 responses matched their original oracles; request times were 6,017.06–6,019.01 ms. This request mix differs from the full 73-case run and cannot establish a matched performance gain. Evidence: `/private/tmp/graphite-native-929d-c4-evidence/`.

A second fresh process ran that same C4 mix twice, immediately repeating it to distinguish first-use work from recurring cost. All eight complete responses matched the original oracles; identity, 3,557 before/after seals, recovery and permit checks passed. The cold round took 6,231.51–6,234.11 ms per request and 22.34 s process CPU; the warm round still took 4,199.92–4,242.36 ms and 13.98 s CPU. Both reported process-lifetime VmHWM of 5,698,809,856 bytes, not separate round peaks. These are process-first/repeated requests, not OS-cold cache measurements or p50/p95 distributions. The root independently checked all eight raw response hashes, lengths, complete-body receipts and per-round CPU deltas. Evidence: `/private/tmp/graphite-native-929d-two-round-evidence/`; raw archive SHA-256 `98949ed23fec1d0e23bc60754c4784dd098b6a974ed59bb5cba0565850c41d28`.

Retain the predicate correction while investigating the remaining repeated cost. The next step is a warm-round CPU profile, not another speculative optimization or a full long-running acceptance run. Correctness passed for these eight responses; formal latency, CPU/RSS, loading and construction acceptance remains incomplete.

A subsequent warm-only CPU profile collected 2,064 samples with no reported lost samples. Of the fully unwound stacks, 204 passed through occurrence membership and its integrity checkpoint, and 85 through checked node-reference reads and that checkpoint. Approximately 65.07% self samples were in the vDSO clock path, but 1,399 samples containing vDSO lacked an application caller; that entire percentage cannot be attributed to either code path. Source inspection confirms that `inventory_in_physical_order::<false>` repeats its per-record membership walk without publishing the stronger canonical-layout proof, while `sweep_prepared` checks each consumed posting before deciding whether its current kind can be skipped. These observations justify investigating redundant membership work first; they do not justify reinstating declaration-wide semantic admission.

All eight profile-run responses matched the original oracles, and before/after seals passed. The runner nevertheless failed because it required a zero perf exit status after sending SIGINT; the observed status was `-2`. Recovery therefore did not execute. The server and profiler were reaped, the failure was retained, and no replacement run was started. This is usable sampled attribution with an incomplete diagnostic protocol, not an acceptance pass. Evidence: `/private/tmp/graphite-native-929d-warm-profile/analysis.json`; archive SHA-256 `11ec576416393ca659fd8231e9ccd49994258cbe4448797ea23ab0a2ee2eaf19`.

## Attempt 079 — remove redundant per-item membership checkpoints

The warm profile in Attempt 078 identifies repeated membership checking as one concrete source of required-read overhead. This candidate changes only the ordered weak membership walk in `PhysicalFrames::inventory_in_physical_order::<false>`. It retains the same fixed-size ID comparisons, per-kind counts and fallback reconciliation, with control checks at entry, every 1,024 physical ordinals before tag filtering, mismatch exits and successful completion. The stronger layout walk retains its per-target callback. No membership cache, whole-domain semantic admission or new budget is introduced. Existing node-record checks, query work charging, deadlines and parent cancellation remain in place. Cancellation racing with a mismatch inside a batch may be observed later within this bounded interval.

Correctness gates are the focused membership/canonical-inventory cases, full storage/Cypher/Explore tests with the existing required persisted fixtures, and all-target/all-feature lint. The first diagnostic will compare the retained `929d7c26` binary with this candidate using the same sealed 64-graph inputs and two rounds of C4 requests (two copies each of original cases 0 and 29), complete oracle consumption, identity/seals and recovery checks. Both arms use fresh processes; immediate repeats are warm, not OS-cold. Preserve every sample and report process CPU and lifetime peak RSS separately. The paired diagnostic evaluates this specific hypothesis only; it does not replace the full accepted-a65 p50/p95, CPU/RSS, construction/loading, correctness and stability gates. Validation and keep/revert are pending.

Local release verification passed all seven focused membership cases, then all 306 storage, 451 Cypher and 172 Explore tests with required persisted fixtures enabled and no ignored cases. Storage's subprocess test also executed successfully. All three packages passed all-target/all-feature Clippy; existing manifest warnings remain. Logs: `/private/tmp/graphite-membership-poll-focused.log`, `/private/tmp/graphite-membership-poll-full.log`, `/private/tmp/graphite-membership-poll-clippy.log`. These results establish the changed control-boundary behavior and regression coverage, not real64 performance acceptance.

The paired diagnostic compared sealed `929d7c26` with committed `1403239529602c0e7353b650c2c79de9b2122db5` (CLI SHA-256 `f6bb967a4172163fd8a191d5471f025bcab1d97e8ceb17c916e0799b65d1b80c`). All 16 complete responses matched their original oracles over 64 graphs; each arm passed 3,557 before/after seals, source/binary identity, recovery and permit checks. The root independently checked the raw body hashes/lengths and process CPU deltas.

| Diagnostic round | Original request range (ms) | Candidate request range (ms) | Process CPU original → candidate |
| --- | ---: | ---: | ---: |
| First use | 6,485.856–6,486.751 | 4,201.519–4,211.017 | 22.39 → 16.50 s (−5.89 s) |
| Immediate repeat | 3,609.635–4,000.251 | 1,886.087–1,939.387 | 13.21 → 7.56 s (−5.65 s) |

Lifetime peak RSS was 5,656,387,584 → 5,657,358,336 bytes (+970,752 bytes). Each range retains all four samples; no percentile or favorable sample selection is used. Retain the correction for this measured incremental benefit. The remaining roughly 1.9-second repeat requests still do not establish recovery against accepted a65; this experiment does not measure construction or loading acceptance.

The first candidate preparation failed before starting a server or issuing a query because the private port precheck's raw `bind` returned `EADDRINUSE`. That failure is retained. A separately recorded start used `SO_REUSEADDR`, matching the actual server, and captured the socket state before binding; it was the only candidate execution. The original arm was not repeated. The actual gap from original's last body to candidate's first request was 198.255 s, including the real three-platform coverage smoke. Host background CPU activity was retained. These limitations preclude formal performance acceptance or a controlled causal estimate from this one sequential comparison. Full samples and failures: `/private/tmp/graphite-weak-membership-pair-plan/paired-summary.json`; candidate raw archive SHA-256 `5fe32f7a8e1b6f63b89df3f38d3a1e4bb89b490a92dd5417391930e85ba5ec75`.


## Attempt 080 — remove the mutex from immutable cancellation deadlines

The completed `44923f29` hosted real64 gate passed correctness/OOM but reported count-traversal p95 of 143.715 → 10,728.609 ms against `5a70adb7`, not accepted a65. A focused diagnostic on retained `14032395` then ran four copies of that exact query over all 64 graphs, followed by the same four requests with CPU sampling. All eight full bodies matched the original oracle; 3,557 before/after seals, identities, recovery and permits passed. The warm profile recorded 9,746 samples with none lost: vDSO clock 42.84% self, mutex slow path 17.99%, CAS 12.36%, scheduler yield 7.15%, integrity checkpoint 4.96%, frame lookup 2.55%. Of 4,815 stacks containing the checkpoint, 3,621 also contained `read_record`. No sampled full semantic walker does not establish zero calls. Sampling covers user CPU and cannot allocate total process CPU proportionally. Evidence: `/private/tmp/graphite-1403-traversal-profile/summary.json`; raw archive SHA-256 `2f3f95775784d66de5de2d37c7084dc043fb9fc50132b8555243a940bc1dbcf6`. The first round took roughly 45.78 s and the sampled warm round 27.97 s, exceeding the initial short-run estimate; both completed under the original timeout, without retries or budget changes.

Source inspection shows that `CancelToken.deadline` is initialized before sharing the token and never subsequently changes. The candidate replaces its mutex with the same immutable optional `Instant`. Every caller checkpoint, clock read, parent traversal, cancellation/error atomic and work charge remains unchanged. This removes synchronization around immutable data without adding proof caches or reducing validation.

Required correctness checks are full fixture-backed Cypher/Explore library tests and both packages' all-target/all-feature lint. The existing cancellation, timeout, budget and concurrent handler tests remain required. The planned measurement compares unprofiled retained `14032395` and the candidate on the identical sealed 64 graphs, two rounds of four copies of case 61, complete original-oracle responses, identity/seals, recovery and permits. Preserve every request, failure, process CPU delta and process-lifetime RSS; no percentile claim is made from four requests. The expected critical path is cached local verification, an incremental Linux build, then two short sequential arms; actual duration and interruptions must remain visible. This diagnosis does not replace the full accepted-a65 performance gates. Correctness, measured benefit and keep/revert decision remain pending.

Local release verification passed all 451 Cypher and 172 Explore library tests with the required persisted fixture environment and no ignored cases. Compilation took 82 seconds, followed by 95.52 seconds of Cypher tests and 4.51 seconds of Explore tests. All-target/all-feature Clippy for both packages passed in 5.68 seconds; existing manifest warnings remain. The modified test only follows the private field's representation; its cancellation and budget assertions are unchanged. Logs: `/private/tmp/graphite-deadline-immutable-tests.log` and `/private/tmp/graphite-deadline-immutable-clippy.log`. The measured benefit and keep/revert decision remain pending.

The unprofiled paired diagnostic compared the sealed `14032395` binary with committed `7ed20fccfd5bbdb3a9e03f8f423cb227e1bdab97` (candidate CLI SHA-256 `41514202cc77b8ffda68bd2ec8d3f38d75a22749cd947ed4cff8792e70abde19`). All 16 complete original-oracle responses, actual 64-graph scopes, both arms' 3,557 before/after seals, source/binary identities, recovery and permit checks passed.

| Round | Original request range (ms) | Candidate request range (ms) | Process CPU original → candidate |
| --- | ---: | ---: | ---: |
| First use | 47,945.530–47,946.658 | 7,043.040–7,044.294 | 139.83 → 27.80 s (−112.03 s) |
| Immediate repeat | 41,486.683–41,488.233 | 4,843.383–4,845.545 | 118.87 → 19.23 s (−99.64 s) |

Process-lifetime peak RSS was 5,444,460,544 → 5,440,991,232 bytes (−3,469,312 bytes). Retain the change for this measured incremental benefit. All current-arm samples are retained; the earlier faster profiled original run was not substituted. The actual gap between arms was 80.977 seconds and background host activity remains recorded. One offline audit initially used the wrong original-lane path; correcting that path preserved every assertion and did not rerun the workload. Raw archive SHA-256 `1425e3e4a4db5c4d48f28ec828f69007ed6b0c381ad788c34a379b4470eb18fe`; complete evidence `/private/tmp/graphite-immutable-deadline-pair-plan/paired-summary.json`. This sequential focused comparison establishes neither p50/p95 recovery nor final performance acceptance against accepted a65.


### Post-change traversal attribution

A single retained-binary profile at `7ed20fcc` reused the same sealed 64 graphs and original case 61 oracle, with a cold C4 round followed by a sampled warm C4 round. No product build or replacement run was needed. All eight complete typed responses, 3,557 before/after input seals, source/binary identities, recovery and permit checks passed. Cold requests took 7,422.354–7,423.405 ms with 29.36 s process CPU; sampled warm requests took 4,805.150–4,806.439 ms with 19.06 s process CPU. These are diagnostic observations, not a matched performance comparison or percentile acceptance.

The user-CPU profile contains 3,784 samples and 19.015 s sampled period, with no lost or throttled events; the recorded server build ID matches the sealed binary. A vDSO clock instruction accounts for 80.07% of self samples. However, 3,137 stacks (82.90%) stop in vDSO before reaching product code. All 647 product-resolved stacks include `PartitionPlan::rows`; the 120 resolved clock-leaf stacks all include `integrity_checkpoint`, 64 also include `read_record`, and 25 include checked-neighbor access. Clock/deadline work is therefore the dominant observed hotspot, but the truncated samples cannot all be assigned to one callback without additional evidence. This finding does not justify reducing validation or changing deadline semantics blindly.

Sampling enable acknowledgement preceded the first warm dispatch by 0.826 ms; the last complete body preceded disable by 1.748 ms. The retained boundary includes local response persistence and oracle checks. Background host activity is recorded; these samples establish neither full p50/p95 recovery nor CPU/RSS acceptance. Evidence: `/private/tmp/graphite-7ed-traversal-profile/summary.json`; raw archive SHA-256 `7228d7b8fe27d5576d9c0f56fdda22729cdf0a97fce54553e02512e37e13c358`. The next step is to inspect the captured register/unwind evidence before deciding whether another run is necessary.


Offline analysis then recovered the previously truncated callers without another workload run. The capture retained ARM64 registers and a bounded user SP/FP chain. Matching vDSO build ID and disassembly establish that the dominant instruction reads `CNTVCT_EL0`; the helper's LR points within vDSO, while its saved return chain reaches the caller. After stripping PAC bits, the first three saved returns map uniquely to captured executable mappings, and the exact BL/BLR instructions and `Instant` tail branch were checked against the matching ELF. Of the 3,137 formerly truncated samples, 3,136 return through `integrity_checkpoint` and one through `check_state`. Thus 82.88% of all 3,784 samples is now attributable to the integrity deadline clock path. Higher-frame symbol grouping remains secondary evidence, not the basis of that classification. One initially wrong libc disassembly offset is retained alongside its correction. Evidence: `diagnostic-traversal-warm-profile-after-deadline/lr-recovery-verification.json` under the same evidence directory. No product change or new measurement was made; the next implementation decision must retain cancellation, work accounting and bounded deadline responsiveness.

### Attempt 081 — Bound deadline clock reads during checked relationship partition sweeps

On the retained warm C4 traversal over 64 graphs at `7ed20fcc`, verified return addresses place 3,136 of 3,784 samples in the clock read from `integrity_checkpoint`. This attempt tests whether fixed work on records with an existing semantic proof needs fewer clock reads. Each source worker examines cancellation flags for every fixed step, including filtered arcs and empty rows. It reads the deadline on its first fixed step, after at most 1,024 further fixed steps, and at sweep and partition completion. The bound counts steps and carries no millisecond guarantee. A signalled token invokes the original parent-first check. Cold reads, ambiguous frames, large-record loops and proof publication retain exact deadline checks. The existing query work charges stay at their original sites.

Validation starts with deterministic cadence, control and legacy-frame tests, followed by the fixture-backed storage, Cypher and Explore libraries and all-target Clippy. The planned diagnostic pairs `7ed20fcc` with this candidate on the same sealed 64 graphs and case 61 at C4, comparing fully consumed oracle-checked responses, process CPU and peak RSS for first use and the immediate repeat. Formal performance acceptance remains the original representative multi-graph protocol against a65.

Correctness evidence for the final candidate: four focused tests and all 454 Cypher, 172 Explore and 307 Storage library tests passed with required real fixtures enabled and no ignored tests. All-target, all-feature release Clippy passed for those three packages; unchanged manifest warnings remain. Root review verified the five source files byte-for-byte against the tested candidate. Logs: `/private/tmp/graphite-cadence-081-gate/final.log` and `final-clippy.log`; original candidate patch SHA-256 `f975ef33cde2ba02037746cce97f30c69053cc676ff36ed559c4c93314552af7`. Retained for the planned matched diagnostic; latency, CPU and RSS benefit remain unmeasured, and final regression acceptance remains open.

The predeclared matched diagnostic completed on `43311c931a5e2643f69cd364f578065af7f8eace` against retained `7ed20fccfd5bbdb3a9e03f8f423cb227e1bdab97`, with one fresh process per arm and the same case 61 over all 64 real graphs at C4. First-use request durations were 7,111.833–7,113.155 ms versus 4,045.651–4,048.033 ms (corresponding request slots improved by 3,064.640–3,067.143 ms); process CPU was 28.00 versus 15.87 s. The immediate repeat was 4,894.911–4,896.018 ms versus 1,182.218–1,184.473 ms (3,710.475–3,713.800 ms shorter), with CPU 19.38 versus 4.70 s. Process lifetime peak RSS was 5,452,570,624 versus 5,453,676,544 bytes, an increase of 1,105,920 bytes. All 16 fully consumed typed responses matched the a65 reference results; both arms passed 3,557 input-file seals before and after, server identity checks, permit release and recovery. No request failed. Root independently inspected and reran the saved-response audit without rerunning the workload.

Retain this measured increment. The fixed original-then-candidate order, uncontrolled OS cache and two rounds do not establish a latency distribution or cumulative acceptance against a65. First-use here means the first requests in a fresh server process, not a cold OS cache. CPU is per-round process user+system time; RSS is lifetime peak rather than incremental query allocation. Evidence, all samples, predeclared plan, source/binary identities and environment observations: `/private/tmp/graphite-traversal-cadence-081-pair/`. The next performance decision is the existing representative cumulative acceptance workload, not another refinement of this isolated query.

The full predeclared a65-versus-433 native real64 run subsequently completed. All eight correctness/stability checks passed, with 8,198 complete typed responses and exact 73-case cross-arm answers, matched graph scopes, OOM/recovery checks and all input seals. Each arm supplied 20 C4 pressure samples per case; nearest-rank p50/p95 were independently recalculated from full-body response receipts. The existing under-100-ms rule selected 73 baseline and 48 candidate cases for 40 C1 samples each; those unequal selections do not substitute for the complete C4 comparison.

**Cumulative performance failed.** The largest absolute C4 regression was `dense/global-wide-wrapped-case-insensitive-distinct`: p50 5.256 → 2,318.433 ms (+2,313.177 ms), p95 50.112 → 2,480.331 ms (+2,430.219 ms). `localized-middle/global-wide-four-properties` p95 was 2.393 → 2,363.188 ms (+2,360.795 ms). The optimized traversal case still regressed against a65: p50 53.939 → 466.659 ms and p95 59.852 → 558.253 ms. Thirty-eight cases had higher observed p50 and thirty had higher observed p95; these counts are descriptive, not an additional every-query-no-noise acceptance rule. The seconds-scale regressions, CPU and RSS are independently sufficient to reject recovery.

| Boundary | a65 | 43311c93 | Conclusion |
| --- | ---: | ---: | --- |
| Launch to registry-ready | 23,665.032 ms | 23,752.762 ms | +87.730 ms in one matched pair; no claim of improvement |
| Load process CPU | 24.68 s | 24.45 s | Within resource constraint in this pair |
| Load peak RSS | 3,966,238,720 bytes | 3,972,227,072 bytes | Within 5% in this pair |
| Launch through first complete 73-case catalog | 24,507.677 ms | 43,924.217 ms | +19,416.540 ms; deferred work remains visible |
| First-use CPU | 1.64 s | 77.63 s | Failed CPU limit |
| First-use peak RSS | 5,142,237,184 bytes | 5,405,134,848 bytes | +262,897,664 bytes, +5.113%; failed RSS limit |
| C4 pressure CPU | 8.31 s | 859.79 s | +851.48 s; failed CPU limit |
| C4 pressure peak RSS | 5,193,207,808 bytes | 5,412,229,120 bytes | +219,021,312 bytes, +4.22%; within RSS limit |

This reuses each arm's saved graphs and therefore does not prove current frontend construction/save acceptance. Fixed arm order and uncontrolled OS cache remain limitations; all samples and failures are retained, not reduced to favorable cases. Evidence: `/private/tmp/graphite-43311c93-a65-full-plan/{audit-summary.json,case-timings.json,native-evidence.tar.gz}`; archive SHA-256 `7d35f3252b9d2745faa6e7ce037d454ce65e90e9bf12b6bc67ed0c3bccd6291e`. Attempt 081 remains a measured positive increment, not overall recovery. The next investigation profiles the largest absolute regression's exact 64-graph query before making any further product change.

### Attempt 082 — Reuse bounded clock polling in prepared candidate scans

The largest absolute C4 regression in the completed a65/433 real64 run was `dense/global-wide-wrapped-case-insensitive-distinct`. One further warm profile of that exact query, with the same 433 ELF, all 64 graphs and four concurrent requests, located 981 of 1,425 samples (68.84%) in the selected-record path `sweep_prepared → validate_node_reference → integrity_checkpoint → Instant::now`. Saved registers, frame pointers, stack bytes, live vDSO image and exact call instructions established those callers; only one recovered clock sample came from inventory construction. Eight complete responses (first-use plus sampled warm) and all 3,557 before/after input seals passed. No samples were lost. The profile does not independently quantify inlined string decoding or establish a changed query plan. Evidence: `/private/tmp/graphite-433-dense-distinct-profile/audited-attribution.json`; raw archive SHA-256 `524f2a2da9cedf141d439338b760c8ce63fbf2fb28af431cda78bd75ae7b1e95`.

This attempt changes only prepared scans' selected-record validation to reuse Attempt 081's existing positive-proof path and fixed-step clock cadence. It moves the same poll helper to the common integrity module without changing partition behavior. Per-candidate work ticks, raw-filter validation, cold/large-record checks and proof publication stay unchanged. Entry, successful early return and exhausted completion check the exact deadline, including an empty scan. No new cache, proof, planner or string-matching rule is added.

Two focused tests passed, followed by all 456 Cypher, 172 Explore and 307 Storage tests with required real fixtures and no ignored tests. Release all-target/all-feature Clippy passed; existing manifest warnings remain visible. Root reviewed the diff and confirmed all four source files match the tested candidate byte-for-byte. Correctness evidence: `/private/tmp/graphite-prepared-scan-082-gate/{receipt.json,run.log}`. Retain pending a matched 433-versus-candidate diagnostic of this same real64 C4 query, reporting full-response latency, process CPU and peak RSS; no performance benefit is yet claimed. Cumulative a65 acceptance remains failed until the full affected workload demonstrates recovery.

The matched diagnostic at `5f5d72a0d7214fe0386dcf9f85da2e70b6df66e3` completed against `43311c93` on the same case 29/all-64-graph C4 workload. First-use requests were 4,228.602–4,229.096 → 4,971.617–4,971.922 ms, a corresponding-request slowdown of 742.632–743.202 ms; CPU increased 16.70 → 19.53 s. Immediate warm requests improved 1,800.999–1,824.031 → 701.902–715.739 ms, shortening the corresponding requests by 1,088.902–1,118.855 ms; CPU decreased 7.13 → 2.76 s. Lifetime peak RSS was 5,730,508,800 → 5,698,400,256 bytes (32,108,544 bytes lower). All 16 complete original-a65 typed oracles, graph scope, 3,557 pre/post seals, permit release and recovery passed. A shared-clone object-chain checkout failure occurred before compilation or sampling and is preserved with the repaired same-revision source identity. Root independently reran the saved-response audit.

Retain the verified warm improvement for cumulative work, with the first-use regression explicitly unresolved and unaccepted; gains in one phase do not offset another phase. This single fixed-order pair supplies neither p50/p95 nor final a65 acceptance. Evidence: `/private/tmp/graphite-prepared-scan-082-pair/{PLAN.md,paired-summary.json,root-audit.json}`. Next investigate the measured first-use regression before changing the cold path; do not rerun the unchanged warm profile.


### Prepared-scan first-use attribution after Attempt 082

A cold-only profile of retained `5f5d72a0` ran the same case 29 against all 64 graphs at C4, without a warm-up or catalog request. All four complete original-a65 typed responses and all 3,557 before/after seals passed. Requests took 5,175.914–5,176.258 ms; process CPU was 20.11 s and lifetime peak RSS was 5,698,715,648 bytes. These are profiled diagnostic observations, not a matched comparison or percentile acceptance.

Of 3,867 samples, with none lost, exact return-site recovery attributes 1,909 (49.37%) to clock reads: 724 (18.72%) at ordinary cold-record entry, 614 (15.88%) at its exit, 540 (13.96%) in semantic walking/proof checks, and 31 elsewhere. Outer preprobe ordinal lookup accounts for 74 samples (1.91%), ordinary frame lookup for 86 (2.22%), and atomic proof publication for 478 (12.36%). This single candidate profile does **not** establish why Attempt 082 added 2.83 s of first-use CPU; duplicate lookup cannot be declared its cause from these samples.

Any subsequent cadence experiment must preserve the ordinary record API and exact checks for variable-length work and proof publication. Source review found that batching the cold successful-exit check could change error priority: a deadline expiring after proof publication could be overtaken by a later work-budget or expression error. Retain that exact exit unless a behavior change is explicitly justified. No production change or performance-recovery claim accompanies this attribution. Evidence: `/private/tmp/graphite-5f5d-cold-case29-profile/{audit.json,exact-calls.txt,raw.tar.gz}`; raw archive SHA-256 `9dba882d8193398a170f6d6001457ab84b8806885aadc3ebb15986b628e13e52`.

### Attempt 083 — Poll the fixed-size entry of a cold traversal read

The fresh-process case 29 profile at `5f5d72a0` attributed 724 of 3,867 samples (18.72%) to the ordinary entry clock on the specialized traversal fallback. This supports testing whether fewer entry clock reads reduce first-use CPU. The profile measures one candidate and does not identify the source of the earlier paired slowdown.

Based on `ba26a410`, the traversal fallback uses its existing per-worker fixed-step poll at entry. The shared reader still checks the exact deadline on successful cold exit and absence. Terminal invalid or unsupported data checks the deadline after any applicable recovery. A deadline expiring after detection can therefore surface as a timeout where the previous traversal returned the data error. A control error already returned by the reader propagates directly. Frame-table construction, recovery, variable-length decoders, reference checks and proof publication retain their exact controls. The ordinary record reader retains its exact entry and work charges remain unchanged.

First run targeted control, alias and proof-publication cases, followed by the fixture-backed Storage, Cypher and Explore library tests and release all-target/all-feature Clippy. After source review compare the base and candidate with case 29, all 64 graphs, C4 first use then immediate repeat, fixed arm order and fresh server per arm. Verify every full response against the original a65 oracle, input seals and service recovery. Report corresponding request milliseconds, process CPU per round and cumulative peak RSS separately. This diagnostic supplies no cumulative a65 acceptance result.

The candidate passed all three targeted control/proof regressions and all 456 Cypher, 172 Explore and 320 Storage library tests with required persisted fixtures and no failures or ignored tests. Release all-target/all-feature Clippy passed for all three packages; pre-existing manifest warnings remain. Evidence: `/private/tmp/graphite-cold-entry-083-gate/{candidate.patch,receipt.json,run.log}`. No measurement or acceptance claim accompanies this local candidate commit.

The matched real64 case 29 C4 diagnostic completed for exact `ba26a410e96a482125a2924fa101c51ddae67efd` → `8f29d454fe2837ab7b339ccd8947c1aab742f017`. Both binaries were built with the same explicit-target Rust 1.100.1 and two build jobs; the unchanged trusted 5a70 collector and original a65 response oracle were retained. A conservative host preflight first refused three idle background processes; their exact PID/start/command identities and CPU observations were recorded before this run was released. No background process was killed.

| Round | Parent request range (ms) | Candidate request range (ms) | Process CPU parent → candidate |
| --- | ---: | ---: | ---: |
| First use | 5,092.295–5,092.693 | 4,098.107–4,098.640 | 19.98 → 15.97 s (−4.01 s) |
| Immediate repeat | 719.668–728.805 | 697.487–715.034 | 2.82 → 2.73 s (−0.09 s) |

Corresponding first-use requests decreased by 993.655–994.586 ms; repeated requests decreased by 4.634–29.612 ms. Lifetime peak RSS increased from 5,698,084,864 to 5,699,444,736 bytes (+1,359,872 bytes). All 16 complete original-oracle responses, exact source/binary identities, actual 64-graph scopes, both arms' 3,557 before/after seals, permit release and recovery passed. Root independently reran the saved-response audit. Retain the measured first-use improvement; this fixed-order diagnostic is not p50/p95 acceptance, does not establish final CPU/RSS recovery against accepted a65, and supplies no construction evidence. Evidence: `/private/tmp/graphite-cold-entry-083-pair/{PLAN.md,paired-summary.json,root-audit.json,completed-evidence-seals.json}`; all raw responses and original preflight refusal remain.

### Attempt 084 — Reuse completed historical posting membership

The diagnostic build of `8f29d454` recorded the same work on each of four warm case 29 requests over all 64 graphs. Completing provenance rechecked 19,438,099 physical occurrences for membership. The separate scan of 14,387,070 candidates remains in this attempt. Counts identify work and do not assign it a CPU share. Evidence: `/private/tmp/graphite-case29-8f29-workcount-evidence/{source-seal.json,workcount-summary.json}`.

Based on `c7715b9a`, a completed ordered comparison or full alias reconciliation records the selected kinds in that graph's frame directory after its final caller checkpoint. Only an unrestricted check establishes the additional all-kinds bit. Retries using recovered temporary boundaries keep their evidence local to those boundaries. A hit still observes cancellation at entry and before success. The evidence concerns the multiplicity of historical postings. Current lookup existence, type, uniqueness and payload validation retain their own checks. This changes neither query work units nor plan selection.

Run the focused storage membership tests, then all fixture-backed Storage, Cypher and Explore library tests and release all-target/all-feature Clippy. After source review and correctness validation, compare base and candidate using the original case 29 query across all 64 graphs at C4, first use and immediate repeat in a fresh process per arm. Check complete responses against the saved a65 oracle, input seals, permit release and service recovery. Report request milliseconds, process CPU per round and cumulative peak RSS. The diagnostic and cumulative a65 acceptance are separate.

Correctness completed before measurement: 10 focused membership tests, 456 Cypher, 172 Explore and 323 Storage library tests passed with zero failures or ignored tests; release all-target/all-feature Clippy passed for all three packages. Root independently matched the tested production and test file hashes to the candidate. Evidence: `/private/tmp/graphite-membership-084-gate/{receipt.json,run.log,run.sh,candidate.patch}` (session 47106, exit 0). Performance remains unmeasured; this candidate is not final acceptance.

The exact `c7715b9ad962064acaf3e7c9373cb2bfd74b5881` → `0688c84b2654c10ea89533ad0bf71bb65da53602` real64 case 29 C4 pair completed (build session 69991, workload session 70399, both exit 0). Both builds used Rust 1.100.1, the same explicit Linux arm64 target and jobs=2. Root independently reran the complete-response audit: all 16 original typed-oracle responses, actual 64-graph scopes, exact build identities, 3,557 before/after seals per arm, permits and recovery passed.

| Window | Parent request latency | Candidate request latency | Parent → candidate process CPU |
| --- | --- | --- | --- |
| First use, four concurrent requests | 3982.072–3982.528 ms | 4121.488–4121.856 ms | 15.41 → 16.20 s (+0.79 s) |
| Immediate repeat | 692.722–734.907 ms | 666.501–669.163 ms | 2.72 → 2.65 s (−0.07 s) |

Corresponding first-use requests increased 139.128–139.564 ms; repeated requests decreased 23.560–66.905 ms. Lifetime peak RSS increased 34,250,752 bytes (5,697,748,992 → 5,731,999,744). Retain this intermediate candidate for its verified repeat-request benefit; first-use regression remains explicit and unaccepted. This fixed-order parent comparison does not establish causal attribution of every difference, repeated-request p50/p95, cumulative recovery against accepted a65, or construction acceptance. The initial host preflight refusal and subsequent exact-identity review of three idle background processes are preserved. No favorable rerun was selected. Evidence: `/private/tmp/graphite-cold-entry-084-pair/{PLAN.md,paired-summary.json,root-audit.json,completed-evidence-seals.json}` and both raw archives.

### Attempt 085 — Reuse the observed current kind of an exhausted posting list

In each counted warm case 29 request over all 64 graphs, 14,386,185 candidates reached the scan and were discarded after the current type check. All 885 CallSite hits still reached the projector. These counts identify avoidable traversal where every historical posting keeps its type; they do not assign CPU time to that work.

Based on `dd4f5626`, the checked scan observes only popped candidates in whole posting lists that its current-type filter can discard. Each candidate receives the existing traversal read and work charge. The storage cursor checks each ID against its next occurrence, including duplicates and aliases. After a source exhausts successfully and passes its final control checkpoint, Graphite records which complete lists resolved entirely to their historical kind on this immutable graph. An early stop, error or cancellation drops the cursor. A changed kind rules out that list. On later requests only the same current-type filter can use the evidence, and a local or inherited work budget retains the original sweep. Membership, per-record decoding, CallSite indexes and unique-layout evidence keep their existing contracts.

Run focused storage and Cypher checks followed by the fixture-backed Storage, Cypher and Explore library suites and release all-target/all-feature Clippy. After correctness review, compare the base and candidate on the same real64 case 29 at C4, first use and immediate repeat in fresh servers. Verify full original a65 oracle responses, input seals and recovery, and report individual request milliseconds, round CPU and lifetime peak RSS. Cumulative performance acceptance remains relative to a65.

Correctness gate completed before measurement (session 3866, exit 0): five focused tests, 459 Cypher, 172 Explore and 325 Storage library tests passed with zero failures or ignored tests; release all-target/all-feature Clippy passed for all three packages. Root independently matched every candidate file to the tested receipt. Evidence: `/private/tmp/graphite-whole-postings-085-gate/{candidate.patch,receipt.json,run.sh,run.log}`. Performance remains unmeasured.

The matched `dd4f56265c019b747825225b4b95083f4f4e96ae` → `623043f75cc66d3f7bb1b96cd75c1da290acf711` real64 case 29 C4 diagnostic completed (build session 6826 and workload session 28736, both exit 0). Root independently reran the strict saved-response audit. All 16 complete original typed-oracle responses, exact 64-graph scopes, source/binary identities, 3,557 before/after seals per arm, permit release and recovery passed.

| Window | Parent request latency | Candidate request latency | Parent → candidate process CPU |
| --- | --- | --- | --- |
| First use, four concurrent requests | 4042.681–4043.020 ms | 4243.556–4244.415 ms | 15.68 → 16.67 s (+0.99 s) |
| Immediate repeat | 671.920–674.619 ms | 4.466–6.312 ms | 2.67 → 0.02 s (−2.65 s) |

Corresponding repeated requests decreased 667.056–669.869 ms. First-use requests increased 200.805–201.519 ms; that regression remains explicit and unaccepted. Lifetime peak RSS decreased 1,064,960 bytes (5,698,306,048 → 5,697,241,088). Retain the substantial repeat-request benefit as an intermediate candidate. Fixed-order parent diagnostics do not establish cumulative recovery against accepted a65, server p50/p95, or construction acceptance. Original host preflight refusals, current exact-identity idle-process reviews and every sample remain preserved; no favorable rerun was selected. Evidence: `/private/tmp/graphite-cold-entry-085-pair/{PLAN.md,paired-summary.json,root-audit.json,completed-evidence-seals.json}` and both raw archives. Next evaluate the complete original 73-query workload against accepted a65 rather than infer general recovery from this case.

#### Cumulative a65 comparison after Attempt 085

The original 73-query real64 protocol completed against accepted `a65c8cb6704fd476c4dc9965e5d48116b48d0228` and exact `623043f75cc66d3f7bb1b96cd75c1da290acf711`. User unit `graphite-schema-native-623043f7` and monitor 21834 completed successfully; harvest/audit 44265 and root's independent raw audit 27152 exited 0. All 8,958 complete typed responses, actual 64-graph scopes, source-shard/query identities, capacity/OOM/recovery checks and exact cross-arm answers passed. Each arm has 73 first-use, 146 warmup and 1,460 C4 pressure responses. The unchanged p50<100 ms selection produced 2,920 baseline and 2,680 candidate C1 responses; one-arm-only cases remain unmatched. Nearest-rank p50/p95 and all samples were audited.

Performance remains failed. Relationship histogram C4 p50 is 52.931 → 653.632 ms and p95 105.338 → 1,298.352 ms; traversal count p50 is 55.289 → 531.575 ms and p95 68.030 → 981.609 ms. First-use CPU is 1.79 → 35.79 s and peak RSS 5,133,262,848 → 5,409,710,080 bytes (+5.39%, over limit). Pressure CPU is 8.40 → 50.94 s; peak RSS 5,186,740,224 → 5,413,122,048 bytes (+4.36%). Registry readiness is 24,336.138 → 23,469.627 ms, load CPU 25.40 → 24.57 s and peak RSS 3,958,460,416 → 3,969,896,448 bytes. Startup through first-use completion is 25,186.850 → 32,740.505 ms. No construction acceptance follows from this saved-input reuse run. Preserve the earlier per-attempt gains without treating them as cumulative recovery. Prioritize the two largest absolute relationship-query regressions for attribution before further implementation.

Evidence: `/private/tmp/graphite-623043f7-a65-full-plan/{PLAN.md,audit-summary.json,root-audit.txt,remaining-impact.json,native-evidence.tar.gz}`; raw archive SHA-256 `99af4b3725ea394a8bea2de89c24078d6cff06c7185ef8a5227284b57336ef4e`.

#### Relationship-query work attribution on 623043f7

A private instrumented build of exact `623043f7` (patch `911a85451199a01b5d63f2dd4d4da8f45ead0d8c7b5020ec52a34627dd636c93`, diagnostic tree `758e1c3f1af3875b89a03991bc6d4199f9773314`, ELF `80c2c31c55b12f730bcb7a874812cee58991bd911f0c6b9b5a74fc9569e98fe9`) counted the original case 36 relationship histogram and case 61 traversal count. Each used a fresh process over all 64 graphs, four concurrent first-use and four repeated requests. Build 42355 and workload 32607 exited 0. Root independently reran the audit of all 16 complete original-a65 responses, request/source identities, 3,557 pre/post seals, permits and recovery. Instrumentation remains outside the product branch.

For every repeated request of both cases, the actual route is partition, with 128 canonical layout hits and no layout scan or historical reconciliation. It visits 19,438,099 source references and 21,081,153 target references: all 40,519,252 checks use the existing fast semantic-proof path. Slow reads, actual semantic walkers and recovery are zero. The sweep consumes 21,081,153 arcs, rejects none by type or target, and produces 3,658 local edge slots. These measurements rule out plan fallback and repeated decoding for these warm requests; they do not attribute CPU among the fast-path operations. First-use requests share concurrent proofs, so request ordinal alone does not identify an exclusive cold owner. Next use one warm sample profile of the unmodified candidate to separate lookup, polling and aggregation costs before choosing a change.

Evidence: `/private/tmp/graphite-6230-relationship-workcount-plan/{PLAN.md,build-receipt.json,workcount-summary.json,root-audit.txt,completed-seals.json}`. Case 36 raw archive SHA-256 `ecd66e58326509bfee9113e9d707c13d2bc302f3bf32922329cf3bd2302f250d`; case 61 `5966eb4d62209805fac947c206d38055db214e91406778a8de6516e2b05bc113`. Counts-only diagnostic timings are not performance evidence.

#### Unmodified warm relationship profile

One case-36 warm C4 group over all 64 graphs was sampled on the unmodified `623043f7` ELF `b575e8c5c17f755101b3a3d040c4c5f75843f2bf95330e3a82aea02ce04ca88d`, after one complete cold C4 group. Capture/export session 95882 exited 0; the profiler's controlled SIGINT exit −2 was expected. Root independently checked all eight original-oracle bodies, identities, 3,557 pre/post seals and recovery. No rebuild or favorable rerun was used.

The 199 Hz user-CPU profile contains 963 samples, zero lost or throttled records. Exclusive leaves: partition source closure 284 (29.49%); `FrameAttempt::ordinal` 233 (24.20%); traversal validator 112 (11.63%); reference wrapper 103 (10.70%); adjacency range access 102 (10.59%); offset lookup 38; fixed callback closure 33; semantic bit 28; cached-frame access 22; vDSO 8. Actual executable mappings and the current ELF establish that 201 ordinal samples are in its binary-search loop, including 186 at `0x956700`, `ldr x16, [x11, x15, lsl #3]`. The partition closure is separate: 78 samples are in fixed-cadence instructions, 48 in slot-index/count updates, 20 in target-tag access, 18 in reference call preparation/results, and 120 remain mixed loop work. These are mutually exclusive leaf assignments, not summed inclusive stacks or a claim that all validation time is removable.

The offline parser initially retained an old hard-coded vDSO range; review caught it before attribution, and parsing was corrected to use this process's maps, raw PAC values and ELF PT_LOAD translation. All eight vDSO leaves remain unattributed because candidate return addresses lack sufficient caller instruction evidence. Sampling started after enable ACK and ended after the complete warm pool; the last-body-to-disable tail was 1.907 ms. This is attribution, not a latency or CPU acceptance measurement. Next inspect the real input mapping before trying a checked ordinal hint with the existing binary-search fallback; do not add a large lookup cache based on these samples.

Evidence: `/private/tmp/graphite-6230-warm-hist-profile/{PLAN.md,summary.json,leaf-attribution.json,attribution-verification.json,root-audit.txt,completed-seals.json}` and independent `/private/tmp/graphite-6230-hist-pc-review/{disasm.txt,pc.tsv,summary.json}`. Raw archive SHA-256 `6973dbb17bb7487368d56f4add0d65332d9f082ffc12f0ffec974ef357a74f0a`.

### Attempt 086 — Verify a predicted physical frame ordinal against the lookup offset

On exact uninstrumented `623043f7`, the warm all-64-graph C4 relationship histogram yielded 963 user-CPU samples. Of 233 leaves in frame ordinal lookup, 201 landed inside the binary-search loop and 186 on its indexed load. Separate work counters found 40,519,252 warm source and target reads per request, all using previously proved frames. The sampled distribution identifies a candidate for optimization; it does not estimate recoverable time.

The input audit checked the index, offsets and node data against the sealed manifest on all 64 head graphs. For all 19,438,099 physical occurrences and all 19,438,099 nonzero slots, subtracting the first physical occurrence ID from the lookup ID predicted an ordinal with the exact stored offset. The 660,145,939 holes were counted separately. The audited data contained no aliases or duplicate IDs. Evidence: `/private/tmp/graphite-6230-ordinal-hint/{audit.py,counts.jsonl}` and `/private/tmp/graphite-6230-hist-pc-review/{disasm.txt,summary.json}`.

Based on `b2a7e812`, try that ordinal after the existing checked offset conversion. Use it only when its start equals the authoritative lookup position. A missing first ID, subtraction underflow, out-of-range prediction or unequal position falls through to the original binary search and disputed-frame recovery. The ordinary, traversal and occupied-slot readers keep their checkpoints and work charges. There is no added table or load-time pass.

Check the nonzero, sparse and aliased fixture plus existing earlier-occurrence, invalid-offset, recovery and cancellation cases, then all fixture-backed Storage, Cypher and Explore tests and strict all-target/all-feature Clippy. After correctness review, compare the parent and candidate using the original case 36, all 64 graphs at C4, fresh server first use and immediate repeat, with complete original a65 oracle bodies, seals, permit release and recovery. Record absolute request milliseconds, CPU per round and lifetime peak RSS. This diagnostic is separate from cumulative a65 acceptance.

Correctness completed before measurement (session 2513, exit 0): 11 selected-frame tests, all 459 Cypher, 172 Explore and 326 Storage library tests passed with zero failures or ignored tests; strict all-target/all-feature Clippy passed for all three packages. Root independently matched the tested three-file patch against the integrated candidate. Evidence: `/private/tmp/graphite-ordinal-086-gate/{candidate.patch,receipt.json,run.sh,run.log}`. Performance remains unmeasured.

The exact `623043f75cc66d3f7bb1b96cd75c1da290acf711` → `66153ae086a3328ae4e412349482b7012d1eb2e0` case-36 real64 C4 pair completed (candidate build 51865 and workload 72282, exit 0). The unchanged 623 baseline ELF was reused with its true source identity; only the candidate was rebuilt. Root independently reran the strict saved-response audit: all 16 complete original typed-oracle responses, actual 64-graph scopes, source/binary identities, 3,557 before/after seals per arm, permits and recovery passed.

| Window | Parent request latency | Candidate request latency | Parent → candidate process CPU |
| --- | --- | --- | --- |
| First use, four concurrent requests | 4910.664–5217.389 ms | 2882.832–2884.944 ms | 20.54 → 11.25 s (−9.29 s) |
| Immediate repeat | 1250.964–1253.311 ms | 573.776–575.306 ms | 4.98 → 2.29 s (−2.69 s) |

Lifetime peak RSS decreased 4,927,488 bytes (5,447,012,352 → 5,442,084,864). Retain the verified first-use and repeat-request improvement. Preserve every request including the parent first-use spread; no favorable rerun was selected. These fixed-order parent observations do not establish cumulative recovery against a65, p50/p95 acceptance across the original query catalogue, or construction performance. Evidence: `/private/tmp/graphite-histogram-086-pair/{PLAN.md,paired-summary.json,root-audit.json,completed-evidence-seals.json}` and both raw archives.

#### Cumulative a65 comparison after Attempt 086

The original 73-query real64 protocol completed on exact accepted a65 versus `66153ae0`. Unit `graphite-schema-native-66153ae0`, monitor 11497, harvest/audit 57471 and root raw audit 18337 all completed successfully. All 8,998 complete typed responses, exact cross-arm answers, 64-graph scope, source/query identity, capacity/OOM/recovery checks passed. Each arm retained 73 first-use, 146 warmup and 1,460 C4 pressure responses. The original eligibility rule selected 73 baseline and 68 candidate cases for C1, yielding 2,920 and 2,720 samples; unmatched cases remain unmatched.

Cumulative performance still fails. Histogram C4 p50/p95 is 87.378/105.796 → 333.730/340.140 ms; traversal count 51.533/59.901 → 206.226/221.139 ms. Case 29 p50 is 4.458 → 5.918 ms but p95 12.035 → 334.046 ms; preserve the raw tail and inspect request interleaving before attributing it to an algorithm change. Load CPU is 24.55 → 24.68 s and peak RSS 3,966,619,648 → 3,968,253,952 bytes. First-use CPU is 1.80 → 30.40 s and peak RSS 5,141,508,096 → 5,405,863,936 bytes (+5.142%, still over limit). Pressure CPU is 8.20 → 26.15 s and peak RSS 5,206,790,144 → 5,413,154,816 bytes (+3.963%). Registry readiness is 23,367.412 → 24,343.658 ms; startup through first use is 24,141.923 → 32,667.661 ms. Readiness increased in this fixed-order pair; no unique cause is established. Native saved-input reuse supplies no construction acceptance. Retain Attempt 086's independently verified gain without claiming cumulative recovery.

Evidence: `/private/tmp/graphite-66153ae0-a65-full-plan/{PLAN.md,audit-summary.json,root-audit.txt,remaining-impact.json,native-evidence.tar.gz}`; raw archive SHA-256 `561399764dffd108e0bd9e647aff06d1181c66faecf8b8487a78b87fe5f62fe5`.

The retained case-29 audit inspected all 20 pressure samples (seven above 100 ms). Isolated C1 p95 is 3.348 → 3.013 ms; the preceding 623043f7 warmup already contained a 298.468 ms tail. Client-cycle overlap includes local validation and proves coexecution only, not server queueing or CPU blocking. Do not attribute this mixed-load tail to Attempt 086 without server-side evidence. No extra workload was run for this audit. Evidence: `/private/tmp/graphite-6615-case29-tail/{tables.md,tail-audit.json,long-overlaps.json}`.

#### Current-code attribution after Attempt 086

A single bounded diagnostic profiles the unchanged `66153ae0` ELF (`aa8b97491f8467dff3085ff2e5b7b3f4ee6b786c7f3716c5f859f5432db9ea79`), using original case 36 across all 64 graphs: four concurrent cold requests, then four concurrent warm requests sampled at 199 Hz with 16 KiB DWARF stacks. Capture session 12650 completed; all eight complete responses are byte-identical to the accepted-a65 oracle. Input seals, exact source/binary identity, permits and recovery passed. Root independently checked response bytes, scope, identity, sample totals and archive digest. This is current-code attribution, not a cumulative acceptance rerun.

The 466 samples contain no lost samples. Exclusive leaves account for the entire 2.341708250 s sampled period: partition row closure 128 (27.47%), traversal validator 95 (20.39%), stored offset 41 (8.80%), cadence closure 40 (8.58%), ordinal 36 (7.73%), neighbor slices 35 (7.51%), reference wrapper 33 (7.08%), semantic proof lookup 31 (6.65%), cached frames 21 (4.51%), and six remaining samples. Three vDSO-only samples stay unattributed. Percentages estimate sampled user CPU; they do not establish the benefit of changing a function. The sampling window includes 2.641 ms after the last client response interval for local persistence/validation. Previous 623 profile proportions are not transferred to this code.

Evidence: `/private/tmp/graphite-6615-warm-hist-profile/{summary.json,leaf-attribution.json,root-audit.txt,raw.tar.gz}`; archive SHA-256 `ad8c8f5721336e5e209ebb13c67ba14a5c60a655ed0e670e63b94fab53c5f2e4`. The next isolated experiment targets the separately identified owner-ID allocation: represent a verified contiguous authoritative occurrence-ID sequence by its first ID and count, preserving explicit historical IDs and all validation obligations. This may avoid 77,752,396 bytes of ID-vector capacity on these sealed inputs; it is not yet a measured RSS or CPU gain.

### Attempt 087 — Store a verified contiguous occurrence-owner sequence as a range

The 6615 full real64 comparison completed 8,998 original-oracle responses. First-use peak RSS increased from 5,141,508,096 to 5,405,863,936 bytes (+5.142%). The sealed head graphs contain 19,438,099 occurrence IDs, whose explicit u32 vectors request 77,752,396 bytes in aggregate. The 64-graph data audit verified contiguous physical owner IDs independently for each graph. Capacity gives a reason to test a smaller representation; it does not establish which allocations produced the measured process peak.

Based on `26d45c5f`, the existing directory walk checks each authoritative owner ID against the first ID plus the physical ordinal, rejecting arithmetic overflow. Only a nonempty ordered directory that passes every comparison retains a first ID and count. A sparse or repeated sequence retains exact IDs collected during the existing second frame-boundary pass. Reordering carries IDs through the original cancellable sort, and recovery from node data retains its explicit IDs. The occurrence membership, alias and semantic checks consume the same owners and keep their control boundaries. Frame starts, tags and proof bitmaps retain their existing representations; no work moves to load.

Check nonzero and maximum IDs, wraparound, duplicates, gaps, reordering, advisory payload headers and ordinary lookup behavior. Follow with the existing fixture-backed Storage, Cypher and Explore library tests and strict all-target/all-feature Clippy. A matched real64 comparison should report first-use peak process RSS alongside anonymous and file-backed RSS, first-use CPU, repeated query latency and correctness. No resource saving is claimed before measurement.

Local correctness gate completed at `/private/tmp/graphite-owner-087-gate/receipt.json`: focused directory-owner test (six layouts), 459 Cypher, 172 Explore and 327 Storage library tests passed with no failures or ignored tests. Three-package release all-target/all-feature Clippy passed, retaining the existing manifest unused-dependency warnings. The normal-clone gate exited 0; root independently matched the integrated `checked.rs` SHA-256 `ea8e5703661cf8ee028815c2aacdad51401047d510c87ce7312f50290b527744` to the tested source. Independent source review found no lost owner, overflow, alias, sorting or cancellation obligation. Retention remains provisional pending the declared parent-relative real64 measurement; no RSS saving is yet claimed.

#### Attempt 087 parent comparison

The exact `66153ae0` → `d3a65abbdde1de9578ff951688454653dc107e82` case-36 real64 C4 pair completed (build 33721 and workload 62386 exited 0). Candidate tree `5ddde8563307811ebe4c40baf3485a3c39eb8924`, ELF SHA-256 `af057b2ed1ebe73efd11d442d632bd4a3e5768a286b6bfdc3b01e69b8a1b4080`. The original baseline artifact was reused; only the candidate was built. All 16 complete original-a65 responses, source and binary identities, 3,557 input seals per arm, permits and recovery passed. Root independently reran the raw audit.

| Boundary | Parent | Candidate | CPU user+system |
| --- | --- | --- | --- |
| First-use C4 | 2930.546–2933.293 ms | 3841.988–3844.570 ms | 10.75 → 12.96 s (+2.21 s) |
| Immediate repeat C4 | 601.512–603.044 ms | 591.643–595.096 ms | 2.38 → 2.31 s (−0.07 s) |

Process lifetime peak RSS decreased 83,910,656 bytes, from 5,456,613,376 to 5,372,702,720 bytes. This is measured process RSS, distinct from the theoretical ID-vector capacity reduction. It is not an independent warm-phase peak. Retain the demonstrated memory benefit for composition, while explicitly leaving the approximately 912 ms cold latency and 2.21 s cold CPU increases unaccepted. Do not attribute their cause from the allocation reduction or select a favorable rerun; inspect the affected cold path before changing another mechanism. This fixed-order parent diagnostic does not establish cumulative a65 acceptance, query p50/p95 or construction performance. Evidence: `/private/tmp/graphite-owner-087-pair/{PLAN.md,paired-summary.json,root-audit.json,completed-evidence-seals.json}` and both raw archives.

#### Attempt 087 cold attribution

One bounded capture per exact 6615 and d3a production ELF sampled the first C4 case-36 request round over all 64 graphs, then retained the same four unprofiled repeat requests. Both persisted workload exits are 0 and the guest process check found no remaining workload. All 16 original-a65 response bodies, scope, source/binary identity, 3,557 seals and recovery checks passed. Root independently verified response bytes, identities and raw archive digests. No rerun was selected.

At 199 Hz, the parent has 1,872 samples (9.407034 s sampled period), candidate 2,064 (10.371858 s). The cold inventory closure's existing offset-slot LDR has 215 → 320 samples; its loop decrement has 154 → 157. The candidate's largest frame-build instruction group is the existing node-tag load (47 samples). OwnerIds::at has only one candidate leaf sample: its static per-row call does not justify getter inlining. These distributions do not identify the unique cause of the unprofiled cold regression or estimate the benefit of changing a function. There are 549/550 vDSO-only leaves whose caller is not established by ordinary stacks; keep their attribution separate. Sampling retains a 1.782/2.988 ms post-response tail for local persistence/validation and does not replace acceptance timing.

Evidence: `/private/tmp/graphite-owner-087-cold-profile/{PLAN.md,root-audit.txt}` and each arm's `summary.json`, `leaf-attribution.json`, `hot-instructions.txt`, and `raw.tar.gz`. Raw archive SHA-256: parent `4e75c651ca2da573545ceace7846611dc6fbb3ede252d2b640eca9878daa8b58`, candidate `4afde747c9308d0ac1b31deb8688784e555d98deeff722aa6c8334daeb78fac0`. Retain the memory gain and unaccepted cold regression; no getter optimization is justified by these samples.

The raw vDSO stack audit subsequently recovered callers using each current executable mapping, ELF load segment and sized symbol, then verified the recovered BL/BLR instructions. This is separate from the ordinary truncated stacks above. Canonical inventory's per-selected-record callback has 230 → 227 recovered vDSO samples, distinct from its physical-ordinal batch checkpoint. The candidate call at `0x6cf034` occurs after tag selection and before the fixed offset/posting comparison (`checked.rs` line 397 at d3a). Other clocks belong to checked-offset callbacks (221 → 235) and record callbacks (66 → 71); no global callback throttling is justified. The stable canonical cost supports a separate bounded-checkpoint experiment, not an explanation of Attempt 087's added cold CPU. Evidence: each arm's `clock-call-attribution.json`, `clock-call-instructions.txt`, and candidate `canonical-clock-context.txt`; aggregate `paired-summary.json` and `completed-seals.json`.

### Attempt 088: poll deadlines by bounded canonical inventory comparisons

The case-36 cold C4 capture on the 64 saved graphs attributes 230 parent and 227 candidate vDSO samples to the existing selected-occurrence deadline check in canonical inventory (candidate return address 0x6cf034). The separate callback at each 1,024th physical ordinal remains exact. These samples identify work shared by both revisions and do not establish the cause of Attempt 087's cold regression.

Only the Cypher inventory comparison of an occurrence against its owner lookup and posting uses the existing fixed-step control. Each selected comparison checks cancellation flags, including the parent chain, and the first and every 1,024th fixed step check the deadline. Unselected physical occurrences still count towards the separate exact batch checkpoint. The scope is bounded to at most the fixed tag count. Canonical declines, final proof publication, cache hits, legacy reconciliation, frame recovery and record validation retain exact checks. The ordinary storage API retains its callback sequence and the query charges the same work units.

Validate focused interruption, historical substitution and oversized-tag cases, then the fixture-backed Storage, Cypher and Explore libraries and all-target/all-feature Clippy. Compare the previous and candidate production ELFs with the same first and immediate-repeat case-36 C4 requests, all 64 graphs, original a65 response oracle, seals, recovery, process CPU and peak RSS. The matched pair can attribute an incremental change; cumulative performance acceptance still uses the full a65 protocol.

Local gates completed with exit 0: two new traversal-inventory tests, the existing canonical publication/cancellation test, all 459 Cypher, 172 Explore and 329 Storage library tests, and three-package release all-target/all-feature Clippy. No tests failed or were ignored. The initial test-only callback error-type compile failure remains in `focused.log`; it was corrected before the final frozen patch and successful gates. Root independently matched all three integrated source files to the tested normal clone. Evidence: `/private/tmp/graphite-canonical-088-gate/{receipt.json,candidate.patch,focused-final.log,full.log}`; full log SHA-256 `27dfb12de458a5abb717ee152e8aa7c4087d9ff438987267ffae11450559d183`. No performance result is claimed before the declared parent-relative real64 pair.

#### Attempt 088 parent comparison

Exact d3a versus `4716c1e4ec8183d2e7aa244af421fa321dde9226` completed the original case-36 real64 C4 cold/repeat pair. Candidate tree `f359641478270f9a75352dbf2bee188c2f8314ba`, ELF SHA-256 `a11ca089a0cf4f67140ef495e1e4ad053635d0e003381e40ccb964b5d6e0bedb`; build 39493 and pair 92031 exited 0. All 16 complete original-a65 responses, 64-graph scope, source/ELF identities, 3,557 input seals and permits/recovery checks passed. Root independently reran the raw audit; the guest is clear of the completed workload.

| Boundary | Parent d3a | Candidate 4716 | CPU user+system |
| --- | --- | --- | --- |
| First-use C4 | 3146.445–3148.377 ms | 2244.941–2247.616 ms | 11.45 → 8.71 s (−2.74 s) |
| Immediate repeat C4 | 580.111–582.107 ms | 588.525–589.686 ms | 2.30 → 2.31 s (+0.01 s) |

Lifetime peak RSS decreased 6,373,376 bytes (5,384,388,608 → 5,378,015,232 bytes). Retain the approximately 901 ms first-use gain; the 7–8 ms repeat-request increase is also retained and is not declared recovered or offset by the cold gain. This fixed-order diagnostic cannot establish per-case p50/p95, cumulative acceptance against a65, or construction performance. Return to the original 73-query cumulative protocol before choosing another optimization. Evidence: `/private/tmp/graphite-canonical-088-pair/{PLAN.md,paired-summary.json,root-audit.json,completed-evidence-seals.json}` and both raw archives.

#### Cumulative a65 comparison after Attempt 088

The exact 4716 full original 73-query real64 protocol completed: unit `graphite-schema-native-4716c1e4` exited 0, monitor 15746 and harvest 7993 completed, and root independently reran the audit. All 8,998 complete typed responses, exact cross-arm answers, 64-graph scope, input/source identity, capacity/OOM/recovery passed. C1 eligibility remained 73 base/68 head (2,920/2,720 samples); each arm retains 73 first-use, 146 warmup and 1,460 pressure responses. No missing comparison was synthesized.

Loading CPU is 24.58 → 24.32 s and RSS 3,962,015,744 → 3,978,215,424 bytes; first-use CPU 1.55 → 28.55 s and RSS 5,133,615,104 → 5,325,877,248 bytes (+3.745%); pressure CPU 8.17 → 25.83 s and RSS 5,177,438,208 → 5,335,142,400 bytes (+3.046%). All RSS windows are within 5% in this pair, but first-use/pressure CPU remains over limit. Histogram C4 p50/p95 is 52.910/104.497 → 333.032/340.031 ms; traversal count 55.250/59.478 → 210.086/219.189 ms. Registry readiness is 23,649.257 → 23,388.859 ms; startup through first use 24,473.654 → 30,908.632 ms. Preserve the substantial zero/four-properties query regression (p50 0.204 → 140.997, p95 1.110 → 147.245 ms) without assigning a cause from client timings. No cumulative performance or construction acceptance. Evidence: `/private/tmp/graphite-4716c1e4-a65-full-plan/{PLAN.md,audit-summary.json,root-audit.txt,resource-comparison.json,native-evidence.tar.gz}`.

### Attempt 089 — Separate endpoint identity from unused property values

`6ba50447f0e729c7ae2458178183c018da4e376f` corrects the dependency boundary without changing established predicate evaluation. Counts, labels, IDs and edge-only projections validate required endpoint identity/framing rather than unused strings; actual property and whole-node reads remain checked. The exploratory full-pattern predicate schedule was rejected after an existing work-budget regression and authority review; its failure receipts remain in `/private/tmp/graphite-edge-jvm-gate/full-r4c-depth/`. Rust passed 962 module tests, strict Clippy and 120 HTTP checks. JVM final query/HTTP tests and exact changed-file coverage passed locally; remaining platform branches require CI aggregation.

Exact source tree `e93b2044c07b59e89a3903198c96db502f0fc5f6`, Linux ELF `fd86a8cad4c3a7fe128924d1aba0b894b255c7090b3af0c1c6fb205e1a811647`. Build 86035, original full unit `graphite-schema-native-6ba50447`/monitor 3597 and audit 33950 ended successfully. The unchanged 73-query real64 protocol checked 8,958 complete responses: 73 first-use/146 warmup/1,460 pressure per arm and 2,920 baseline/2,680 candidate C1 samples. All typed oracles, scope, exact cross-arm, source/input seals, OOM and declared recovery checks passed.

| Boundary | a65 | 6ba |
| --- | --- | --- |
| Load CPU / peak RSS bytes | 26.46 s / 3,963,727,872 | 25.06 s / 3,972,087,808 |
| First-use CPU / peak RSS bytes | 1.84 s / 5,136,248,832 | 29.59 s / 5,330,866,176 |
| Pressure CPU / peak RSS bytes | 8.34 s / 5,180,850,176 | 70.58 s / 5,335,117,824 |
| Histogram C4 p50 / p95 | 49.899 / 107.665 ms | 893.974 / 1338.983 ms |
| Traversal count C4 p50 / p95 | 55.711 / 60.766 ms | 846.448 / 1355.226 ms |

Registry readiness 25,314.044 → 24,272.257 ms; startup through first use 26,012.219 → 31,923.443 ms. RSS independently remains within 5%, but first-use/pressure CPU and query latency fail. Retain the semantic correction, not its added cost; no performance recovery or construction/save acceptance is claimed. The per-origin `candidate_kind` callback is a new exact-checkpoint path compared with 4716's bounded traversal callback; profile the actual candidate before changing it. Evidence: `/private/tmp/graphite-endpoint-identity-a65-full-plan/{audit-summary.json,resource-comparison.json,completed-evidence-seals.json,native-evidence.tar.gz}`. No favorable rerun.

#### Attempt 089 warm attribution

The exact 6ba ELF was sampled on the original real64 histogram with four concurrent requests after four complete cold oracle requests. All eight complete typed bodies, 3,557 seals and recovery checks passed. The 199 Hz capture has 1,372 samples and no lost or throttled samples. Of 724 vDSO leaves, 723 map through verified current-ELF call instructions to `checked_candidate_kind`: 316 at entry return address `0x688f08` and 407 at final non-control exit `0x689264`. Those leaves account for 52.70% of samples (approximately 3.633 s of sampled period); endpoint validation itself accounts for 138 exclusive leaves (10.06%). The last response-to-disable tail is 3.160 ms and is retained. This is attribution, not an accepted speedup. Evidence: `/private/tmp/graphite-6ba-warm-hist-profile/{attribution-verification.json,completed-seals.json,clock-call-attribution.json,clock-call-instructions.txt,raw.tar.gz}`.

### Attempt 090 — Bound successful candidate-header deadline polling

Hypothesis: the newly introduced per-origin exact clock checks dominate warmed relationship traversal. Use the existing fixed-step cancellation/deadline cadence only for a bounded successful header read whose physical directory is already captured. Resolve the authoritative lookup offset and ordinal, retain historical aliases, read the actual supported tag, and check cancellation again before returning. Cold directory construction, disputed-index recovery, missing slots, unsupported tags and terminal data errors retain the existing exact path. The public exact getter, general matcher, full endpoint framing, original work charges and final traversal checkpoint remain unchanged. No new proof cache or skipped candidate validation is introduced.

Validate cold cancellation, historical aliases with unused bad values, warm return cancellation, missing slots, disputed-index recovery and unsupported-tag control priority, then the original 120 HTTP fixture queries, all affected Storage/Cypher/Explore tests and strict Clippy. Compare exact parent 6ba and the committed candidate on the unchanged real64 histogram cold/repeat C4 pair, including all typed bodies, seals, recovery, CPU and RSS. Parent-relative gains will not establish cumulative acceptance against a65. No performance result is claimed before this measurement.

The frozen five-file correction passed two new storage boundary tests, the original 120 HTTP fixture checks, all 459 Cypher / 173 Explore / 332 Storage library tests (964 total, none ignored) and strict release all-target/all-feature Clippy. Root independently compared every integrated source file against the tested normal clone. Exact patch SHA-256 `b4ca73823e6f9ec52ededbada4ca4c7bc73be98354005efc41c39f0cdb59f78f`; original session 66630 exited 0. Evidence: `/private/tmp/graphite-bounded-header-090-gate/{receipt.json,storage-focus.log,http-focus.log,full.log,clippy.log}`. Performance remains unmeasured for this increment.

#### Attempt 090 parent comparison

Exact candidate `9645355931609ce36cd2cb44a01e00f6d59b72d2`, tree `54b6647331f1deb93215fe4e73a1d232446f1cf1`, ELF `a16f4cf844f7c4d7270d4ada20a0ee53afb79da65af5614ca2349bd1a5861793` was compared with the exact 6ba parent on the unchanged real64 histogram C4 cold/repeat pair. Build 2808 and pair 52086 exited 0. All 16 complete original-oracle bodies, actual 64-graph scope, 3,557 pre/post seals, identities and permits/recovery checks passed.

| Boundary | Parent 6ba | Candidate 964535 |
| --- | --- | --- |
| Cold request latencies | 4742.572, 5835.705, 5837.427, 5837.767 ms | 3464.644–3466.160 ms |
| Cold CPU | 19.88 s | 13.55 s (−6.33 s) |
| Immediate-repeat latencies | 1804.734–1805.077 ms | 892.159–895.598 ms |
| Immediate-repeat CPU | 7.17 s | 3.55 s (−3.62 s) |
| Lifetime peak RSS | 5,381,750,784 bytes | 5,382,950,912 bytes (+1,200,128; +0.0223%) |

Retain the measured cold and warm benefit. Preserve the parent's cold dispersion and every response; no favorable rerun was performed. This parent-relative diagnostic does not establish p50/p95 recovery, cumulative acceptance against a65, independent cold/warm RSS windows or construction performance. Evidence: `/private/tmp/graphite-candidate-header-090-pair/{PLAN.md,paired-summary.json,completed-evidence-seals.json}` and both raw archives. Remaining repeated endpoint validation is a separate optimization question, not permission to relax its dependency or control contract.

### Attempt 091 — Reuse completed endpoint checks within one registered graph generation

Hypothesis: after Attempt 090 removes the dominant exact-clock cost, repeating endpoint header and framing checks on every warm relationship sweep remains avoidable work. Reuse only checks that a successful wildcard sweep has already completed for the same graph allocation, source tag and direction. This follows the existing review proposal; it does not introduce eager admission validation or change explicit predicate evaluation.

The candidate's owner retains the actual graph Arc, preventing mutation of its public CSR buffers through safe exclusive access while the proof exists. Executor consumption checks Arc identity. Every sweep still reads adjacency ranges and labels, preserves occurrences, ordering, work charges and bounded control polling, and checks source inventory through the existing caller. Only a complete wildcard relationship-type sweep may publish after its final exact control checkpoint. Target-tag filtering happens after endpoint checks; typed, failed and cancelled sweeps cannot publish a partial domain. The certificate covers endpoint headers and framing over decoded adjacency, not property values or raw-file integrity.

Root reviewed the five-file candidate against the current Graph ownership and traversal implementation before authorizing compilation. The initial review patch is `/private/tmp/graphite-complete-sweep-091.patch`, SHA-256 `b2ba0dd171bc747b146242ae8bb46958b7ecbce6888f4e00bd31bece52248c5e`, based on `9645355931609ce36cd2cb44a01e00f6d59b72d2`; it is not yet integrated or validated. First run focused generation/direction/filter/failure/cancellation checks, the original 120 HTTP fixture cases, affected Rust module tests and strict Clippy. If those pass, compare the exact committed candidate with Attempt 090 on the existing real64 histogram cold/repeat C4 pair, retaining complete response oracles, seals, recovery, CPU and RSS. No performance gain, keep decision or cumulative acceptance is established at this stage.

The first tested candidate passed 461 Cypher, 173 Explore and 332 Storage tests, the focused boundaries and 120 HTTP queries, and strict Clippy (session 86151). API review nevertheless found that adding a private field to the publicly constructible `ServedGraph` and `GraphLease` would break external Rust struct literals. The final candidate keeps both public declarations unchanged and owns the proof in a private registry entry. Query handles capture the graph and proof under the same registry lock; restoring a public handle starts a new empty proof. Existing entries retain their proof across catalog updates only when the served Arc is identical.

The compatibility correction's first compilation failed because two internal tests still supplied the old private query input type; those inputs were updated without changing their assertions. Final session 16645 exited 0: all 173 Explore tests, 120 HTTP queries, formatting and three-package all-target/all-feature strict Clippy passed. The three Cypher source files are byte-identical to the first tested candidate, so its 461 Cypher and 332 Storage results are reused. Final patch SHA-256 `ebd78454dcc2f8657cc0aa5a1ea5124d2014c039cbe3a64e2767c069a47eb921`. Root independently compared all six integrated source files with the tested normal clone and verified both receipts' log hashes. Evidence: `/private/tmp/graphite-complete-sweep-091-gate/receipt.json` and `/private/tmp/graphite-private-registry-091-gate/receipt.json`, including the retained compilation failure. Performance remains unmeasured for this increment.

#### Attempt 091 parent comparison

Exact candidate `32ee6d951e22104f23b3bd98973278fbdbb2eda9`, tree `05756823ba6049cc190a8e0de54f0c9fd4b37acd`, ELF `cf9bce79b4fd5eb127e19a4abd5571ea49da65d3e54289ca8f0ca0e6da6cdb82` completed the unchanged real64 histogram C4 cold/repeat pair against Attempt 090. Build session 82678 exited 0 (49.20 s); measurement session 66790 exited 0. All 16 complete original-oracle responses, actual 64-graph scope, 3,557 pre/post seals, identities and permits/recovery checks passed. Root reran the raw audit and verified the guest had no remaining workload process. The scoped host preflight exception covered only the unchanged idle user server; the three previously observed JVM processes had exited naturally. The original preflight refusals and identity review are retained.

| Boundary | Parent 964535 | Candidate 32ee6d |
| --- | --- | --- |
| Cold request latencies | 2417.613–2420.940 ms | 1861.237–1862.678 ms |
| Cold CPU | 9.37 s | 7.20 s (−2.17 s) |
| Immediate-repeat latencies | 892.055–894.844 ms | 207.223–209.740 ms |
| Immediate-repeat CPU | 3.55 s | 0.82 s (−2.73 s) |
| Lifetime peak RSS | 5,383,741,440 bytes | 5,376,724,992 bytes (−7,016,448) |

Retain the measured cold and warm benefit. This pair does not establish cumulative p50/p95 or CPU/RSS acceptance against a65, independent cold/warm RSS windows, the zero/four-properties query's cause, or construction performance. Evidence: `/private/tmp/graphite-endpoint-091-pair/{paired-summary.json,root-audit.json,completed-evidence-seals.json}` and both raw archives. No favorable rerun or workload change was used.

#### Cumulative a65 comparison after Attempt 091

Exact `32ee6d951` completed the unchanged full 73-query real64 protocol in unit `graphite-schema-native-32ee6d95` (MainPID 113171, final inactive/dead/PID 0/exit 0). Original monitor 1182 and archive/audit 65491 exited 0. All 9,198 complete typed responses, exact cross-arm answers, actual graph scope, input/source seals, OOM and declared recovery checks passed. Each arm executed 73 first-use, 146 warmup, 1,460 C4 pressure and 2,920 C1 requests. All 73 cases met the unchanged per-arm C4-p50-below-100-ms C1 rule; no missing samples were synthesized.

| Boundary | Accepted a65 | Candidate 32ee6d |
| --- | --- | --- |
| Loading CPU / RSS bytes | 24.47 s / 3,959,005,184 | 23.52 s / 3,964,170,240 |
| First-use CPU / RSS bytes | 1.56 s / 5,131,837,440 | 28.08 s / 5,326,319,616 |
| Pressure CPU / RSS bytes | 8.27 s / 5,179,748,352 | 10.54 s / 5,337,649,152 |
| Histogram C4 p50 / p95 | 50.953 / 107.465 ms | 71.091 / 136.770 ms |
| Traversal count C4 p50 / p95 | 53.757 / 62.627 ms | 70.182 / 77.637 ms |
| Histogram C1 p50 / p95 | 34.308 / 35.483 ms | 53.667 / 55.364 ms |
| Traversal count C1 p50 / p95 | 33.542 / 35.028 ms | 52.999 / 54.195 ms |

All RSS windows remain within 5%; first-use CPU and pressure CPU (+27.45%) do not. Registry readiness is 24,119.355 → 22,659.885 ms; startup through first use 24,956.509 → 30,160.206 ms. The zero/four-properties C4 p50/p95 is 0.219/3.013 → 40.573/55.409 ms, while its newly available C1 is 0.255/0.302 → 0.352/0.502 ms. Do not infer a cause from this contrast or make the sub-millisecond isolated query the optimization priority. Profile the remaining material relationship-sweep overhead before another change. No cumulative performance recovery or construction/save acceptance. Evidence: `/private/tmp/graphite-091-a65-full-plan/{audit-summary.json,resource-comparison.json,selected-query-comparison.json,completed-evidence-seals.json,native-evidence.tar.gz}`.

#### Attempt 091 remaining warm attribution

Exact `32ee6d951`/`cf9bce79` was sampled on the original real64 histogram after four cold requests, with four warm C4 requests at 199 Hz using the existing disabled-start/FIFO-ACK DWARF sampler. Session 43151 exited 0. All eight complete typed responses, 3,557 seals, identity and recovery checks passed. The capture contains 159 samples (approximately 0.799 s sampled period), no lost samples and no recorded throttle events. Exclusive leaves are 94 in the partition source loop, 33 in `Source::neighbor_slices`, 31 in the slot-recording closure and one unresolved vDSO leaf. The last-body-to-disable tail is 1.695 ms. The smaller capture does not support precise estimates for tiny categories or a new acceptance claim.

Current process mappings and ELF LOAD segments locate the checked adjacency call at `0x714814`, followed by copying its result from stack memory at `0x714818`–`0x714824`. All 33 neighbor-slice samples resolve to that actual function in this ELF. This identifies an out-of-line checked helper inside the row loop, not permission to remove range validation. Evidence: `/private/tmp/graphite-091-warm-hist-profile/{summary.json,leaf-attribution.json,sweep-disassembly.txt,completed-seals.json,raw.tar.gz}`.

### Attempt 092 — Inline the checked adjacency slice helper

Hypothesis: allowing the compiler to inline `Source::neighbor_slices` removes per-row call/result-transfer overhead and enables simplification at the caller without changing bounds checks, missing-row behavior, errors, polling or work accounting. The candidate is one `#[inline]` annotation; it adds no proof state or new unchecked path. Base is `4b81ca456` (native product `32ee6d951`). No performance gain is presumed from the sample percentage.

Use the existing focused sweep and registry checks, 120 HTTP fixture cases, full affected Rust libraries and strict all-target/all-feature Clippy. Reuse the warm target directory and real fixture set; expect approximately 3–5 minutes for compilation and complete correctness feedback, with focused results first. Only after those gates pass and the exact candidate is committed, compare the same original real64 histogram cold/repeat C4 pair against `32ee6d951`, retaining all responses, seals, CPU/RSS and recovery evidence. A positive increment still requires a later cumulative accepted-a65 comparison. Current state: isolated candidate under correctness validation, not integrated or measured.

Session 24063 subsequently exited 0: two focused sweep tests, registry lifecycle test, 120 HTTP queries, 461 Cypher / 173 Explore / 332 Storage library tests and strict all-target/all-feature Clippy passed without ignored tests. Root matched the integrated one-line source change byte for byte against the tested normal clone. Evidence: `/private/tmp/graphite-inline-neighbors-092-gate/{receipt.json,candidate.patch,full.log,clippy.log}`. The candidate is ready for the declared exact-binary comparison; no performance result is claimed yet.

The first Linux build (session 86913, exit 0; candidate `e19312c7b`, ELF `3c4887ea6fbc6b06a947fe6d4383b953ff56415c8ddb408a4c0fc2846ece137c`) did not implement the hypothesis: the actual partition source-loop disassembly still contains two calls to `neighbor_slices`. No performance run was launched for this ordinary-inline hint. Preserve its source/build/test evidence in `/private/tmp/graphite-neighbor-inline-092-pair/candidate/`. The same one-line experiment is being revised to `#[inline(always)]`; its generated code and affected correctness gates must pass before measurement. This is not a measured gain or rejection of a measured positive increment.

The forced-inline revision passed the same focused and HTTP checks, all 966 library tests with none ignored, and strict Clippy in original session 47548 (exit 0). Root matched the final source against the tested clone; `/private/tmp/graphite-inline-neighbors-092-forced-gate/receipt.json` seals the exact patch and logs. The unpushed experiment commit is amended to this validated revision, preserving the ordinary-hint build and source evidence. Linux code generation and the declared multi-graph performance comparison remain pending.

#### Attempt 092 mixed parent comparison

Exact forced-inline candidate `8807f84d9ae72a0f2d16baba8d061529e76ff12a`, tree `475ce27b81dfaed3262665b258d3fb8c2755c893`, ELF `be15137453cec615e684e66c0390836dd315f280e0c0d93d9b06b66418910098`, built successfully in session 86621 (47.95 s). Exact-symbol disassembly confirms the source-loop helper calls are gone; two range-error construction closures remain. The first overly broad symbol assertion counted those closures as helper calls, and its shell continued into the declared pair; exact-symbol and branch inspection during parent preparation corrected that diagnosis. The original inspection record is retained. No workload was restarted or altered.

Pair session 55983 exited 0. All 16 complete typed responses, actual 64-graph scope, 3,557 pre/post input seals, identities and permits/recovery passed. Root reran the raw audit; the guest had no remaining workload process.

| Boundary | Parent 32ee6d | Candidate 8807f8 |
| --- | --- | --- |
| Cold request latency | 2407.757–2409.149 ms | 3203.810–3204.671 ms |
| Cold CPU | 8.85 s | 12.55 s (+3.70 s) |
| Immediate-repeat latency | 206.911–208.927 ms | 169.590–170.987 ms |
| Immediate-repeat CPU | 0.80 s | 0.66 s (−0.14 s) |
| Lifetime peak RSS | 5,381,152,768 bytes | 5,384,216,576 bytes (+3,063,808) |

Retain the verified warm benefit as an intermediate candidate, with the cold increase unresolved and unaccepted. Do not claim cumulative recovery or offset the cold cost with the warm gain. Attribute the cold path before changing it or repeating acceptance; no favorable rerun. This pair establishes neither accepted-a65 p50/p95 nor independent phase RSS or construction performance. Evidence: `/private/tmp/graphite-neighbor-inline-092-forced-pair/{paired-summary.json,root-audit.json,completed-evidence-seals.json}` and both raw archives.

#### Attempt 092 cold attribution: integrity control, unresolved variance

The existing cold-only real64 C4 captures contain 1,898 parent samples (9.538 s sampled period) and 1,147 candidate samples (5.764 s), with no lost or throttle events reported in either capture. Their cold CPU observations, 11.56 s and 6.81 s respectively, have the opposite direction to the uninstrumented pair above. These instrumented observations do not replace that pair, establish an inline-induced regression or establish recovery.

Inspection of the exact ELF hashes above confirms actual branch instructions from the cold `traversal_kind` closure to `CancelToken::integrity_checkpoint`, from that checkpoint to `Instant::now`, and from `Timespec::now` to `clock_gettime`. The corresponding call addresses are `0x642cc0 / 0x5bfcbc / 0xb263a4` in the parent and `0x63559c / 0x5bfb30 / 0xb258d8` in the candidate. Recovered clock stacks contain 528 parent and 158 candidate samples; 333 and 54 respectively have the traversal closure as their first product consumer beyond the cancellation token. This identifies a material cold integrity-control path, not the number of calls executed or the cause of variance between runs.

A second shared `Control::checkpoint` address also calls the cancellation token. Its monomorphized symbols alias scan and endpoint implementations, so the symbol chosen by the recovery script cannot establish a unique scan attribution. Preserve that ambiguity instead of assigning its samples to a guessed caller. Source inspection confirms that cold framing validation uses exact checkpoints, while already-proven fixed-size traversal uses the existing bounded cadence. The next design question is whether control placement within required record validation causes avoidable repeated work while preserving cancellation, deadlines and corruption detection. This evidence does not justify another general query-engine optimization or removal of validation.

No product code changed during this attribution review. Keep the warm increment intermediate and cold causality unresolved. Evidence: `/private/tmp/graphite-092-cold-attribution/{attribution-review.json,attribution-review-seals.json}`, both exact-binary disassemblies, captured mappings, recovered stacks and original perf data.

#### Attempt 092 cumulative a65 comparison

The first full cumulative comparison of `8807f84d9` against accepted a65 is now complete. The original 73-query real64 protocol produced 9,198 complete responses; exact cross-arm answers and all eight correctness/scope/OOM/recovery checks passed. Each arm completed 73 first-use, 146 warmup, 1,460 C4 pressure and 2,920 C1 requests. The original systemd unit exited 0; raw-response and percentile audit also passed.

| Boundary | a65 → 8807f84d | Result |
| --- | --- | --- |
| Loading CPU | 24.09 → 23.59 s | Within limit |
| First-use CPU | 1.50 → 28.29 s (+26.79 s) | Over limit |
| Pressure CPU | 8.09 → 9.26 s (+1.17 s; +14.46%) | Over limit |
| Load / first-use / pressure RSS | +0.218% / +3.781% / +3.152% | Each within 5% |
| Histogram C4 p50 / p95 | 59.166 / 103.566 → 60.953 / 116.292 ms | Remaining latency increase |
| Traversal count C4 p50 / p95 | 51.740 / 60.109 → 62.120 / 68.093 ms | Remaining latency increase |
| Histogram C1 p50 / p95 | 34.299 / 36.478 → 44.143 / 45.635 ms | Remaining latency increase |
| Traversal count C1 p50 / p95 | 33.499 / 34.342 → 44.052 / 48.771 ms | Remaining latency increase |

Keep the previously verified warm increment, but cumulative acceptance still fails. The earlier 092 mixed parent comparison and instrumented cold captures remain separate evidence; this run does not resolve their causal uncertainty. The zero/four-properties C4 p50/p95 is 0.212/2.394 → 34.721/50.107 ms; its C1 p50 is 0.246 → 0.278 ms. Do not chase the sub-millisecond isolated percentage or infer a contention cause from that contrast. Startup through first use is 23,996.900 → 30,254.531 ms. No construction/save performance claim. Exact identities, all samples and audit are retained under `/private/tmp/graphite-092-a65-full-plan/`, with `completed-evidence-seals.json`.

#### Attempt 092 remaining warm attribution

Exact 8807f84d/be151374 completed the original real64 histogram cold/warm diagnostic in session 70633 (exit 0). All eight complete typed responses, 3,557 seals, identity and recovery passed. The warm capture contains 125 samples, 0.628 s sampled period, no reported lost/throttle events, and a 1.686 ms body-to-disable tail. It is too small for precise percentages or performance acceptance. Captured mappings and exact ELF disassembly locate per-arc poll counter work at 0x6226c8–0x6226e4, cancellation/ancestor reads at 0x6226e8–0x622700, and calls to the slot-recording closure at 0x622694/0x6226b8. These are remaining work, not proof they can be removed. Deadline/cancellation behavior must survive any proposed change.

The offline leaf audit initially failed because its ELF-layout input had not been supplied. Reusing the already verified exact candidate ELF layout from the cold capture allowed the same audit to finish without rerunning the workload. Evidence: `/private/tmp/graphite-092-warm-hist-profile/{summary.json,leaf-attribution.json,sweep-disassembly.txt,completed-seals.json,raw.tar.gz}`. Separately, source review found full framing and cross-field scalar-proof expectations that prevent casually replacing whole-record checks with field-only reads. A known-absent property on a fixed-schema kind remains a possible dependency refinement, not an approved semantic change or measured optimization.

### Attempt 093 — Inline the existing partition recording callback

The exact 092 warm profile has 26 of 125 exclusive samples in the slot-recording closure, with actual calls at 0x622694 and 0x6226b8. This identifies an out-of-line callback on each accepted arc, not a promised speedup. The candidate adds an inline(always) attribute to that same closure, without changing its body, traversal, range checks, polling, counts or first-encounter selection. A direct expression attribute is rejected by stable Rust (E0658); placing the attributed closure as a block tail compiles on the pinned 1.100.1 compiler. No nightly feature or new helper/state is introduced.

Base is ce96d603b, native 8807f84d. An isolated normal clone holds the candidate. First run formatting, focused completed-sweep and HTTP checks, all Cypher/Explore library tests and strict three-package Clippy; reuse unchanged Storage/registry correctness evidence. Expected local feedback is 3–5 minutes using the existing target cache and required persisted fixtures. Only after correctness and exact committed Linux code-generation inspection pass, compare the unchanged real64 histogram cold/warm C4 pair with 8807f84d. Preserve every response, seal, CPU/RSS observation and failure. Do not run performance if the callback remains out of line. No performance benefit or keep decision is established yet.

The isolated candidate passed both focused sweep tests, all 120 HTTP fixture queries, 461 Cypher and 173 Explore library tests with no ignored tests, and strict three-package all-target/all-feature Clippy in session 34461 (exit 0). Independent source review and root whitespace-normalized comparison establish that the existing callback body is unchanged. Root integrated the exact tested file. Receipt and retained logs: `/private/tmp/graphite-record-inline-093-gate/receipt.json`. Linux code generation and performance remain unverified.

#### Attempt 093 parent comparison

Exact candidate `970589c236850c3246a29fda3858d1ecfaca888f`, tree `bbd33e43db6cbfb4905d092f94e837679d07cf33`, ELF `5688b8034ebf449ceafc4d293e5aedcbbec941885f3dce0fa6144afeab5cb358` built successfully in session 19013. Exact-symbol and source-loop disassembly confirm the old per-arc recording callback and its calls are gone. A local preparation helper then failed on an undefined Python Path name before creating the pair launcher; fixing that helper started the workload once. No measurement was restarted.

Pair session 7909 exited 0 on the unchanged real64 histogram C4 cold/repeat protocol. All 16 complete original-oracle responses, input seals, source/binary identities and recovery checks passed. Parent 8807 cold latency was 2207.492–2209.438 ms, candidate 2316.907–2317.762 ms; cold CPU was 8.27 → 8.29 s. Warm latency was 166.760–170.099 → 157.135–158.731 ms and CPU 0.65 → 0.62 s. Lifetime peak RSS was 5,377,585,152 → 5,382,725,632 bytes (+5,140,480).

Retain the modest measured warm increment for composition, preserving the adverse cold-latency observation. This is not recovery of the material first-use regression, a causal explanation of cold variance, independent phase RSS acceptance or cumulative a65 p50/p95 acceptance. Do not launch repeated stabilization runs to magnify this small benefit. Evidence: `/private/tmp/graphite-record-inline-093-pair/{paired-summary.json,completed-evidence-seals.json}`, exact disassembly and both raw archives.

Published ce96d603b's Rust Linux job `143257636960` failed before product compilation because the configured mirrors.edge.kernel.org Ubuntu mirror timed out. One targeted rerun (`143259556319`) failed at the same installation step; Windows Rust checks passed. Preserve both failures and stop blind retries. The mirror/bootstrap issue requires a separate correction, not weakened compilation/static-link gates.

#### First-use attribution of the actual initial query batch

The 092 cumulative archive identifies cases0–3 as the dominant early wall-time batch: four unlabeled zero-result property queries, not the relationship histogram used in earlier cold diagnostics. They share a four-property OR predicate and differ in projection. Their observed span was 5,383.959 ms within the 7,463.598 ms first-use sequence. This establishes wall-time relevance, not CPU attribution.

Exact current native 970589c2/5688b803 sampled those four original requests on all64 graphs using the existing199Hz disabled-start/FIFO-ACK DWARF sampler. Source request/oracle hashes and each original64-graph scope were independently checked against the previously audited archive. Session14092 exited0: eight complete cold/warm bodies,3557seals,identities and recovery passed. The isolated batch intentionally differs from the full scheduler, which began case4 about0.229ms before the last initial response completed; it is diagnostic, not full-phase acceptance.

Cold CPU was20.43s, latency5234.917–5235.202ms; immediate-repeat CPU1.51s, latency425.540–426.528ms. The cold capture has3969samples (19.945s sampled period), no reported lost/throttle events and a2.400ms disable tail.1665samples include the kernel clock function; most vDSO callers remain truncated and are not uniquely attributed.601exclusive samples are in the atomic OR helper. Captured mappings and exact ELF calls at0x63397c/0x63395c and0x633534/0x633514 place those atomic calls in the semantic record-validation path.

Source review identifies consecutive framing and semantic publication after complete semantic validation. Semantic proof already includes exact physical framing. An independently reviewed next hypothesis is to let framing readers accept either proof and remove only that redundant framing publication, preserving standalone framing publication, all checkpoints and control-error precedence. No new state or relaxed record validation is needed; the additional Acquire read on some framing paths is a real tradeoff and requires existing alias/cancellation tests plus representative cold and warm measurement. No performance gain is established for this hypothesis. Evidence: `/private/tmp/graphite-093-first-batch-profile/{summary.json,atomic-call-counts.json,atomic-call-disassembly.txt,completed-seals.json,raw.tar.gz}`.

### Attempt 094 — Reuse semantic proof for structural framing

The first-use initial-batch profile above identifies two atomic publications after a successful semantic record check. The candidate removes only the redundant framing-bit publication: `framing_proven` accepts the existing semantic proof or the standalone framing proof. Both Acquire reads and the semantic Release publication remain. Full framing, string/reference validation, exact checkpoints, cancellation/error precedence, occurrence/domain proofs and table identity are unchanged. This adds no state. Semantic-first lookup can add an Acquire read for framing-only records, so warm traversal tradeoffs must be measured rather than assumed away.

Base7d61f9823 has native970589c2. The isolated candidate adds a behavior test proving that cancellation before semantic publication cannot make an alias structurally warm, while successful semantic validation can, and warm cancellation/domain isolation remain intact. Run focused Storage correctness then full Storage/Cypher/Explore libraries and strict all-target/all-feature Clippy with existing required fixtures/cache (expected3–5minutes). Root reviewed the two-file patch independently before integration. No gain or keep decision yet.

After correctness, reuse the existing native build and pair machinery with a declared four-round C4 diagnostic per arm: original initial zero-result cases0–3, their repeat, four histogramcase36 first traversals, then histogram repeats. This measures the targeted cold work and a warm traversal tradeoff with one graph load/seal sequence per arm instead of separate reloads. Preserve32complete original-oracle responses,3557seals,identities,recovery,per-roundCPU and lifetimeRSS. The original query text/timeouts/scope remain unchanged; this is a parent-relative diagnostic, not the full73-query acceptance schedule or a fresh-cold histogram test. Expected build about1minute and pair2–4minutes, one heavyjob at a time. No favorable reruns or construction acceptance claim.

Original gate69270 exited0: focused alias/publication test, all461Cypher/173Explore/333Storage library tests (967total, zeroignored) and strict three-package all-target/all-featureClippy passed. Root independently matched both integrated source hashes and every receipt log hash, inspected full suite summaries, and excluded the nested FIFO child from totals. The receipt's initial summary-count assertion rejected that child summary; correcting its accounting required no product test rerun. Evidence: `/private/tmp/graphite-semantic-framing-094-gate/receipt.json`. Performance remains unmeasured.

#### Attempt094 target and endpoint-only comparisons

Exact0a2c2de2cc86d35affb938cd49299afbd5277f06, treeb7420e87fccd32361dbbd8b2cbd0f700866d5042, ELF62525c4b6ba6465784b898bc86b202a639c43c1182b7e3c25fa229b2e17c8019 built successfully in34830. Pair70037 exited0 with all32complete original-oracle responses,3557seals,identities and recovery passing. Against native970589c2, initial-batch cold CPU fell19.99→17.77s (−2.22s), latency5183.165–5183.431→4596.987–4597.274ms. Its immediate repeat CPU was1.56→1.54s, latency429.663–432.291→398.599–404.378ms. After those property queries, histogram-first CPU was2.15→2.18s and histogram-warm0.62→0.61s; warm latency161.629–162.975→155.640–157.041ms. LifetimeRSS5,261,529,088→5,184,708,608bytes; do not attribute this residency observation solely to a removed atomic operation.

The explicitly separate fresh endpoint-only pair20054 also exited0; all16responses,seals,identities and recovery passed. This exposed an adverse observation: fresh histogram CPU6.78→8.04s (+1.26s), latency1770.322–1773.349→2069.764–2069.906ms. Warm CPU0.62→0.61s, latency156.709–159.191→155.746–158.756ms; lifetimeRSS5,383,843,840→5,377,916,928bytes. Neither pair is a cumulative a65acceptance or independentphaseRSS comparison.

Retain the verified target initial-batch benefit as an intermediate candidate, with the fresh endpoint-only increase unresolved and unaccepted. The former cannot offset the latter. Semantic-first probing adds a read on framing-only hits; this is a candidate explanation, not a measured attribution of the full delta, especially given earlier cold variance. No favorable repeat, acceptance waiver or new mechanism. Both full evidence sets and seals are under `/private/tmp/graphite-semantic-framing-094-pair/` and `/private/tmp/graphite-semantic-framing-094-endpoint-pair/`.

### Attempt 095 — Publish framing and semantic proof in one atomic word

Attempt 094 removed duplicate semantic-path publication but added a second Acquire load on framing-only hits; its separate cold endpoint result remains adverse and unaccepted. This candidate replaces the two private bitmaps with one two-bit-per-physical-record bitmap. Framing-only validation publishes bit 0; full semantic validation publishes both bits with one Release OR. Each reader checks its own bit with one Acquire load. This preserves the distinction between valid framing and valid values/references without adding a proof layer, changing validation scope, or moving checkpoints. The earlier exact first-batch profile motivates reducing publication work; it does not prove this representation will improve latency. Combined cache-line traffic remains a measurement risk.

Base `5451d77ba` contains native Attempt 094 plus documentation. Both indexed and reconstructed frame tables allocate 32 records per word, with independent state for each table. New behavioral checks exercise ordinals 31/32/63/64, aliases, invalid string IDs after framing-only success, and barrier-started concurrent framing/semantic publishers. Existing cancellation and domain-isolation checks remain unchanged. Independent source review confirmed the masks, Release/Acquire ordering and absence of checkpoint changes.

The declared feedback sequence reuses the required fixtures and compilation cache: focused tests, complete Storage/Cypher/Explore libraries, and strict Clippy (expected 3–5 minutes), followed by one exact Linux build (about one minute). Reuse the existing real64 four-round initial-batch/after-warming-histogram diagnostic and a separate fresh endpoint pair, with unchanged original requests, oracles, 64-graph scopes and complete response consumption. Retain CPU, lifetime RSS, input/source seals and recovery results. Parent is exact `0a2c2de2cc86d35affb938cd49299afbd5277f06`; neither pair replaces the original 73-case cumulative a65 acceptance. One heavy job at a time; no favorable repeats. Candidate correctness, performance and disposition are pending.

Original gate `11358` exited 0: focused 2/2; complete Cypher 461, Explore 173 and Storage 335 (969 total), no failures or ignored tests; formatting and strict three-package all-target/all-feature Clippy passed. Root independently compared the integrated source hashes and every receipt log hash and excluded the nested FIFO child from suite totals. Receipt: `/private/tmp/graphite-packed-proof-095-gate/receipt.json`; patch SHA-256 `f5a32ae354972d92c9d58b66140ee86c9f8fb075ca2ceada100f1b2b6e28586e`. This establishes affected correctness only; native measurement remains pending.

#### Attempt 095 measured tradeoffs

Exact candidate `29d3b5f13f632938d0a591ea5a7906f236c51e42`, tree `40e1da23e6a9fd7106dfda525fad11e619ee6bb6`, ELF `72ec7082c42544f509b021d58947dbc1e7f403d866cfcbd922bbb276d7f81344` built successfully in session 3801. Free guest space was 789 MiB before and 686 MiB after; no evidence was deleted. Initial-pair session 75712 and separate fresh-endpoint session 62102 both exited 0. All 48 original-oracle responses, source/binary identities, 3,557 input seals and recovery checks passed.

| Boundary | Parent 094 → candidate 095 latency (ms) | CPU (s) |
| --- | --- | --- |
| Initial property batch, cold | 4572.644–4573.285 → 4679.857–4680.100 | 18.00 → 18.41 |
| Initial property batch, warm | 390.492–394.287 → 408.349–426.518 | 1.49 → 1.55 |
| Histogram after property warming, first | 544.733–547.380 → 565.473–565.949 | 2.16 → 2.26 |
| Histogram after property warming, repeat | 153.094–156.976 → 161.367–161.655 | 0.60 → 0.62 |
| Separate fresh histogram, cold | 1890.223–1891.849 → 1920.846–1922.699 | 7.34 → 7.44 |
| Separate fresh histogram, repeat | 160.141–161.387 → 154.583–157.417 | 0.62 → 0.61 |

Initial-pair lifetime peak RSS was 5,293,006,848 → 5,241,090,048 bytes (−51,916,800); separate endpoint lifetime peak RSS was 5,378,637,824 → 5,379,637,248 (+999,424). These are retained observations, not independently measured phase peaks or an attribution to bitmap size. The representation still uses two bits per physical occurrence; its allocation change alone does not explain the first RSS difference. Neither targeted cold workload improved, and the warm directions differ across the declared boundaries. Do not turn either warm observation into a stable overall benefit or dismiss the positive RSS observation as noise without evidence.

Retain 095 as a mixed, unaccepted intermediate candidate under the repository's incremental-benefit rule; the RSS/warm tradeoff remains unresolved. No full cumulative acceptance run, favorable repeat or new optimization is justified by these results alone. Higher-priority cold cost remains unresolved, and a lower lifetime RSS observation cannot waive latency/CPU constraints. Raw archives, summaries, identities and completed seals are retained in `/private/tmp/graphite-packed-proof-095-pair/` and `/private/tmp/graphite-packed-proof-095-endpoint-pair/`. Both are parent-relative diagnostics, not original a65 acceptance, construction evidence, or repeated-request p50/p95 distributions.

Independent review rechecked all 48 archived typed response bodies, exact source/ELF identities, seals, CPU arithmetic, recovery and final manifest hashes. Initial readiness lifetime HWM was parent 3,972,382,720 versus candidate 3,981,656,064 bytes: the candidate started 9,273,344 bytes higher and ended 51,916,800 lower after cold requests. A lower readiness watermark therefore does not explain the final difference. The difference of watermark growth (−61,190,144 bytes) is neither an independent phase peak nor causal attribution. Preserve this unresolved observation rather than dismissing it or trading it against the higher-priority cold regression.

#### First-use duplication and node-kind attribution after Attempt 095

The failed cold-target hypothesis prompted measurement of actual completed work instead of another proof-state optimization. An isolated diagnostic at `6135381607306c20c91ff305089f4ad383306539`, parent `8c415610a`, retains the existing semantic `fetch_or` return value. An already-set semantic bit identifies a successful cold walk that completed after another validator published the same physical-table ordinal. Thread-local counters are returned through the existing Rayon preparation results and merged once on the querying thread; two helper tests verify nested-scope and per-tag conservation. Failed requests cannot supply complete counters. No lock, proof coordination, predicate change or checkpoint change was introduced. This diagnostic patch is not integrated into the product.

Focused diagnostic tests and strict three-package Clippy passed in session 9612. Root verified the patch/source and log receipts. Exact Linux build session 81773 exited 0: tree `a71f96a59c605678cd2ddfc1645713be5fe454ff`, ELF `521c16ead9459ad0bab8b3e3989949b4be674edd39d1c834cb771022f23429bd`. Diagnostic run 6301 exited 0 on the unchanged original real64 four-round requests. All 16 complete original-oracle responses, input seals, source/binary identities and recovery passed. All 17 successful diagnostic request records match the expected query multisets and phases, including the separate `RETURN 1 AS ok` recovery. Instrumented timings/RSS are not performance evidence.

| First four C4 property queries | Successful semantic walks | Already-published semantic proof observed | Difference |
| --- | --- | --- | --- |
| All physical kinds | 67,557,581 | 48,119,482 | 19,438,099 |
| CallSiteNode | 19,418,661 | 14,366,747 | 5,051,914 |
| Other kinds | 48,138,920 | 33,752,735 | 14,386,185 |

71.23% of successful semantic completions observed an already-published semantic proof. The difference equals the loaded 19,438,099-node inventory in this fixture; the counter itself describes physical-table publications, not a universal logical-node identity assertion. There were 77 completed frame-table builds, of which the existing OnceLock rejected 13, leaving 64 published tables. Immediate repeats and both later histogram rounds added no semantic completions or table builds. Framing-only work, inventory/lookup scans, failed walks and referenced-target byte work are outside these counters. Instrumentation may change overlap; these counts cannot be converted into recoverable CPU or projected latency.

This evidence changes the next action. Do not add coordination locks merely because overlap is large. First reconcile the required-value dependency with fixed-kind field absence: these queries ask four CallSite fields, yet 48,138,920 completed semantic walks concern other kinds. Current `node_property` validates semantics before deciding applicability, and scan admission also validates before getter dispatch. The current P5 dependency description distinguishes complete framing from validation of actually required values. A proposed refinement must explicitly test and document the before/after malformed-input case: an invalid unused StringConstant value SID with an absent caller_class field, versus reading value or returning the node. Full frame validation, missing targets, unknown kinds and dynamic Annotation-key checks must remain. Changing only the getter would leave scan admission inconsistent. This is the next scoped contract/implementation review, not a proven optimization or permission to omit required checks.

Evidence, complete raw stderr and archive, parser, query bindings and final seals: `/private/tmp/graphite-proof-duplication-diagnostic-run/`. Diagnostic source/helper receipt: `/private/tmp/graphite-proof-duplication-diagnostic-gate/receipt.json`; patch SHA-256 `92526d02488a341a3b9fedca3670d5740c0db592633179013e4a45e51603d6ed`.

Independent audit re-parsed the raw stderr and all 16 archived response bodies, checked exact query multisets rather than submission order, verified 64-graph scope, input seals, build identity and recovery, and recomputed every counter/tag total. Cold and warm completion orders differ; only the round aggregates are compared. The first-publication and winning-table counts match the readiness inventory for this fixture. No instrumented runtime or RSS claim is made.

### Attempt 096 — Validate fixed-kind absence without reading unused values

The previous measured attribution shows that a four-CallSite-field predicate triggered 48,138,920 semantic completions on other kinds. The correction follows the existing query dependency contract: complete framing and checked kind establish a fixed field's absence; actual property values, raw prefilters and whole-node materialization retain semantic checks. It is an explicit malformed-input behavior correction, not a claim that arbitrary corruption can be ignored. Shared `legacy-public-nodes.json` definitions now generate conservative JVM/Rust applicability functions. Annotation's dynamic keys and unknown kinds cannot prove absence through this function. Common identity and declaration properties retain their supported semantics.

Rust scan admission distinguishes whole-list membership from a value-prefilter proof. The existing posting sweep gains a framing-only entry; its original semantic entry remains intact, and its finished state still proves only that the exact posting sequence retains its kinds. Getters and declaration-property null checks use the generated applicability function. Compact raw CallSite values explicitly validate before direct reads; identity-only compact projection retains the existing request-local graphId Arc. JVM lazy endpoint getters and declaration-property null predicates use the same generated contract. Existing inventory counts already permit unused invalid string values and are unchanged.

Tests exercise a complete StringConstant frame with an invalid unused SID: fixed absent properties return null, including labeled/unlabeled/exact-ID, predicate, subscript, declaration-null and cross-graph paths; reading value/properties/whole node still fails. Malformed framing, missing targets, unsupported kinds and invalid Annotation keys remain errors. Posting sequence, aliases, partial completion and final cancellation cannot publish a false proof. Compact output preserves actual occurrence order and request-local identity sharing.

Base is `4b7b9ca7d`, whose native product closure is Attempt 095. The feedback sequence starts with focused corruption/control fixtures, then affected module suites and lint, using existing caches and required fixtures. The first generated JVM helper allocated sets per lookup; source review replaced them with static branches before acceptance. Initial JVM gates caught generated lint, test nesting and a fixture that mutated the wrong publication directory. Initial Rust gates caught a misplaced test helper, mistaken output/order expectations and a real compact graphId-sharing regression; the latter required the explicit identity-only projection branch above. All original logs are retained. No production source was changed during a running gate.

Latest PR review `7336931458` requests that final query latency be evaluated using the recorded tolerance/interval policy rather than treating every increase as failure, and that first-use and pressure CPU remain the focus. `CLAUDE.md` records the query tolerance and interval policy; the current task's independent 5% CPU/RSS constraints remain in force. After correctness, prefer two complete original real64 protocol invocations against accepted a65 over more parent micro-pairs. Reuse the historical verdict functions with explicitly declared adaptation to the current complete-HTTP-body latency boundary and two cells per arm; do not reuse old 10% resource defaults or claim that the historical six-cell runner itself was executed. No performance acceptance follows from the changes or unit tests below.

Final Rust gate 82254 exited 0: Cypher 466, Explore 173 and Storage 336 tests (975 total), zero failed/ignored; focused 21+1 checks, strict three-package Clippy, formatting and generator checks passed. The nested Storage child is recorded separately. Independent audit matched all nine root source hashes, twelve receipt logs and patch SHA-256 `06e5e063b3714d30afd9485c44a74208f07dac58f0a7400a35a70f3fd702bd4f`. Required fixture environment was enabled; individual early-return instrumentation was not added. Receipt: `/private/tmp/graphite-absent-properties-rust-gate/receipt.json`.

Final JVM gate 90192 passed 1,459 Cypher tests; the unchanged Explore module reuses 279 passing tests from gate 36961, whose helper differed only by redundant common-key branches. No skips were reported. Detekt and actual XML coverage confirm complete lines/branches for the generated applicability function and changed access methods; KoverVerify has no explicit threshold. The ordinary suite excludes the separately tasked FilteredRelationshipMemoryTest. All source/evidence hashes were independently checked against `/private/tmp/graphite-absent-properties-jvm-receipt.json`. All earlier failed gates remain retained, including the genuine Rust compact graphId-sharing defect fixed before the final gate. Native cumulative performance remains unmeasured.

The existing JVM-persisted HTTP fixture now covers 27 queries across five variants (135 case executions), including 15 new absence cases. Session 52704 passed all 173 Explore tests and strict all-target/all-feature Explore Clippy. The first gate failed because the new test expected explicit JSON null; the established Kotlin-compatible serializer omits null-valued row keys while retaining column names. Corrected expectations assert that existing wire contract, declaration-null true, empty isolated results and integrity errors for missing/malformed targets. No serializer behavior changed. Root independently verified source/log hashes in `/private/tmp/graphite-attempt096-http-gate/receipt.json`; the failed log is retained.

#### Attempt 096 cumulative two-cell results

Exact published `1cfac356db0cd527ece9cb4c7d68b94e5d973301`, tree `7624b7ccb355685e5e384a089c78e2b9a1cbad5e`, native ELF `ee2bc06077ea573e32e2bd8d5b742e3945f1c49884e11a69fce8c19858600520` built successfully in session 54805. The original trusted 5a70 driver and accepted a65 binary were retained. Two complete protocol invocations ran in predeclared C1/B1/C2/B2 order; this is not counterbalanced. Sessions 7253 and 3195 exited successfully, and all 18,396 complete responses passed raw oracle, actual 64-graph scope, source/input identity, OOM and recovery checks. Each arm/cell completed 73 first-use, 146 warmup, 1,460 pressure and 2,920 isolated requests. No failed or unfavorable cell was replaced.

The unchanged historical pure verdict functions from `9273333a7502f0ab7d77052375561c53e5128b1a` produce 73/73 p50 PASS and 73/73 tail PASS. Per-case repeated samples remain separate; no queries or cells are pooled. All cheap cases have all four isolated measurements. The first-use case verdicts are 25 FAIL, 46 PASS and two INDETERMINATE, and the first-use stage wall fails. These are process-first-use observations, not repeated-request percentiles or OS-cold measurements.

| Boundary | Pair a: baseline → candidate | Pair b: baseline → candidate | Verdict |
| --- | --- | --- | --- |
| Registry-ready wall (ms) | 25259.447 → 23611.338 (−1648.109) | 22628.216 → 23046.365 (+418.149) | Both within recorded 5% loading wall tolerance |
| Load CPU (s) | 26.00 → 24.79 (−1.21) | 23.71 → 24.05 (+0.34) | Both PASS |
| First-use observer wall (ms) | 858.015 → 6668.634 (+5810.619) | 640.135 → 6525.049 (+5884.914) | Interval FAIL |
| First-use CPU (s) | 1.53 → 25.25 (+23.72) | 1.60 → 24.84 (+23.24) | Both FAIL |
| Pressure wall (ms) | 2444.300 → 2592.841 (+148.541) | 2442.299 → 2539.882 (+97.583) | Both strict FAIL |
| Pressure CPU (s) | 8.40 → 8.88 (+0.48; +5.71%) | 8.32 → 8.70 (+0.38; +4.57%) | FAIL / PASS |
| Load / first-use / pressure RSS | Each within 5% | Each within 5% | All PASS |

CPU and RSS use explicit 5% per-pair constraints, independently by phase. The old 10% resource constants and the accepted4f loading exception are not applied. Loading wall uses the existing startup-through-registry-ready timing. Request latency ends at complete HTTP-body consumption, before client artifact writing and JSON validation; this intentionally differs from the historical validation-complete boundary. First-use/pressure wall uses the matched observer window, from before dispatch through the final body and end-observation reads, including small setup/observation overhead. First-use/pressure RSS is the successfully reset VmHWM window; load RSS is launch HWM. None is a change in resident bytes or a confidence interval.

Independent review checked the historical source hash, formula/resource mappings, exact driver source and its before/after identity/seal checks, raw first-pair quantiles and CPU-tick/RSS normalization. Review corrected two report defects before any verdict: missing isolated evidence must not hide an independently failing collision bound, and reset-window RSS must not be labeled lifetime RSS. Collection was unchanged. The initial build preflight stopped while verified task-owned idle daemons were exiting; it ran no workload and remains recorded. Disk space was reclaimed only from two completed guest run copies after every file matched retained host archives; sole evidence and input graphs were preserved.

Retain the shared-schema semantic correction with affected correctness established, but cumulative acceptance remains failed. Warm p50/p95 is no longer an optimization target. Remaining query work concerns the measured first-use cost and total pressure cost; no further measurement or optimization was launched after these results. Construction/save acceptance and current-head hosted CI remain separate. Evidence: `/private/tmp/graphite-096-native-build/`, `/private/tmp/graphite-096-a65-full-a/`, `/private/tmp/graphite-096-a65-full-b/`, and `/private/tmp/graphite-096-verdict-adapter/comparison.json`.

#### Attempt 096 complete pressure-mix attribution

A single diagnostic replay of the exact 096 ELF retained the original 73 query texts, source-defined request bodies and 300,000 ms timeout, 64-graph scope, round-major order and four persistent workers. It ran 73 first-use, 146 warmup and 1,460 pressure requests; all 1,679 complete typed responses plus recovery and permit release passed. Exact source/binary/input seals were checked before and after. Session 3815 exited 0. The Python replay client is explicitly different from the native acceptance driver; none of its timings is acceptance evidence.

The existing FIFO-acknowledged sampler ran only around the complete pressure dispatch/validation window, at 199 Hz with DWARF stacks and `cpu-clock:u`. It captured 1,690 samples, zero reported lost samples, and 8.492 seconds of weighted sample period. Diagnostic process accounting reports 8.60 user and 0.29 system CPU seconds; the sampler does not attribute kernel execution. No further workload was launched.

The dominant inlined partition-source closure holds 1,211 samples (71.66%). Exact ELF instruction grouping identifies 310 in mixed CSR bounds/slice setup, 272 in ordinary edge filtering/counting/rank work, 193 in source iteration and its original periodic cancellation, 269 in edge fixed cadence/cancellation and 75 in row fixed cadence/cancellation; 92 remain setup/unclassified. The hot region is the reused-domain `CHECK=false` path. No sample was observed in the earlier `CHECK=true` call region, which does not prove that path has zero cost. The 344 cadence samples identify actual control work, not unnecessary checks or an independently measured saving.

The baseline already performs the ordinary traversal and aggregation. This candidate-only profile cannot assign the measured 0.38–0.48 seconds of pressure CPU increase to the full closure or its cadence regions. The exact binary lacks source-line debug information; instruction grouping uses disassembly and call targets and is subject to sampling skid. Independent review checked the raw bodies, scope, lifecycle, sample counts and nonoverlapping instruction groups. No warm-loop change is justified by this evidence alone, and required cancellation or integrity checks are not relaxed.

The much larger first-use cost remains a separate design obligation. Generated applicability proves absence only after checked kind/framing; it does not replace consumed-record membership, occurrence multiplicity, actual value reads or traversed endpoints. Present-property access still validates the whole record, including sibling values and one-hop references. Narrowing that boundary requires an explicit shared dependency contract and corruption cases, not an inference from this warm profile. Concurrent frame-table builds and same-record walks remain possible in the source; pre-096 diagnostic counts must not be presented as measurements of 096.

Evidence: `/private/tmp/graphite-096-pressure-profile/{audit-summary.json,instruction-attribution.json,partition-disassembly.txt,offline-attribution-seals.json,raw.tar.gz}`. The same published 096 head has now passed JVM, Rust, Apple, JavaScript and TCK workflows; hosted benchmark correctness/OOM run 46836655283 remains in progress at this checkpoint. Neither hosted timing nor this profile closes the cumulative failures above.

#### Attempt 096 first-use contract and attribution audit

The public grouping regression at `backend/cypher/src/engine/grouped_count_tests.rs` explicitly rejects an invalid unselected `caller_name` SID while grouping only `caller_class`, including after the ordered index declines. This corrects an initial audit impression that no such public regression existed. Selected-field-only validation would change protected behavior; no production check or test expectation was weakened. Both implementation-language documents now state this boundary.

One first-use-only diagnostic reused the exact 096 binary and reviewed pressure replay helper, changing only the measured stage to the original 73 first-use queries at C4 over all 64 graphs. Session 34934 exited 0; all complete typed responses, recovery, permit release and before/after source/input seals passed. Sampling began after readiness and before the first query and ended after all 73 bodies and local validation completed; recovery remained outside it. The initial missing adjacent host-preflight identity file stopped before any workload and is retained. No warm workload or product change was included.

The capture contains 4,803 user-CPU samples, zero reported lost samples and 24.136 seconds of weighted sample period. Diagnostic process accounting is 24.23 user plus 0.53 system CPU seconds; these instrumented observations are not acceptance measurements. Largest leaf shares are clock/vDSO 24.21%, string search initialization 9.16%, `sweep_prepared` 8.52% and atomic publication 6.56%. Of 315 atomic samples, 221 reach framing publication through `checked_endpoint_kind` and 94 reach semantic publication through record reads, both under `sweep_prepared`. They do not expose the previous proof-bit state and cannot establish duplicate walks. Full semantic validation already publishes both proof bits in one atomic operation. Most clock stacks terminate at the vDSO, so their precise checkpoint callers are not yet established. Required control boundaries cannot be deleted based on their aggregate share.

Independent review verified the complete bodies, scope, exact ELF, sampling lifecycle and sample counts. Current evidence establishes expensive work, not a safe bounded implementation change. Pre-096 duplication counts are not measurements of this candidate. The owner has been asked whether to accept the separately measured first-use cost as a scoped feature tradeoff; no answer or waiver is assumed, and the existing limits remain active. Pressure cost, RSS, correctness, construction/save and final readiness would remain independent even if that narrow tradeoff were approved.

Evidence: `/private/tmp/graphite-096-firstuse-profile/{audit-summary.json,leaf-attribution.json,hot-leaf-callers.json,completed-seals.json,raw.tar.gz}`. No further workload was launched.

The recorded register and stack payload subsequently resolved the truncated clock ancestry without another measurement. All 1,169 vDSO samples retain x29/LR/SP/PC; 1,167 recover `CancelToken::integrity_checkpoint`. Disjoint branches are 635 through `checked_endpoint_kind`, 522 through `validate_traversal_reference`, and 12 other samples. Recovery follows recorded frame-pointer links, not arbitrary stack scanning; exact vDSO instructions justify PAC handling. Independent replay clamps to recorded dynamic stack size and reproduces all 14,028 recovered frames, within executable mappings and valid ELF symbol intervals. Thirteen sampled return sites were checked as actual BL instructions, including both sweep branches and the clock path with its tail jump. This identifies the callers but does not prove duplicate checks or removable work. Reproduction and per-sample evidence: `/private/tmp/graphite-096-firstuse-profile/{register-audit.py,register-attribution.json,vdso-clock-disassembly.txt}`.

A further bounded offline check recovers publication state at 312 of 315 atomic samples. Exact helper instructions show RET immediately after `LDSETL x0,x0,[x1]`, so x0 retains the old proof word. Framing callers retain their mask in x20; semantic masks are reconstructed from untouched x9/x10 and cross-checked against the retained ordinal. Of 219 framing RET samples, 213 already contain the framing bit and six newly set it. All 93 semantic RET samples already contain both validity bits. Three pre-atomic samples remain unclassified. This proves already-published state at these sampled completions, not total duplicate counts, avoidable CPU or a safe coordination design. No new workload or source change was made. Evidence: `/private/tmp/graphite-096-firstuse-profile/{atomic-publication-attribution.json,atomic-register-audit.py,atomic-helper-disassembly.txt,atomic-callers-disassembly.txt}`.

Current-product hosted verification is complete: all applicable 1cfac356 workflows passed. Independent evidence confirms seven JVM modules at 100% line coverage, 26 Windows tests and one Darwin test with no failures/errors/skips, 1,042 differential checks and 39 MCP checks. The final benchmark archive audit verifies exact 5a70/head1cf identities, ZIP hashes/CRCs, 8,838 complete native responses, all 73 cross-arm exact oracles, scope/recovery checks, full Tika/Hive/Kotlin completion and seven shutdown heap receipts within 4 GiB per arm. Isolated sample totals differ as prescribed by each arm's report-only selection threshold. Total frontend descendant CPU is unavailable due to denied cgroup creation; fork-only 500.4/643.11 seconds is not a substitute. Hosted timing remains report-only. Receipts and retained logs: `/private/tmp/graphite-096-hosted-audit/independent-receipt.json` and `/private/tmp/graphite-096-completion-review/`. No newly demonstrated semantic implementation defect emerged from the bounded P2/P7 preservation and P6 service-answer review; that does not prove full-goal completion or waive known costs/decisions.


## Attempt 097 — remove the independent DISTINCT opt-in from this delivery (2026-12-02)

This is a scope reduction, not a new performance optimization. Relative to `911a3359a`, remove only the DISTINCT-specific bounded-prefix opt-in introduced by `950c0fd21` (Attempt 070). Keep its original commit and evidence as a separate historical candidate; the recorded reduction in input work remains valid. It implements a general query optimization, not a schema requirement. The shared compact-prefix path and all correctness assertions remain in the delivery.

Later validation work made the hint affect cold ordered-index proof eligibility as well as batch size. Therefore this is not a claimed behavior-free cleanup: complete rows, probe state, cross-graph provenance, budgets, cancellation, malformed tails, consumed prefixes and rejected candidates must still pass. The 21 focused dense-prefix tests and all 466 Cypher tests passed without failures or ignored tests, followed by strict all-target Clippy. Only implementation-specific DISTINCT hint/chunk assertions changed; semantic assertions were retained. Root independently reviewed the patch. The original full gate briefly waited for another worker's Cargo lock and continued without restart. Its shell exited 1 at workspace formatting because concurrent, uncommitted Explore tests were not yet formatted; the original failure is retained. The unchanged Cypher sources passed their package formatting check.

No performance workload was run for this candidate. The previous 096 p50/p95, CPU and RSS results do not establish performance acceptance after removing the hint. A later cumulative real multi-graph comparison must account for this change; no single-graph timing is used. No new PR is created. Evidence: `/private/tmp/graphite-scope070-gate/`.

### Cumulative verification after scope reduction and checked metadata fixes

On 2026-12-02, exact `904499906a7a8e68d84ead43ad533dac9097751b` (ELF `1ab6eb850f0a2c4668b1c0736d96f8c54778f31d310db61827038ce0d966f412`) completed the unchanged two-pair real64 protocol against accepted a65. This is verification of the cumulative candidate, not a new optimization attempt. No favorable rerun, threshold change or single-graph measurement was used. Build session57725 and measurement sessions36631/46646 exited0. All18,396 complete responses passed scope, exact oracle, identity, OOM and recovery checks; every cell supplied73 first-use,146 warmup,1460 pressure and2920 isolated samples.

All73 warm p50 and73 tail verdicts pass with complete isolated evidence. Load CPU/wall, pressure CPU and all phase RSS pass their recorded constraints. First-use CPU remains1.60→21.43s and1.56→22.29s; first-use observer wall788.147→5588.526ms and650.413→5752.852ms fails. Pressure CPU is8.40→8.58s(+0.18s;+2.14%) and8.18→8.58s(+0.40s;+4.89%); observer wall2484.872→2467.541ms(−17.331ms) and2364.361→2465.105ms(+100.744ms), giving PASS/strict FAIL. First-use per-case verdicts58PASS/15FAIL. No mechanism-specific improvement is attributed from these cumulative measurements.

Retain the scope reduction and correctness fixes; cumulative acceptance remains incomplete. Do not expand warm-query optimization when all required warm quantile verdicts pass. First-use cost and independent construction/save remain separate obligations. Complete table and boundaries are in [current acceptance](universal-schema-acceptance.md#current-cumulative-native-comparison). Evidence: `/private/tmp/graphite-current-a65-full-{a,b}/` and `/private/tmp/graphite-current-verdict-adapter/`. A missing adjacent host identity file caused a prelaunch failure, retained separately; it did not start a measurement. Verified raw guest duplicates were reclaimed only after complete archive/file hash equality.

## Attempt 098 — coordinate the initial non-emitting cold scan prefix (2026-12-02)

The isolated first-four diagnostic on product `4d428e95b` establishes same-table duplicate work: 42,586,176 framing walks included 28,199,991 already-published completions, and 19,109,344 semantic walks included 14,057,430 already-published completions (all CallSite). Only six of 70 directory builds were discarded; no background C4 build started. All four complete responses over64 real graphs, recovery, permit release and3,557 input seals passed. Instrumentation changes scheduling; these are work counts, not avoidable CPU or a performance improvement. Evidence: `/private/tmp/graphite-cold-count-preparation/`.

**Hypothesis and boundary.** The candidate coordinates only the initial non-emitting prefix of a registered generation's full-kind, no-column CallSite fallback with no work budget. It releases its guard permanently before `emit`, including ordinary predicate evaluation and nested query execution. Waiters retain their own prepared streams, cancellation/deadline checks and original work/error order. Only successful source exhaustion after the existing final checkpoint sets a scheduling-completion hint. This hint grants no authority to skip a record or integrity check. Failed, cancelled and partial scans leave scheduling retryable; other scans use their existing path. The owner is the existing exact-`Arc<Graph>` generation owner, not a service-name cache.

**Feedback and acceptance.** First run deterministic ownership, successful-waiter, cancellation, failure, prefix and reentry checks, then complete affected Cypher/Explore suites and strict four-package Clippy with the existing required fixtures. Product sources remain frozen during the gate. After correctness passes, compare complete real multi-graph results and the same original first-use workload; any final acceptance still requires the original full real64 protocol against accepted a65, with independent loading, query, CPU and RSS conclusions. No single-graph performance measurement, lowered integrity requirement or unrelated warm-query optimization is included.

**Current disposition.** Five focused tests, all480 Cypher and197 Explore unit tests, integration/doc suites, strict four-package Clippy and formatting passed. Independent review matched allthree frozen source hashes and four retained logs in `/private/tmp/graphite-cold-prefix-gate/receipt.json`; original sessions21244/61340 exited0. No performance result or keep-as-recovery decision exists yet. A source-confirmed scheduling risk needs a cold mixed real64 check: eligible positive LIMIT200 queries can wait behind a large zero-match prefix; the10ms interval polls cancellation but does not cap total waiting. Use existing zero/targeted/dense queries to examine that risk before acceptance. The JVM offset-cursor idea is a separate unimplemented alternative and is not part of this candidate.

**Mixed-cold result.** Exact parent `4d428e95b` → candidate `7e0bdc160`, one predeclared C4 batch of existing cases 0/10/20/22, each selecting all 64 real graphs, completed with all eight full oracle responses, identity/input seals, recovery and permit release passing (original session 22355 exit 0). Zero/targeted latency fell 3,380.258 → 2,703.492 ms and 3,380.340 → 2,714.448 ms; dense four-property/name-pair latency rose 16.966 → 43.752 ms (+26.786) and 15.190 → 41.642 ms (+26.452). Batch server CPU fell 7.33 → 4.22 s (−3.11); lifetime peak RSS fell 5,266,653,184 → 5,192,507,392 bytes. This is a mixed intermediate result, not p50/p95, phase-RSS or cumulative acceptance. Both scheduler captures lost events (two/five chunks; candidate reports 10.11% sample loss); lifecycle success is not lossless evidence. A sleeping thread in `cold_scan_guard` → `RawMutex::lock_slow` → futex proves actual gate waiting, but cannot identify the waiting query, leader or exact duration. Neither missing stacks nor this request-unattributed stack resolves the scheduling risk. Retain the unpublished candidate for tradeoff evaluation, with no acceptance or causal attribution claim and no favorable rerun. Evidence: `/private/tmp/graphite-cold-mixed-preparation/pair-audit.json` and both original captures/responses. The first archive extraction rejected runtime FIFOs; original archives were retained and only regular files/directories extracted, without restarting the workload.

**Uninstrumented repeatability screen.** The fixed parent→candidate→candidate→parent sequence completed (session46962 exit0), with the same four all64/C4 queries and exact binaries, removing only perf capture. Independent audit verified all16 full oracle bodies, source/input seals, CPU/PID accounting, recovery and permits. Dense four-property latency rose31.443→46.412ms (+14.969) and12.365→69.806ms (+57.441); dense name-pair rose29.993→45.558ms (+15.566) and12.042→64.567ms (+52.526). BatchCPU fell8.08→4.93s (−3.15) and7.76→4.74s (−3.02). Retain the intermediate candidate/evidence; repeated mixed observations leave scheduling risk open and do not justify full acceptance. Unmatched host activity limits causal attribution. Unix-clock phase elapsed for parent1 is unreliable relative to enclosed monotonic requests and is excluded from elapsed conclusions; no request sample is corrected or replaced. No p50/p95 claim or favorable retry. Evidence: `/private/tmp/graphite-cold-mixed-uninstrumented/`.

## Attempt 099 — sequential JVM offsets during prefix construction (2026-12-02)

**Hypothesis.** The retained real64 JFR attribution identified 2,212 execution samples in forward prefix reconstruction, dominated by random Elias–Fano selection. An isolated candidate based on `f83d73dab` used a private BVGraph subclass and temporary sequential offsets cursor, preserving the degree decoder, forward authority, zero-node behavior and `finally` restoration. Cached `.obl` paths retained the old loader. No new decoder, cache or public API was proposed.

**Correctness result and disposition.** Rejected before performance measurement. Original session 88113 failed project configuration because the publishing plugin does not recognize a linked-worktree Git layout; a normal isolated checkout resolved that setup issue. Session 4313 compiled production code and passed Detekt but failed a test generic-type compilation; the corrected focused run 30950 executed 13 tests with 10 failures and no skips. Every failure was the dependency's runtime-class versus persisted `graphclass` check: the subclass cannot load ordinary BVGraph artifacts. Six existing ForwardAuthority tests and four new cursor tests failed; the three passing tests bypassed subclass loading. The design review's load-equivalence assumption was false. Do not work around it by rewriting inputs, reflection or a copied loader. No full suite or performance run, no latency/CPU/RSS benefit, and no rejected product code retained in the PR. Original logs, patch and source evidence: `/private/tmp/graphite-offset-cursor-gate/`; isolated source: `/private/tmp/graphite-offset-cursor-checkout/`. The real64 construction regression remains unresolved.

## Attempt 100 — ordinary-loader JVM offset cursor (2026-12-02)

**Hypothesis.** The same real64 profile motivating Attempt 099 identifies repeated Elias–Fano selection during cumulative-degree reconstruction. Keep the ordinary `BVGraph.load` class and its persisted `graphclass` check; use a small same-package Java adapter for one complete prefix operation. While the loader exclusively owns the graph, exact fresh Elias–Fano offsets use a temporary sequential cursor. Unknown implementations and any `.obl` cache retain ordinary offset access; zero-node graphs do not access offsets. The existing degree decoder, forward authority, overflow check and lazy successor errors remain unchanged, with the original offsets restored in `finally`. No reflection, new decoder, retained cache or input rewrite.

**Verification and scope.** Base `5364e08909d3ebf9056fc9ef48759be053b838f5`; candidate is this commit. A separate javac/runtime smoke passed on ordinary saved BVGraph data, including success/failure restoration and inherited copy. Its first missing-Guava classpath failure is preserved. Current dependency packaging is unsealed/unsigned classpath use; future JPMS, classloader or dependency changes require reevaluation. The bridge is internal despite public JVM visibility. Twelve focused tests passed. The final webgraph test suite and Detekt passed: 624 reported tests, 615 executed, zero failures/errors and nine platform/environment skips (five Windows identity, two live-mount, one Linux cache-destination and one Linux-only Unix-view case). Product source hashes matched before/after the gate. Source review found no material correctness blocker. Evidence: `/private/tmp/graphite-package-offset-smoke/` and `/private/tmp/graphite-offset-adapter-gate/`.

**Decision.** Retain as an isolated candidate for representative measurement; local correctness passed, with the nine skipped platform/environment cases explicitly outside this run’s executed coverage. No performance run or latency, end-to-end, CPU or RSS benefit is established. The intended performance fixture remains the original representative 64-shard real64 build/save/mapped-readback protocol with accepted a65, matching 4 GiB G1 and original boundaries. Whole-JAR/synthetic checks are correctness only. Query p50/p95, stability and resource acceptance remain separate; construction recovery remains unresolved.

**First cumulative measurement.** Exact `9600a7fee` completed the original trusted5a70 a65 → candidate pair, observer63257 exit0, without restart or replacement. All original correctness/OOM checks, 64 distinct matching shards and 15 successful4GiB heap receipts per arm passed independent audit. Real64 wall246,991.145→314,001.441ms (+67,010.296; +27.13%), descendantCPU317.628→405.735s (+88.107; +27.74%), peakprocessRSS4,238,479,360→4,324,765,696B (+86,286,336; +2.04%). CPU remains over5%; the observed RSS is within5%, not a general recovery proof. The earlier904 run is historical, not a matched parent-relative benefit measurement. Host background activity differed during the arms (79snapshots retained), so no isolated scheduling or numerical adjustment is claimed. One single-shot pair has no uncertainty estimate. Retain this as an unaccepted intermediate candidate; no favorable rerun or new optimization is justified solely by these results. All59compact artifact hashes and31consumed identities verified; evidence `/private/tmp/graphite-offset-9600a7fe-run/`. Eight old generated Cargo build directories and regenerable apt caches were cleared before packaging, with finalELF hashes retained; no graph/evidence deletion or disk-limit relaxation occurred.

**Direct parent observation.** One predeclared uninstrumented exact904 → exact9600 real64-only pair completed, original observer30461 exit0. Both fact-producing jars reused the trusted benchmark, unchanged usable-save/mapped-verification boundaries,4GiB/G1 and dedicated descendantCPU/process-peakRSS accounting; existing whole-JAR correctness was not rerun. Wall333,459.760474→310,654.968474ms (−22,804.792), CPU398.953306→387.586718s (−11.366588), RSS5,125,750,784→4,995,158,016B (−130,592,768). Independent audit passed exact artifacts,64 matching provenance records except graph paths,64 producer markers and6 successful4GiB heap receipts per arm, OOM/PID/resource checks. Retain the favorable observations as intermediate evidence; **causal attribution is INCONCLUSIVE** under the frozen protocol. Parent overlapped Homebrew z3 unpack/compiler activity13:58:58–13:59:41UTC; candidate overlapped softwareupdated97.5% sampled processCPU at14:05:56UTC and system_installd330.1% at14:06:17UTC. These lifetime-averaged process snapshots cannot quantify an adjustment or guarantee interval coverage. No correction factor, sample exclusion or favorable retry is authorized. This does not establish isolated adapter benefit or accepted-baseline recovery: prior a65 wall/CPU failure remains, query p50/p95 and loading are unmeasured here, and candidate remains intermediate/unaccepted. Evidence: `/private/tmp/graphite-direct-904-9600-plan/independent-audit.json` and retained activity snapshots.

## Attempt 101 — defer cold coordination until the existing first batch is consumed (2026-12-02)

**Problem and hypothesis.** Attempt 098's uninstrumented two-order screen again observed lower batch CPU but slower dense positive queries. Its gate is acquired before any prefix work, so a short query can wait behind a long non-emitting scan. Relative to `3d6a54c94`, defer the same gate until an eligible no-prefilter CallSite stream consumes its existing first batch (65,536 occurrences) and needs another batch, provided no result callback has been entered. First emission permanently disables acquisition and releases any held guard before evaluation/reentry. Existing traversal, checked reads, work ticks, errors and cancellation remain in place. No new lock, cache, batch size, work budget or waiting timeout is introduced. Short exhausted sources do not publish a scheduling hint because they never acquired the gate.

**Feedback and scope.** Seven focused tests pass, including a held-gate short result with an unread malformed tail, actual contention after the existing boundary, cancellation/retry, acquired-guard reentry, required-tail failures and graph-generation isolation. The first focused run also passed, but review found the old small isolation fixture could no longer reach acquisition; the revised 65,537-call fixtures restore that coverage. Both runs and source hashes are retained in `/private/tmp/graphite-deferred-cold-gate/`. Original full-gate session 30752 exited successfully: 482 Cypher and 197 Explore unit tests, 62 integration tests, the two zero-test doc suites, strict four-package Clippy and formatting passed with no failures or ignored tests. Independent audit matched the three source hashes before/after/current and retained the existing eight fixture bindings and four requirement flags. No performance run or benefit is claimed.

The candidate duplicates the existing first batch across concurrent cold scans, so CPU savings may shrink. Its boundary condition also adds a per-row branch on eligible warm scans until emission or the deferred acquisition check; completed scheduling hints do not universally bypass that branch. Existing warm-query measurements therefore cannot establish this candidate's performance. Retain the previous experiment and observations; evaluate this candidate with the existing representative real64 workload, complete responses, controls and separate query/CPU/RSS boundaries before accepting it. No single-graph performance or relaxed constraint applies.

**Two-order screen and disposition.** Exact802 completed the unchanged uninstrumented4d→802 /802→4d real64 screen, original31954 exit0; independent audit passed all16 full responses, identities/seals, CPU/PID accounting, recovery and permits. Pair1 zero/targeted changed−176.542/−175.157ms, dense20.931→18.660ms(−2.271) and22.362→18.367ms(−3.995), CPU9.14→7.89s(−1.25), lifetimeRSS5,246,455,808→5,262,295,040B. Pair2 zero/targeted changed+587.233/+589.540ms, dense13.746→23.609ms(+9.863) and13.180→20.665ms(+7.485), CPU7.56→9.33s(+1.77), lifetimeRSS5,264,498,688→5,257,666,560B. Conflicting directions leave benefit inconclusive; preserve candidate/evidence as intermediate work, with no full acceptance or favorable retry. Unmatched host activity limits attribution; unreliable Unix-clock phase elapsed is excluded, unchanged monotonic request times retained. No cross-run7e0 subtraction. Inventory diagnosis:28/64graphs have≤65,536CallSites; initial batches cover3,983,916/5,051,914 occurrences(78.86%) before coordination. This explains the boundary's limited coverage, not measured CPU attribution. Evidence `/private/tmp/graphite-deferred-cold-screen/`, including `batch-coverage.json`.

## Attempt 102 — reuse the bounded raw-ID prefix before coordination (2026-12-02)

**Problem and scope.** Attempt 101 leaves78.86% of the representative CallSite occurrences in uncoordinated first batches. Relative to `4a9a6277e`, use the existing256-entry adaptive prefix only when `small_prefix && indexed.is_none() && sp.no_prefilter`. This refill copies ordered IDs; required record validation remains at selected-occurrence consumption in the merged sweep. Indexed/filtering paths retain their existing proof rules. No new size constant, lock, cache, timeout or work budget is introduced. Existing small-prefix eligibility excludes absent/unsupported bounds, relaxed plans and direct/inherited work budgets.

The existing deferred gate can now acquire before the second batch after256 eligible occurrences, provided no result callback has occurred. Refill cancellation checks happen earlier/more often; required error/control precedence remains, without claiming identical callback counts or race timing. Tests exercise256/257 and subsequent512-entry refill, actual contention/cancellation/retry, acquired-guard reentry, generation isolation and malformed selected/unread tails. No proof or checked read is skipped.

**Correctness and disposition.** Original focused17318 passed7coordination+21dense-prefix tests. Full88338 exited0:482Cypher+197Explore unit tests and62integration tests passed, both zero-test doc suites completed, strict four-package Clippy and formatting passed. Before/after source hashes matched; no failures or ignored tests were reported. Evidence `/private/tmp/graphite-small-prefix-gate/`. Neither previous7e0 gains nor802 mixed results establish this candidate's CPU, latency or RSS. Use the existing two-order all64/C4 screen before deciding on the unchanged original fullreal64 acceptance; preserve all observations and existing resource limits.

**Bounded screen and next gate.** Exacta0a completed original41627 exit0, fixedPCCP against4d with the unchanged four all64/C4 queries. Independent audit passed16full oracle bodies, identities/seals, CPU/PID, recovery and permits. Pair1 zero/targeted decreased2163.536/2174.852ms, dense22.656→13.434ms(−9.222) and24.546→13.216ms(−11.331), CPU12.63→4.83s(−7.80), lifetimeRSS5,270,286,336→5,203,468,288B. Pair2 zero/targeted decreased764.110/754.893ms, dense19.046→21.453ms(+2.407) and16.950→20.118ms(+3.168), CPU8.79→5.36s(−3.43), lifetimeRSS5,240,709,120→5,201,915,904B. Retain for unchanged original fulla65 acceptance; do not invent an every-observation-improves gate or claim recovery. Large dense-delay pattern did not recur here; small increases, unmatched host activity and inherited unreliable Unixphaseelapsed remain explicit. Request times are monotonic; no crossrunsubtraction/retry/p50claim. Owner explicitly rejected first-use cost waiver and requires continued reduction within existing limits. Evidence `/private/tmp/graphite-small-prefix-screen/`.

**Full accepted-baseline validation.** Exacta0a completed originala65 two-pair real64 acceptance (sessions28773/80411, seals13844/38760 all exit0), with18,396 full responses/identities/64scopes/OOM/recovery passing independent audit. Actual order isbaseline→candidate twice; C/B denotecontrol/branch, notcandidate/baseline. All73warm p50/tail verdicts pass originalformulas, but firstuse58PASS/15FAIL and stageFAIL remain. FirstCPU1.84→11.49s(+9.65),1.61→11.03s(+9.42); firstwall752.951→4322.880ms(+3569.929),650.013→4208.521ms(+3558.508). PressureCPU8.16→8.44s(+3.43%,PASS),8.02→8.55s(+6.61%,FAIL). Pressurewall2424.923→2436.451ms and2368.793→2475.159ms; originalzero-tolerance intervalFAIL, distinctfrombothstrictpairfailures. LoadingCPU/wall andallsixRSScomparisonsPASS. Zero-wide warm p50 stillgrows0.232→28.046ms/0.241→34.604ms andp952.520→40.502ms/2.718→46.683ms despiteformalPASS; retainabsoluteeffects for diagnosis. No acceptance, firstusewaiver, formulachange or favorable rerun. Hostactivity retained. Corrected a stale comparatorcandidate label only, preserving originaloutputs and provingnumericidentity. Evidence `/private/tmp/graphite-finite-native-acceptance/bound/a0a55608/`. Retain verified intermediate work; unresolvedcosts require further diagnosis.


**Warm plan hypothesis check (no product change).** Isolated `debbf17e0` adds observation only to exact a0a preparation decisions. Original session 90450 completed 73 first-use, 146 warmup and four identical case-0 requests at C4 across all 64 graphs. Independent audit verified all 223 complete oracle bodies, controls, identities and input seals. Target stderr boundaries contain exactly 256 events, four per graph: scalar proof already present, all four ordered indexes eligible, exact `Nodes(0)` and `no_prefilter=false`. Missing CallSite certification/raw admission is therefore rejected as the explanation of this observed warm case; no proof-publication or replanning optimization followed. Other tag streams, including generic Annotation handling, and planning work remain in the source, but their runtime work/cost was not measured. Instrumentation changes scheduling; this is not full-pressure reproduction or performance evidence. The unread-record error contract question remains pending with the owner; existing limits and production checks remain unchanged. Evidence: `/private/tmp/graphite-pressure-plan-results/independent-audit.json` and `conclusion.md`.


**Post-integration first-use attribution (diagnostic only, 2026-12-03).** Original session 46515 completed one fixed a65 → `1018dfb8d` pair, with 73 first-use requests per arm at C4, each spanning all 64 retained real graphs. All 146 complete typed responses, identities/input seals, profiler boundaries, recovery and permit release passed independent audit. This measures current reader/query behavior on retained producer outputs; it does not validate current producer build/save. Instrumented process CPU was 1.33 user + 0.13 system = 1.46s versus 10.80 + 0.40 = 11.20s (+9.74s). No acceptance, waiver, retry or additional workload follows from this observation.

Perf retained 245/2,124 user-CPU samples with weighted periods 1.2312/10.6734s and no reported lost events. Unknown leaves were 26/207 vDSO samples without a recovered Graphite caller; kernel CPU is unsampled. Candidate string-search leaves represent 2.5578 weighted sample seconds, including 1.9548s whose nearest Graphite caller is `sweep_field_sets`. All 283 `StrSearcher::new` samples (1.4221s) have that caller. Direct `sweep_prepared` leaves represent 1.6533s; their mixed work is not all attributable to validation. These sampled periods are not exact function timings; sparse baseline sampling and fixed-order instrumentation limit attribution.

One bounded next hypothesis is to share identical pure text-test results per dictionary string in the existing field-set loop, using the already defined operator/transform/literal equivalence. Preserve first evaluation order, dictionary and record reads, all integrity/control checks, per-property results and existing untouched-record semantics. No improvement is established yet. Evidence: `/private/tmp/graphite-1018-firstuse-profile-recipe/{completion-receipt.json,root-response-audit.json,sample-attribution.json,CONCLUSION.md}`. The original full acceptance failures remain unchanged.


## Attempt 103 — reuse equivalent dictionary predicate results within one string (2026-12-03)

**Status:** retained intermediate candidate after correctness and the fixed incremental screen; full acceptance remains unresolved. Exact parent: `9e05b0af3d09f2bbbfd3f8cc2a006250d96c9fbb`.

**Measured motivation.** The exact1018 paired first-use diagnostic attributes every sampled `StrSearcher::new` leaf to `sweep_field_sets`. That loop already reads and lowercases a dictionary string once, but repeats the same literal test for different CallSite properties. The completed diagnostic and uncertainty are retained above; sampled costs are not a forecast of recovery.

**Hypothesis and scope.** Share only the pure predicate boolean for the current dictionary string across equivalent property leaves. Derive local slots using existing `same_test` semantics, because production plans assign test IDs but synthetic callers may leave every ID zero. Allocate worker-local result slots only when a test repeats; reset them for every string. Evaluate lazily at the original first encounter, retain property OR short circuit, all dictionary reads, normalization, ordered seeks, polling, bitset insertion and parallel result collection. No cross-string/graph/generation cache, proof publication, coordination or query semantics changes.

**Verification plan.** Focused correctness controls cover unnumbered predicates, shared versus distinct operator/transform/literal/regex tests, Unicode and empty literals, both ordered and unordered dictionary sweeps. Existing corruption/cancellation tests remain unchanged. Independent source review precedes broader correctness gates; representative multi-graph comparison is required before claiming a benefit. First-use CPU and all existing acceptance limits remain unchanged.

**Initial correctness feedback.** Independent source review found no concrete semantic blocker. Focused original session90238 passed both new tests (2 executed, 489 filtered) after35.54s compilation; these tiny fixtures are correctness controls only, not performance evidence. The isolated9e checkout carried the exact staged scan.rs overlay, whose before/after hash matched. Evidence: `/private/tmp/graphite-attempt103-correctness/`. Broader correctness and representative performance validation remain pending.

**Pre-commit correction.** Root/reviewer found the initial local linear search added quadratic preparation for valid wide flat predicates before the next existing poll. Replace it with a borrowed-key HashMap keyed by `(shape, operator, transform, test_text)`; `same_test` uses the same private key. Entry insertion assigns slots in existing first-seen property order, never map iteration. No string copies, new limit or polling change. Original90238 evidence is retained for the initial implementation only; the revised focused/full correctness and lint gates are pending. No performance run has occurred.


**Revised correctness and fixed screen.** Exact `530b1abea` passed original19679: two focused tests, all776 affected Cypher/Explore tests with no failures/ignored/filtered tests, and strict six-package/all-target/all-feature Clippy. Source identity remained fixed. The native release build passed original56431; the earlier host-preflight refusal during the known correctness compilation is preserved, with no guest compilation or measurement in that refused invocation.

Original51758 completed the unchanged parent→candidate→candidate→parent screen using exact1018 and530 native artifacts, four original queries at C4 over all64 retained real graphs. Independent audit passed all16 complete typed bodies, artifact/input seals, CPU/PID accounting, recovery and permits. Pair1 CPU4.88→4.49s (−0.39); lifetimeRSS5,194,428,416→5,189,386,240B. Pair2 CPU4.76→4.61s (−0.15); lifetimeRSS5,167,955,968→5,206,339,584B. In zero/targeted/dense-four-property/dense-name-pair order, pair1 request milliseconds were [2901.769,2912.034,16.473,15.104]→[2862.292,2852.327,12.059,12.038]; pair2 [2875.772,2886.408,14.612,13.893]→[2878.633,2889.236,16.871,13.991].

**Disposition.** Retain as intermediate work: both CPU observations are lower, while latency results are mixed. All23 activity snapshots remain, including candidate-arm mediaanalysisd activity; sparse lifetime-averaged ps CPU does not establish interval interference, quiet periods or a causal correction. No favorable rerun, p50/p95 claim, statistical-certainty claim, or accepted-a65 recovery follows. Unix phase elapsed remains raw metadata only; request timings are monotonic, RSS is lifetime high-water. Full first-use, pressure and construction acceptance remain unresolved under the unchanged limits. Evidence: `/private/tmp/graphite-attempt103-final-correctness/receipt.json`, `/private/tmp/graphite-attempt103-native-build/completion-receipt.json`, and `/private/tmp/graphite-attempt103-screen/{RESULTS.md,independent-audit.json}`.

### Attempt104 — reuse substring needle preparation within the dictionary sweep

**Hypothesis and scope.** Attempt103 shares an equivalent predicate result across properties for the current dictionary string, but the next string still rebuilds `str::contains`' needle searcher. The retained1018 profile attributes283 samples/1.4221 weighted sample seconds to `StrSearcher::new`, all under `sweep_field_sets`; this is historical sampled attribution, not a post103 cost or a forecast of savings. Prepare borrowed `memchr::memmem::Finder` values once per Contains leaf in the existing linear sweep and share them across its Rayon chunks. Other operators keep the original matcher. Existing103 reuse, first-evaluation order, dictionary reads/lowercasing, output insertion, validation, cancellation and budget paths remain unchanged. This adds a direct Cypher dependency on the already locked memchr2.8.3; it adds no graph cache, absence proof, index or public API.

**Correctness and feedback plan.** Expand the existing per-property oracle against unchanged standard string predicates for empty needles, embedded NUL, non-ASCII text, Unicode lowercase expansion, repetitive/long needles, ordered/unordered paths, and a single-property case without shared-result slots. Preserve all existing corruption and control tests. The focused compile/test precedes affected Cypher/Explore suites and strict lint using the existing required fixtures and shared build cache. Estimated critical path2–4minutes after focused20–45second feedback; no performance run is authorized by this record. Actual terminal evidence follows below. No benefit or regression recovery is established; the5% resource constraint and accepted-baseline obligations are unchanged.

**Correctness result.** Independent source review passed the bounded implementation, including the unshared single-property path. Initial focused33883 passed two tests and is retained for its initial test matrix. Final original59274 passed both focused tests, all776 affected Cypher/Explore suite tests (no failures, ignored or filtered tests in the full gate), and strict six-package/all-target/all-feature Clippy with unchanged required-fixture bindings. The full gate compiled in2m06s; its Cypher library tests took93.26s, so compilation dominated the short-feedback estimate. Exact before/after source hashes matched. Afterwards only three newly added expressions were line-wrapped; Rustfmt1.100.1 with the workspace's2021 edition and child-module traversal disabled produced byte-identical canonical output before/after. The initial mistakenly2024 formatting check and inherited formatting differences remain recorded, with no broad formatting changes. Evidence: `/private/tmp/graphite-attempt104-correctness/{receipt.json,format-equivalence.json,focused-final.log,full.log,clippy.log}`. No performance measurement has run; benefit and acceptance remain unestablished.


**Fixed multi-graph screen and disposition.** Exact `6725ebb19` built in original58604 (50.38s), then original65976 completed the one fixed parent→candidate→candidate→parent screen against retained103 (`530b1abea`), with four requests at C4, each selecting all64 real graphs. Independent audit verified all16 complete typed oracle bodies, exact artifacts,3557 before/after input-seal receipts, stable-PID CPU accounting, recovery and permit release. Pair1 CPU4.36→4.57s (+0.21), lifetimeRSS5,191,995,392→5,186,609,152B; pair2 CPU4.58→5.78s (+1.20), lifetimeRSS5,179,101,184→5,245,575,168B. In zero/targeted/dense-four-property/dense-name-pair order, request milliseconds were pair1 [2791.112,2780.872,11.358,11.188]→[2842.802,2853.168,14.636,14.551] and pair2 [2884.719,2874.313,11.951,14.016]→[3155.110,3144.316,10.687,10.445]. Both CPU observations and both broad-query observations worsened; mixed small dense-query/RSS observations do not demonstrate the intended benefit.

All23 host snapshots remain, including candidate2 mediaanalysisd52.5–92.2% ps CPU and other background activity across the sequence. These intermittent, lifetime-averaged observations prevent a quiet-environment or causal attribution claim; no metric is corrected and no favorable rerun is selected. Revert the three production/dependency files, including the candidate's expanded test matrix, exactly to `26492661d`, retaining103 and all104 commits, source/test evidence and failed optimization results. No repeated full suite is needed for this exact return to the already-tested source. This is no demonstrated intended benefit, not proof of a causal slowdown. Request timings are monotonic; Unix phase elapsed is not used. LifetimeRSS, one request per case/arm and this incremental comparison do not establish p50/p95 or accepted-baseline recovery. Evidence: `/private/tmp/graphite-attempt104-screen/{screen-audit.json,independent-audit.json,background-activity.jsonl,terminal-receipt.json}`. Existing first-use, pressure and construction failures and the5% limits remain unchanged.


**Next diagnostic after the correctness fix.** The planned count-only attribution was deferred for the format-4 older-reader defect, then resumed on product `2d2b9df6b` with isolated diagnostic `5d0e2b57`. Original build60692 passed both TLS helper tests; original replay12530 ran the unchanged73 first-use queries once at C4, each over all64 real graphs. Independent audit verified all73 complete typed bodies,74 completed query scopes including recovery, controls,3,557 input seals and717 exported files. This is a diagnostic following104, not another optimization attempt or a favorable rerun of104.

Scoped duplicate completions were3,833/14,390,018 framing walks (0.0266%) and1,616/5,054,111 semantic walks (0.0320%); all semantic duplicates were CallSites. Four absent-string broad query texts accounted for5,053,530 CallSite semantic walks; identical cases0/7 remain grouped rather than assigning ambiguous records. Framing mainly covered LocalVariable10,074,227, Parameter1,474,164 andReturn1,452,378. There were67 directory builds,3 discarded publications and zero binary ordinal searches. These counts do not support repeated full validation or binary search as the dominant problem. Dense ordinal resolutions205,797,119 and directory-cache hits173,825,085 identify frequent access, not its CPU cost. Together with the historical1018 checked-read profile, they motivate examining repeated resolution within one selected Column/CallSite occurrence, preserving first validation, published-proof versus temporary-recovery distinctions and all callbacks.

Counts cover the executing query thread and two captured scan-preparation paths, not unrelated Rayon tasks or the full string sweep. No background C4 scope starts were observed; the production warm worker remained enabled. Instrumentation can perturb duplicate frequency; frame lengths are not bytes actually read and callback counts include recursive parent calls. No timing benefit, p50/p95, CPU recovery or performance acceptance follows. No production optimization was included. Evidence and full case/type breakdown: `/private/tmp/graphite-validation-count-format4/{FINDINGS.md,case-counts.json,replay-audit.json,independent-terminal-audit.json}`. Existing failures and resource limits remain unchanged.


**Current uninstrumented attribution after the count diagnostic (no optimization attempt).** The subsequent uninstrumented current-product profile completed once on the same `2d2b9df6b` source (original session 5992), retaining all 73 complete typed oracle responses across all 64 graphs at C4, recovery, permits and 3,557 input seals. Independent audit passed. Its initial disk preflight failed before any workload; preserved receipts record removal of only 683 regenerable Cargo metadata files, reclaiming 662,032,384 bytes, followed by the unchanged successful preflight. No graph, source, evidence or sealed binary was deleted. The capture contains 1,862 user-CPU samples, 9.356783 period-weighted seconds and no recorded loss; the matching process interval is 9.43 user + 0.45 system seconds. Disjoint visible-leaf groups include checked membership/frame work 2.356784s, direct/inlined `sweep_prepared` work 1.623115s, clock/vDSO 1.170854s and string-search primitives 1.040201s. Inclusive traversal validation 1.160804s and endpoint checking 1.175879s overlap other groups and cannot be added; 1.030151s of vDSO samples lack a visible Graphite caller. Neither inlined sweep work nor unresolved clocks are attributed wholesale to validation or cancellation. The next scoped hypothesis is internal to the checked reader: carry an already resolved physical frame into required validation and consumption, instead of resolving its offset, directory and ordinal again. Preserve recovery, framing versus semantic obligations and every control callback; add no persistent cache or public proof token. The profile does not establish the redundant frequency or possible savings of that path. No implementation, historical CPU comparison, p50/p95 or performance-acceptance claim follows. Evidence: `/private/tmp/graphite-format4-firstuse-profile/{FINDINGS.md,sample-attribution.json,caller-attribution.json,independent-terminal-audit.json,cache-cleanup-receipt.json}`.

## Attempt 105 — reuse a resolved frame attempt inside traversal validation (2026-12-03)

**Hypothesis and scope.** Parent `60590c2903b46286a2e184ebd4cd5866d5f6e001` contains the format-4 product profiled above. A successful traversal offset/ordinal resolution with a proof miss previously discarded that resolution before entering the cold reader. Reuse that same immutable attempt and ordinal within this call; preserve the later domain/semantic proof recheck, second fixed callback, all validation/publication/cold-exit checks and terminal data-error precedence. Extract the existing recovery tail unchanged. A recovered temporary table resolves its own ordinal and keeps its own proofs; failed initial resolution and absent-slot fallbacks remain unchanged. No scan, public API, cache, lock or decoding changes. This does not remove the second call in `sweep_prepared` or skip any first walk.

The current profile resolves traversal and endpoint-checking CPU, and the count diagnostic identifies resolved proof misses, but neither quantifies this redundant subset's cost. Overlapping inclusive samples are not a savings forecast. The hypothesis is a bounded reduction of repeated resolution, not demonstrated performance recovery. Attempt103 remains retained; Attempt104 remains reverted.

**Feedback and correctness.** Reuse the existing cached Rust checkout/target and required real fixture bindings; estimate focused feedback at1–3minutes, then affected Storage/Cypher/Explore plus strict six-package lint at3–6minutes. Compare backend/schema/manifest hashes against the integration source before/after the gate. Original focused94252 passed77 checked-node tests, zero failures/ignored. Two new tests exercise semantic/framing cold and warm callback traces, alias reads, publication between the first probe and later check, missing-start/wrong-end recovery, repeated independent generations and temporary-table reads, and cancellation at every observed recovery callback. Independent source review passed before the broad gate. Original affected gate60215 completed successfully: 1171 distinct tests passed, zero failures/ignored/filtered; all three doc-test targets completed and strict six-package Clippy passed. The nested one-test storage child result is not counted twice. Before/after frozen source hashes matched. Evidence is `/private/tmp/graphite-attempt105-gate/`.

**Performance and disposition.** No candidate latency, CPU or RSS measurement has run. The existing representative real64/C4 workload, complete response consumption and unchanged resource limits remain required; parent-relative evidence cannot replace accepted-baseline acceptance. Correctness closure passed; the fixed incremental experiment and disposition follow below, with no acceptance claim.


**Fixed incremental screen and disposition.** Exact candidate `7570d946a587faffa0a3823bbdc27fb552c7ddf8` completed original session76455 once against source-equivalent product parent `2d2b9df6b`, in fixed parent→candidate→candidate→parent order. All16 complete typed oracle responses across all64 graphs at C4, recovery, permits, identities and input seals passed the original and independent terminal audits (including2,322 archive files). Pair1 CPU4.59→4.77s(+0.18); pair2 CPU4.38→4.63s(+0.25). Lifetime peak RSS was5,192,060,928→5,193,408,512B and5,176,496,128→5,191,106,560B, respectively; it is not an independently reset request-phase peak.

| Pair | Case | Parent ms | Candidate ms | Change ms |
|---|---|---:|---:|---:|
| 1 | Zero, wide four properties | 2850.247 | 2851.058 | +0.812 |
| 1 | Targeted, wide four properties | 2860.216 | 2861.356 | +1.140 |
| 1 | Dense, wide four properties | 16.576 | 15.525 | −1.051 |
| 1 | Dense, name pair | 16.417 | 14.851 | −1.566 |
| 2 | Zero, wide four properties | 2818.682 | 2814.213 | −4.469 |
| 2 | Targeted, wide four properties | 2808.349 | 2827.980 | +19.631 |
| 2 | Dense, wide four properties | 9.534 | 13.183 | +3.649 |
| 2 | Dense, name pair | 11.730 | 12.839 | +1.109 |

No intended material benefit is demonstrated: slow requests show no consistent material improvement, CPU is higher in both pairs, and the small dense-case improvements in pair1 reverse in pair2. Retain all observations rather than selecting the roughly1ms fast-case result. The two product/test files were restored byte-for-byte to60590; the candidate commit, correctness evidence and this history remain, along with Attempt103. No tests were repeated for this exact return to previously validated source. Host snapshots recorded spotlightknowledged at64.3–100% across all arms, sysmond27.2% in candidate1 and mds34.6–47.1% in parent2. These intermittent, lifetime-average ps values are not matched isolation or a causal explanation. The inherited Unix phase-wall field is excluded; request times use the original monotonic clock. No rerun, corrected metric, p50/p95, causal-regression or cumulative-acceptance claim. The initial build preflight failure remains recorded; the reviewed changed-condition build59548 passed before the sole screen. Evidence: `/private/tmp/graphite-attempt105-screen/{absolute-results.json,screen-audit.json,independent-audit.json,terminal-receipt.json,background-activity.jsonl}`.


**Offline clock attribution after Attempt105 (no new experiment).** Offline analysis of the same capture subsequently recovered callers for 195 of the 205 previously unresolved vDSO samples (0.979899375 weighted sample seconds). Recovery used captured ARM64 registers and bounded frame-pointer records, matching vDSO/libc build IDs and exact executable call-return instructions; ten samples remain unresolved. All recovered chains include `CancelToken::integrity_checkpoint`, but only 27 samples (0.135678375 seconds) have reference-entry checks as their nearest recovered caller. Most are framing and operation boundaries. This additional attribution does not add CPU time, establish removable work or support treating the whole clock group as reference-polling overhead. No new workload or build ran. Evidence: `/private/tmp/graphite-format4-firstuse-profile/vdso-offline-recovery.md` and its JSON records.


## Attempt 106 — compact current-head frontier for the checked sweep (2026-12-03)

**Hypothesis and source.** On base `14ef39fec`, replace only `ScanPlan::sweep_prepared`'s repeated linear minimum over large stream tuples with a compact `BinaryHeap<Reverse<(node ID, current Vec index)>>`. Existing initial reads, checked traversal, predicate work, ticks, callbacks, cold coordination, and per-stream advance stay in order. Replace only the heap root after a successful next head; after exhaustion retain `swap_remove` and rebuild the frontier with the resulting current indices. Original stream identity is deliberately not the tie key. Decreasing IDs and duplicates remain legal current-head observations; no monotonicity assumption or speculative read is introduced.

Offline analysis of original current-product profile5992 identified152 samples (0.763819 weighted user seconds) in the exact n-way selector instructions, within323 direct sweep samples (1.623115 seconds). This is evidence for the selected algorithmic target, not removable CPU or predicted improvement. The original73/all64/C4 profile and count records remain unchanged; no new diagnostic or weaker validation is part of this candidate.

**Correctness and performance.** Four focused differential trace tests compare the production frontier with the previous linear selection, including dynamic ties after swap-removal, empty and unsorted streams, repeated IDs, early exit without further advance, and next-error prefixes. Existing bounded-prefix, dense-prefix and cold coordination tests remain unchanged. Independent source reviews passed before the broad gate. Original focused97169 passed4 frontier,21 dense-prefix and7 cold-coordination tests (32 total, overlapping the full suite). Original affected gate52730 passed780 Cypher/Explore tests with zero failures, ignored or filtered tests; strict six-package Clippy and targeted rustfmt checks passed. All507 frozen Rust source-closure hashes matched before/after. Required real-fixture bindings were retained; evidence is `/private/tmp/graphite-attempt106-gate/receipt.json`. The candidate qualified for the fixed representative multi-graph incremental screen; completed results and disposition follow below. Existing accepted-baseline failures and resource limits remain unchanged; a favorable increment would not establish cumulative acceptance.


**Fixed incremental screen and disposition.** Exact candidate `fb09e78961f3df6499a67243e4b88bba1e6bb8aa` completed original session7752 once in fixed parent→candidate→candidate→parent order against retained product-equivalent2d2 ELF (logical parent14ef). All16 complete typed responses across all64 graphs at C4, recovery, permit release, source/artifact identities and3,557 input seals passed. Independent audit verified2,350 exported files and stable PID/start-tick resource boundaries. Pair1 CPU4.62→4.66s(+0.04); pair2 CPU4.52→5.22s(+0.70). Lifetime peak RSS5,156,716,544→5,220,380,672B(+63,664,128), and5,189,251,072→5,245,575,168B(+56,324,096). Pair2 CPU increased by15.49%. This parent-relative screen measures the observed increment only; the unchanged5% resource limits apply against the accepted baseline, and this screen establishes no final acceptance result.

| Pair | Case | Parent ms | Candidate ms | Change ms |
|---|---|---:|---:|---:|
| 1 | Zero, wide four properties | 2869.782 | 2817.429 | −52.353 |
| 1 | Targeted, wide four properties | 2879.813 | 2808.687 | −71.126 |
| 1 | Dense, wide four properties | 9.353 | 14.103 | +4.750 |
| 1 | Dense, name pair | 10.439 | 14.482 | +4.043 |
| 2 | Zero, wide four properties | 2839.647 | 2980.617 | +140.970 |
| 2 | Targeted, wide four properties | 2829.539 | 2971.678 | +142.140 |
| 2 | Dense, wide four properties | 10.058 | 11.481 | +1.424 |
| 2 | Dense, name pair | 9.936 | 12.823 | +2.887 |

The measured screen does not establish the intended benefit: CPU rises in both pairs, the slow-query improvement in pair1 reverses in pair2, and every dense observation is slower. Preserve the favorable pair1 observations without selecting them as a verified improvement. Reject this candidate for composition: restore `scan.rs` byte-for-byte to14ef and remove its new frontier tests, retaining the original attempt commit, review/correctness evidence and this disposition. No tests are repeated for an exact return to previously validated source; no rerun or replacement experiment follows.

Host snapshots record mediaanalysisd54–128.7% across parent1/candidate2/parent2 observations, Codex Renderer26.3–82.6% in candidate2/prelaunch, and Activity Monitor25.9–41.5% in parent1/candidate2. These intermittent lifetime-average ps values prevent claiming controlled isolation or a causal regression; they do not justify a correction factor or deleting samples. Request times use monotonic clocks; inherited Unix phase-wall metadata is excluded. RSS is lifetime process peak, not a reset phase-local peak. This four-case screen supplies no repeated-request p50/p95, saturation or full73-case acceptance result. Existing resource limits and cumulative blockers remain unchanged. Evidence: `/private/tmp/graphite-attempt106-screen/{screen-audit.json,independent-audit.json,terminal-receipt.json,background-activity.jsonl}`.

## Attempt 107 — validate rejected CallSites against their scalar predicate dependencies (2026-12-03)

**Hypothesis and source.** With exact base `5da551732`, a cold bounded cross-graph search can fail on a missing receiver or argument even though the predicate consumes neither. The same request succeeds after an unrelated bounded scalar collect. A 36-response paired HTTP matrix over two explicit graphs established the behavior on exact head and on released 2.18.0. The latter kept the scalar result in both orders. Exact head correctly failed whole-node reads in both orders. The candidate `a53433ff2` uses checked framing and validates scalar IDs before rejecting a raw candidate. A match keeps full validation. Invalid scalar values and disputed framing can still enter the original error path. Negative candidates no longer validate unused descriptor values or receiver/argument targets. The existing occurrence, alias, cancellation and budget checks are retained.

**Correctness.** The initial prototype's full module run identified a coordination test that explicitly expected a semantic proof for a rejected row (490 pass, one fail, retained). The revised test asserts a completed framing proof, an absent semantic proof and a cold next occurrence at the same synchronization point; cancellation and retry assertions remain. An independent review identified an earlier invalid descriptor being hidden by a later invalid scalar in the initial prototype. The compound fixture demonstrated the error change, and the corrected prototype reproduced the original first invalid ID. Final validation passed all 492 Cypher tests and strict Clippy. Across 24 final targeted HTTP responses, only the two cold unused-reference errors switched to the exact control result; full reads, bad scalar IDs, malformed framing and the original first error remained checked. A separate fixed 73-query correctness replay over 64 retained format-3 graphs produced byte-identical complete responses in both arms, with 1,922 original input seals checked before and after. Evidence: `/private/tmp/graphite-cold-reference-http-{exact,candidate2}` and `/private/tmp/graphite-cold-scalar-real64-correctness/receipt.json`.

**Fixed incremental screen.** Exact trusted controller `d11023039`, local regression smoke, AB then BA, on the same format-3 persisted inputs at `/private/tmp/graphite-real64-oracle.KXwqducg/full/graphs`. Both pairs completed and compared the full responses for each of the 73 requests per arm. All requests selected all 64 graphs with four workers. The first-use CPU boundary is verified registry readiness through the controller's post-first-use resource snapshot. RSS is kernel lifetime peak including graph loading. The request timings cover complete response consumption. There is a single observation per case and arm, with no warmup or pressure distribution. Host activity and filesystem cache remain uncontrolled. These are diagnostic observations on the same legacy graph bytes and platform, with no performance acceptance standing.

| Pair | Operation | Parent | Candidate | Absolute change |
|---|---|---:|---:|---:|
| AB | First-use CPU, s | 12.254119 | 11.928829 | −0.325290 (−2.65%) |
| BA | First-use CPU, s | 12.509901 | 11.479936 | −1.029965 (−8.23%) |
| AB | Lifetime peak RSS, bytes | 6,084,739,072 | 6,074,761,216 | −9,977,856 (−0.16%) |
| BA | Lifetime peak RSS, bytes | 5,968,265,216 | 6,203,916,288 | +235,651,072 (+3.95%) |

| Pair | Original cold case | Parent ms | Candidate ms | Change ms |
|---|---|---:|---:|---:|
| AB | Absent four properties | 2579.370 | 2027.624 | −551.745 |
| AB | Absent class pair | 2579.390 | 2027.631 | −551.759 |
| AB | Absent name pair | 2568.675 | 2027.609 | −541.066 |
| AB | Absent caller class | 2579.285 | 2017.665 | −561.620 |
| BA | Absent four properties | 2327.461 | 1910.943 | −416.518 |
| BA | Absent class pair | 2327.154 | 1900.967 | −426.187 |
| BA | Absent name pair | 2327.158 | 1910.917 | −416.240 |
| BA | Absent caller class | 2317.140 | 1910.913 | −406.228 |

Independent audit compared 292 complete typed responses, binary/query identities and corresponding fixture seals. Other cases were mixed. Filtered traversal increased from 39.530 to 41.626 ms in AB and 31.781 to 126.534 ms in BA. The histogram increased from 149.297 to 154.992 ms in AB and 157.936 to 175.285 ms in BA. Distinct and collect changes reversed with pair order. The traversal observations warrant a separate check for work deferred by the narrower predicate path. The pair alone does not attribute an adverse observation to the change.

**Disposition.** Retain the isolated candidate. Both orders support a reduction on the intended legacy first-use cases, and the correctness fix is independently reproducible. Current-format representative load, accepted-baseline CPU and RSS, pressure/stability, query p50/p95 and construction are still open. The legacy parent-relative RSS changes do not establish the accepted-baseline 5% result. Evidence: `/private/tmp/graphite-attempt107-legacy-screen`.

**Current-format follow-up.** Exact `5da551732` JVM writer and trusted `d11023039` harness generated and reopened all 64 format-4 graphs under a 4 GiB G1 ceiling. All 64 graph headers, manifests, fact catalogues and shard/source identities match the declared input requirements. The same native binaries ran trusted regression pilot in AB then BA order over these unchanged bytes. Independent audit verified 18,396 complete typed responses across both arms/orders, each scoped to all 64 graphs. Pressure p50/p95 use nearest ranks 10/19 of 20 complete requests per case, at four workers. The 40-sample isolated distributions are separate. These are macOS parent-relative diagnostics.

| Pair | Operation | Parent | Candidate | Absolute change |
|---|---|---:|---:|---:|
| AB | First-use CPU, s | 10.371221 | 9.530532 | −0.840688 (−8.11%) |
| BA | First-use CPU, s | 10.215301 | 9.416418 | −0.798883 (−7.82%) |
| AB | Pressure CPU, s | 12.244174 | 11.999926 | −0.244248 (−1.99%) |
| BA | Pressure CPU, s | 12.105159 | 12.051747 | −0.053411 (−0.44%) |
| AB | Lifetime peak RSS, B | 2,790,129,664 | 2,785,230,848 | −4,898,816 (−0.18%) |
| BA | Lifetime peak RSS, B | 2,781,954,048 | 2,785,247,232 | +3,293,184 (+0.12%) |

The four targeted cold cases improved by 406–453 ms. Filtered traversal first-use was 1.105 → 66.275 ms in AB and 1.436 → 0.924 ms in BA. Its pressure p95 was 0.838 → 0.923 ms and 1.393 → 0.872 ms. Histogram pressure p95 improved from 24.638 to 15.545 ms and from 26.803 to 16.014 ms. Preserve adverse pressure observations as well: AB method scan p95 1.187 → 9.786 ms; BA wrapped distinct p95 4.222 → 16.643 ms, label histogram 0.934 → 10.888 ms and group count 56.343 → 61.720 ms. Per-case absolute results and variability stay in the receipts. Filtered traversal can reach the changed fallback only if nested ordered-index admission declines; the histogram cannot enter it directly. Different concurrency overlap or deferred reference framing can affect later requests. The pilot measures these costs in aggregate rather than attributing each to a specific branch.

Retain the positive incremental candidate; neither a blanket p95 pass nor accepted-baseline recovery is established. The lifetime RSS values include loading and do not supply Linux phase-local peak evidence. Evidence: `/private/tmp/graphite-attempt107-format4-pilot/independent-audit.json`, `absolute-deltas.json` and `/private/tmp/graphite-format4-real64-preparation`.

## Attempt 108 — read CallSite scalars from the checked frame (2026-12-05)

**Hypothesis and scope.** The local Apple Silicon profile on the fixed 73-case, 64-graph workload identified CallSite scalar parsing under the ordered posting proof. The boundary check already verifies both method layouts and the entire framing. `ad9ddcb2d` reads the scalar IDs using that checked frame and preserves the framing, selected-property, occurrence, cancellation, and budget checks.

**Correctness and measurement.** Both orders used the same 64 format-4 inputs saved by `11e988710` from the four pinned JAR corpora. Each arm issued every case across all 64 graphs at C4, including one first-use request and 20 measured pressure requests per case. Both pairs matched all 9,198 complete query responses and passed concurrency and recovery checks. Five Storage frame tests and eight ordered query tests passed, including the independent 64-graph generic-order oracle, malformed frames, and inherited budgets.

| Pair | Operation | Parent | Candidate | Absolute change |
|---|---|---:|---:|---:|
| AB | First-use CPU, s | 3.023 | 2.300 | −0.723 (−23.91%) |
| BA | First-use CPU, s | 2.684 | 2.228 | −0.456 (−17.00%) |
| AB | Pressure CPU, s | 9.678 | 9.526 | −0.151 (−1.56%) |
| BA | Pressure CPU, s | 9.595 | 9.614 | +0.019 (+0.20%) |
| AB | First-use peak RSS, bytes | 2,581,512,192 | 2,581,430,272 | −81,920 |
| BA | First-use peak RSS, bytes | 2,584,838,144 | 2,583,904,256 | −933,888 |
| AB | C4 grouped-count p95, ms | 56.319 | 57.554 | +1.235 |
| BA | C4 grouped-count p95, ms | 58.115 | 52.795 | -5.321 |

**Disposition.** Retain the repeatable first-use CPU improvement. Pressure p95 results were mixed. The cumulative pairs against main `b197eef1` still exceeded the 5% first-use and loading CPU limits and reproduced slower C4 p95 on representative cases. See the [acceptance record](universal-schema-acceptance.md) and `/private/tmp/graphite-macos-real64-11e/{fast-proved-frame,cumulative-proved-frame,native-evidence.json}` for raw receipts and boundaries.

## Attempt 109 — reuse the proven dense CallSite lookup interval (2026-12-05)

**Hypothesis and scope.** A fresh native profile of the retained Attempt 108 build still showed 265 leaf samples in `frame_with_ordinal`, 169 in `FrameStarts::get`, and 76 in `resolve_offset`. These are stack sample counts. Candidate `7813265e1` uses the retained frame-offset mapping directly for IDs inside an already proven dense interval in selected ordered reads. Historical aliases and non-dense frames keep the prior resolver. Framing and property checks run as before.

**Feedback and results.** Both fresh native arms used the same persisted 64-graph format-4 input as Attempt 108, from the same four pinned JAR corpora, with the fixed 73-case workload and four workers. The same writer and fixtures avoided graph regeneration. The two orders each matched all 9,198 complete typed query responses and passed scope and recovery. The AB controller rejected two shortened revision labels while rendering its completed observations. Its raw payload and journals were retained, and an independent audit matched the binary hashes and the experimentally compiled storage source to the recorded revisions. BA used full revision IDs.

| Pair | Operation | Parent | Candidate | Absolute change |
|---|---|---:|---:|---:|
| AB | First-use CPU, s | 2.390 | 2.279 | −0.112 (−4.67%) |
| BA | First-use CPU, s | 2.210 | 2.274 | +0.065 (+2.92%) |
| AB | Pressure CPU, s | 9.884 | 9.961 | +0.077 (+0.78%) |
| BA | Pressure CPU, s | 9.615 | 9.642 | +0.027 (+0.28%) |
| AB | First-use peak RSS, bytes | 2,589,147,136 | 2,581,282,816 | −7,864,320 |
| BA | First-use peak RSS, bytes | 2,582,069,248 | 2,583,166,976 | +1,097,728 |
| AB | C4 aggregation p95, ms | 54.323 | 58.950 | +4.627 |
| BA | C4 aggregation p95, ms | 56.125 | 57.923 | +1.798 |

**Disposition.** Do not retain the experimental change. First-use CPU moved in opposite directions and the aggregate p95 rose in both pairs. The production source is byte-for-byte back at the retained Attempt 108 version. Preserve the isolated candidate and both original runs. Evidence is in `/private/tmp/graphite-macos-real64-11e/{dense-ordered-frame,native-profile-after-frame-reuse}`.

## Attempt 110 — reuse freshly decoded adjacency during registration (2026-12-05)

**Hypothesis.** The freshly loaded forward CSR already has monotone row boundaries, aligned labels and bounded targets. The reverse CSR is its exact transpose. The opaque load result in `7c9a21229` reuses those observations to verify the dense owner interval. A dense owner prefix still requires the exact frame and membership proof. The historical/mutable paths keep their prior scan, and inherited and local budgets still use the metered path.

**Feedback and correctness.** Reused the two current binaries' matching format-4 inputs from the four pinned JAR corpora and the fixed real64 C4 protocol. Both orders validated 9,198 complete typed pressure-suite bodies and the capacity/recovery probes. In AB a Git revision was mistakenly supplied as the product content ID. The original semantic gate rejected the identity after confirming exact queries and exact responses. An independent audit retains and verifies its raw bodies, scope, 20 pressure samples per case, and exact binary digest. BA uses the verified content ID and passes the whole suite. AB remains a diagnostic observation.

| Pair | Metric | Parent | Candidate | Absolute change |
|---|---|---:|---:|---:|
| AB | Load CPU, s | 4.851 | 4.816 | −0.034 |
| BA | Load CPU, s | 4.875 | 4.871 | −0.004 |
| AB | First-use CPU, s | 2.440 | 2.547 | +0.108 |
| BA | First-use CPU, s | 2.324 | 2.386 | +0.062 |
| AB | Load peak RSS, bytes | 1,248,493,568 | 1,259,470,848 | +10,977,280 |
| BA | Load peak RSS, bytes | 1,255,620,608 | 1,256,210,432 | +589,824 |
| AB | C4 aggregate p95, ms | 53.787 | 56.341 | +2.554 |
| BA | C4 aggregate p95, ms | 61.718 | 53.207 | −8.510 |

**Disposition.** The change did not materially reduce load CPU. C4 latency moved in opposite directions depending on pair order and first-use CPU rose in both. The extra API and proof plumbing stay isolated with their complete records. Restored the production storage, Cypher and Explore sources. Evidence is in `/private/tmp/graphite-macos-real64-11e/fresh-adjacency/`.

## Attempt 111 — use the existing hash aggregation for cross-graph CallSite groups (2026-12-05)

**Hypothesis.** Native pressure profiles on the fixed 73-case, 64-graph workload exposed repeated string comparisons and heap repairs in cross-graph CallSite grouping. Both Group Count and WITH aggregation use the indexed fast path. The experiment uses the existing hash table across graph-local string dictionaries while retaining all selected-record, index and dictionary checks, complete counts, first-encounter order, and selected-row provenance. Work-budget requests retain their established path. The Unicode test also directly checks the merge retained for other requests.

**Incremental results.** Both orders matched 9,198 complete typed HTTP bodies over the same 64 graphs, with both capacity and recovery checks passing. Per-case C4 p95 uses 20 fully consumed requests in each arm.

| Pair | Measurement | Parent | Candidate | Absolute change |
|---|---|---:|---:|---:|
| AB | Group Count p95, ms | 53.241 | 51.213 | −2.028 |
| BA | Group Count p95, ms | 69.359 | 52.888 | −16.472 |
| AB | WITH aggregation p95, ms | 55.179 | 54.617 | −0.562 |
| BA | WITH aggregation p95, ms | 57.857 | 53.831 | −4.026 |
| AB | Pressure CPU, s | 9.788 | 9.939 | +0.151 |
| BA | Pressure CPU, s | 9.889 | 9.879 | −0.010 |
| AB | Pressure peak RSS, bytes | 2,595,717,120 | 2,661,662,720 | +65,945,600 |
| BA | Pressure peak RSS, bytes | 2,594,881,536 | 2,678,767,616 | +83,886,080 |

The corresponding C1 p95 observations were 40.036 → 34.816 and 39.301 → 30.900 ms for Group Count, and 41.970 → 31.601 and 39.669 → 31.442 ms for WITH. These isolated observations support the computation change and remain separate from the mixed workload. Key-histogram C4 p95 barely moved. First-use CPU and unrelated per-case latencies were mixed. Retain the observed grouping improvement. Raw evidence and source bindings are at `/private/tmp/graphite-macos-real64-11e/{pressure-sample,hashed-cross-groups}`.

## Attempt 112 — reuse the row bounds of completed wildcard hop sweeps (2026-12-05)

**Hypothesis.** A separate pressure profile resolved the hot partition closure to hop counting. Completed wildcard sweeps already check all rows for their exact graph allocation, tag, and traversal direction. In that case use the existing CSR neighbor accessor. Retain the checked fallback, missing-row behavior, representative edge checks, poll cadence, work charges and final exact cancellation check. No new proof is published for a filtered or interrupted sweep.

**Incremental results.** Both orders matched 9,198 complete HTTP responses and all recovery cases, using the original 73 case catalog on the same 64 graphs. C4 p95 is per case over 20 consumed bodies.

| Pair | Measurement | Parent | Candidate | Absolute change |
|---|---|---:|---:|---:|
| AB | Relationship histogram p95, ms | 14.010 | 13.474 | −0.537 |
| BA | Relationship histogram p95, ms | 14.176 | 14.123 | −0.053 |
| AB | Traversal count p95, ms | 13.779 | 13.553 | −0.226 |
| BA | Traversal count p95, ms | 13.670 | 13.389 | −0.280 |
| AB | Pressure CPU, s | 9.913 | 9.660 | −0.253 |
| BA | Pressure CPU, s | 9.781 | 9.612 | −0.169 |
| AB | Pressure peak RSS, bytes | 2,594,996,224 | 2,600,943,616 | +5,947,392 |
| BA | Pressure peak RSS, bytes | 2,596,519,936 | 2,606,022,656 | +9,502,720 |

Retain the repeatable reduction in pressure CPU. The first-use CPU movement reversed with pair order and does not support a cold-load change. Other C4 latency results were mixed. The cumulative native replay is the decision point for the limits relative to main. Evidence is under `/private/tmp/graphite-macos-real64-11e/proven-hop-rows/`.

## Attempt 113 — use proven dense membership in selected ordered validation (2026-12-05)

**Hypothesis.** For a cold selected CallSite property on a graph with complete, dense, exact membership, replace the temporary coverage bitmap with a check against the proven tag inventory and a comparison of cardinalities. Strict ordering makes postings distinct within a CSR row. Verifying the selected scalar against the row's unique string ID prevents one node from passing in two rows. Keep each frame and selected scalar check, the original checkpoint cadence on valid input, and the existing strict validation path. The isolated candidate is `409262af0a17e5041e670927c9fe6433303ba650`. Its product baseline is `cb5da7b5737bad1f36a10d9ece262885d5601086`, with an unchanged backend at `9290ad7a19963a5573e8deeca37411a8d83a996e`.

**Incremental results.** Both arms used native arm64 macOS executables and the same 64 format-4 graphs from `/private/tmp/graphite-macos-real64-11e/shared-writer-seals/run/head/graphs/graphs.tsv`. Each order matched all 9,198 complete HTTP responses and passed recovery, capacity, and host OOM checks. C4 p95 represents 20 fully consumed responses per case.

| Pair | Measurement | Parent | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.790 | 4.838 | +0.048 |
| BA | Load CPU, s | 4.875 | 4.890 | +0.015 |
| AB | First-use CPU, s | 2.575 | 2.426 | −0.149 |
| BA | First-use CPU, s | 2.277 | 2.400 | +0.123 |
| AB | Pressure CPU, s | 9.731 | 9.753 | +0.022 |
| BA | Pressure CPU, s | 9.712 | 9.783 | +0.071 |
| AB | Group Count C4 p95, ms | 50.426 | 51.829 | +1.403 |
| BA | Group Count C4 p95, ms | 53.255 | 53.156 | −0.099 |
| AB | WITH aggregation C4 p95, ms | 55.689 | 55.991 | +0.303 |
| BA | WITH aggregation C4 p95, ms | 60.624 | 57.536 | −3.087 |

All phase peak RSS changes were under 1%. Startup through first use rose from 4,126.428 to 4,572.618 ms in AB and from 4,094.882 to 4,172.192 ms in BA. C4 latency moved in both directions across the two orders. The parent itself varied by 0.298 s in first-use CPU, exceeding either observed change. Revert the experiment. The hypothesized CPU saving failed to repeat and the paired comparisons do not establish a latency benefit. Construction was outside the protocol. Source, summaries, and raw results are at `/private/tmp/graphite-macos-real64-11e/dense-selected-membership/`.

The separate audit of the prior cumulative replay found that the candidate's key histogram C4 p95 requests (10.874 and 9.161 ms) overlapped Group Count and WITH aggregation almost throughout. Corresponding main p95 requests overlapped the same cases, and isolated p95 stayed near 1 ms in all four arms. These client-side complete-response intervals show where the tail appears. They do not identify which server operation caused it. Request sequences and intervals are retained at `/private/tmp/graphite-macos-real64-11e/cumulative-query-reuse/request-overlap-audit.json`.

## Attempt 114 — coordinate concurrent selected CallSite property proofs (2026-12-05)

**Attribution.** An observation-only native replay on the current product counted full selected-index visits and the first existing checkpoint that saw another successful proof for that exact graph and property. Across 64 graphs and four properties, 395 complete scans made 34,363,088 posting visits for 256 unique proofs. Duplicate scans accounted for 14,155,432 visits (41.2%). Only 3,460,739 visits remained after an existing checkpoint could observe the winner. Sixty-five graph/property keys had more than one scan. The instrumentation changes scheduling. Use the counts to select an experiment, with runtime costs measured by uninstrumented binaries. All eight checks and 9,198 complete responses passed in the diagnostic pair. Evidence is in `/private/tmp/graphite-macos-real64-11e/selected-proof-opportunity/proof-opportunity-audit.json`.

**Change.** An eligible ordinary query acquires the selected property's gate only on a cold miss. The owner performs the existing proof and publishes to the existing result slot. Waiters check cancellation and deadline after each bounded lock attempt, including successful waits. The guard releases on error and an interrupted proof can be retried. Queries with direct or inherited work budgets keep their existing checkpoint path. Cache hits skip the gate. Each guard covers one graph allocation and one selected property, including neither sibling values nor whole-record authority.

**Correctness and feedback.** The cleaned source `423c5eb41` passed 18 persisted-fixture ordered storage tests, including cancellation while waiting, retry after an interrupted owner, field isolation, and successful reuse after waiting. Both packages passed dev-profile all-target/all-feature Clippy with warnings denied. The measured increment `54f3dd9ce` passed eight ordered Cypher tests, with two complete 64-source global orders checked against the generic path. The first test filter ran zero Cypher tests. The corrected filter selected the actual module; the debug generic comparison took 180.68 s. The release build ran independently, and the performance driver waited for the correctness process to finish.

| Pair | Measurement | Parent | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.768 | 4.894 | +0.125 |
| BA | Load CPU, s | 4.860 | 4.840 | −0.020 |
| AB | First-use CPU, s | 2.318 | 1.438 | −0.880 |
| BA | First-use CPU, s | 2.397 | 1.544 | −0.853 |
| AB | Pressure CPU, s | 9.737 | 9.567 | −0.170 |
| BA | Pressure CPU, s | 9.812 | 9.648 | −0.164 |
| AB | Group Count C4 p95, ms | 52.920 | 50.035 | −2.885 |
| BA | Group Count C4 p95, ms | 52.559 | 53.848 | +1.289 |

Both uninstrumented orders matched 9,198 complete responses per pair, with all eight checks passing and every request covering the same 64 format-4 graphs. All peak RSS movements stayed below 1%. Mixed C4 latency includes a 7.629 ms increase for the ascending sort p95 in AB. Retain the repeatable cold and pressure CPU reductions. This comparison uses the local product parent `cb5da7b5737bad1f36a10d9ece262885d5601086` and the current writer's 64-graph manifest in `shared-writer-seals/run/head/graphs/graphs.tsv`. Construction is outside these runs. The independent response checks and source and binary identities are under `/private/tmp/graphite-macos-real64-11e/coordinated-selected-proof/`.

**Physical inventory follow-up.** The candidate's fingerprint inventory is 989,234,137 bytes larger across the same 64 input shards. `MethodDeclaration` adds 852,216,738 bytes and `ClassDeclaration` adds 136,127,552. In 8,192 method records from the start of those 64 payloads, 2,891,776 of 4,614,755 stored bytes encode scope and definition members already determined by the family or by the local typed owner reference. This counts physically repeated bytes, with no codec or throughput claim. The counts, catalogue family bindings and per-graph samples are in `/private/tmp/graphite-macos-real64-11e/load-attribution/{fingerprint-physical-inventory,method-record-framing-sample}.json`.

## Attempt 115 — use catalogue context to compact saved fact references (2026-12-05)

**Hypothesis.** Repeating each record's scope and definition in the saved family payload added material load and save work. A layout experiment retains arbitrary record IDs and their typed roles. It stores direct reference IDs in an explicit separate field only if the family declares their exact target definition and they belong to the same scope. Full reference semantics remain available from the catalogue plus the record. The public wire record stays fully explicit. The isolated executable is `51632200cc994a3f2f9d067ae7759c9d5ac981ec`. The local baseline executable is `423c5eb41eb54e3e65e819c529384abfabac5afe`.

**Correctness.** The recoder round-tripped 1,596,342 typed facts and sealed the actual new bytes across all 64 graphs. The full Rust inventory, qualification and graph manifest checks passed for each compact directory. The source and packed compact Android fixture produce the same public export byte for byte, including all 28,262 fact records and 14 qualification records. The previous reader rejects catalogue version 4 at fact access. Two focused tests passed, exercising external targets, nested ordered repetitions, duplicate fields and invalid implicit roles. The first recoder build exposed an unsupported digest-array formatter. The first replay then exposed a missing adjacent fixture provenance table before the candidate server launched. The corrected pair uses the byte-identical provenance table and a workload manifest that differs only in its paths.

| Pair | Measurement | Parent | Prototype | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.770 | 4.543 | −0.227 |
| BA | Load CPU, s | 4.893 | 4.611 | −0.282 |
| AB | Registry readiness, ms | 3,831.952 | 3,554.484 | −277.468 |
| BA | Registry readiness, ms | 3,953.145 | 3,662.245 | −290.899 |
| AB | First-use CPU, s | 1.550 | 1.507 | −0.043 |
| BA | First-use CPU, s | 1.444 | 1.599 | +0.155 |
| AB | Pressure CPU, s | 9.497 | 9.489 | −0.008 |
| BA | Pressure CPU, s | 9.689 | 9.667 | −0.022 |
| AB | WITH aggregation C4 p95, ms | 55.100 | 59.809 | +4.709 |
| BA | WITH aggregation C4 p95, ms | 55.789 | 58.047 | +2.258 |

Each corrected order matched 9,198 complete bodies across the same 64 graph scopes and passed all eight checks. All peak RSS movements were below 1%. The framed payload size fell from 988,485,154 to 346,546,760 bytes (−64.94%). The first-use CPU directions disagreed. C4 latency was mixed overall, with a repeatable adverse observation for WITH aggregation. Preserve the measured size and load benefits for follow-up in the isolated prototype. Adoption requires JVM and Rust read/write interoperability, an expansion budget, and fresh construction, save, readback and cumulative-load acceptance. Evidence, source, failed setup, compact corpus and paired receipts are under `/private/tmp/graphite-macos-real64-11e/compact-fact-codec/`. The [physical design record](universal-schema-implementation.md#family-scoped-physical-records) records the compatibility obligations.

## Attempt 116 — use validated offsets directly for dense frame starts (2026-12-05)

**Hypothesis.** Directory decoding, exact per-kind posting membership, lookup coverage and frame body validation establish separate properties. Dense directory decoding also wrote an owned start vector and immediately discarded it after proving byte-for-byte equality of its entries with the mapped offsets. The new path compares each owner slot while reading the checked directory entries and keeps the existing offset mapping as the only start table. The final polling and the ordered spacing checks retain their original second-pass sequence. A sparse or mismatched directory still gets an owned start table, and unordered directories still sort the authoritative owner, tag and offset tuples. The estimated temporary writes removed across the 64 graphs are 155.5 MB. The changes do not establish that amount of peak RSS reduction.

**Correctness.** Five checked-node tests and three posting tests passed on the paired candidate `0e2701062`. An independent review checked alias handling, the oldest owner layouts, boundary failure and cancellation order. The final candidate `c034b88e1` also reserves the original array capacity on the ordered sparse fallback. It reported 379 successful Storage library tests with the existing interoperability fixture bindings, and strict library Clippy passed. The dedicated fresh JVM-to-Rust compact writer corpus check has separate evidence under Attempt 341.

| Pair | Measurement | Parent | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.749 | 4.491 | −0.258 |
| BA | Load CPU, s | 4.597 | 4.448 | −0.149 |
| AB | Load peak RSS, bytes | 1,252,032,512 | 1,241,399,296 | −10,633,216 |
| BA | Load peak RSS, bytes | 1,253,900,288 | 1,240,645,632 | −13,254,656 |
| AB | First-use CPU, s | 1.541 | 1.621 | +0.080 |
| BA | First-use CPU, s | 1.678 | 1.443 | −0.235 |
| AB | Group Count C4 p95, ms | 51.149 | 53.160 | +2.011 |
| BA | Group Count C4 p95, ms | 53.945 | 66.537 | +12.592 |
| AB | WITH aggregation C4 p95, ms | 54.687 | 52.241 | −2.446 |
| BA | WITH aggregation C4 p95, ms | 59.087 | 55.075 | −4.012 |

The local parent is `d7420326e8096ee95d5f4b41394ff941a5cf75c2`. The two increment runs used the exact same 64 fresh compact outputs for both arms and verified 9,198 complete responses per order plus all eight checks. Group Count C1 p95 moved from 30.599 to 33.804 ms in AB and from 31.262 to 31.053 ms in BA. First-use CPU directions differ, mixed-load grouping tails remain open, and pressure CPU changed by −0.070/+0.002 s. Retain the repeatable loading CPU and RSS reductions in the isolated compact candidate. Evidence is under `/private/tmp/graphite-macos-real64-11e/borrowed-registration-offsets/`.

## Request-stage attribution after Attempt 116 (2026-12-05)

The native arm64 server returned diagnostic response headers for the retained 73-case, 64-graph replay. The server recorded blocking-worker dispatch, setup, executor elapsed time and owner-thread CPU, and row/response construction. The client recorded headers and complete body consumption. No production query code was retained from the instrumentation. Both orders matched 9,198 complete typed response bodies and passed all eight existing checks. The same request that ranks at p95 by complete-response time supplies each row's phase values.

| Pair | Case | Complete response, main → candidate (ms) | Executor elapsed, main → candidate (ms) | Executor owner CPU, main → candidate (ms) | Outside measured server work, main → candidate (ms) |
| --- | --- | ---: | ---: | ---: | ---: |
| AB | WITH aggregation | 45.342 → 57.079 | 44.811 → 56.611 | 42.486 → 40.107 | 0.425 → 0.350 |
| BA | WITH aggregation | 51.874 → 58.942 | 51.469 → 58.549 | 45.275 → 47.700 | 0.291 → 0.281 |
| AB | Key histogram | 2.879 → 10.514 | 0.550 → 0.459 | 0.538 → 0.458 | 2.232 → 9.967 |
| BA | Key histogram | 2.252 → 10.021 | 0.469 → 0.509 | 0.468 → 0.506 | 1.695 → 9.405 |

Outside measured server work combines the unmeasured interval before headers and the transfer from headers through EOF. For the candidate key histogram, the second interval was 9.299 ms in AB and 2.102 ms in BA. Executor owner CPU excludes any Rayon workers. For WITH at p95, elapsed time beyond owner CPU was 2.325 → 16.503 ms and 6.194 → 10.849 ms. C4 median owner CPU was 40.965 → 40.609 ms and 41.669 → 41.382 ms. The measurements associate the mixed-workload tail with elapsed execution and transport delays. They do not distinguish worker off-CPU scheduling from time waiting for other tasks. The inner grouping markers bracket different code in the two implementations. Only their combined interval before row construction is comparable across revisions.

Sources, raw headers, and the independent per-case calculation are under `/private/tmp/graphite-macos-real64-11e/request-phase-attribution/`. The first native builds failed before any server launch because the grouped-WITH diagnostic helper was initially referenced through the wrong module. The completed diagnostic uses the corrected isolated builds. Instrumentation changes can affect scheduling, so these runs do not replace the uninstrumented acceptance tests.

### Same-binary Rayon control on native macOS

On the 16-core arm64 host (12 performance cores and four efficiency cores), the control used the same instrumented candidate binary, same saved compact graphs, same 73 query texts and unchanged C4 workload in both arms. The base server used Rayon's default and the candidate server inherited `RAYON_NUM_THREADS=8`. The harness records each server environment. Capacity and recovery checks ran as before. Both orders passed all eight checks and matched 9,198 complete typed responses each.

| Pair | Measurement | Default | Eight workers | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | WITH aggregation C4 p95, ms | 54.832 | 40.594 | −14.238 |
| BA | WITH aggregation C4 p95, ms | 56.718 | 42.987 | −13.731 |
| AB | Group Count C4 p95, ms | 50.212 | 41.493 | −8.719 |
| BA | Group Count C4 p95, ms | 55.145 | 45.110 | −10.035 |
| AB | Key histogram C4 p95, ms | 10.659 | 1.104 | −9.555 |
| BA | Key histogram C4 p95, ms | 10.484 | 1.166 | −9.318 |
| AB | Pressure CPU, s | 9.742 | 7.495 | −2.247 |
| BA | Pressure CPU, s | 9.471 | 7.468 | −2.003 |

At the p95-ranked WITH request, executor elapsed minus owner CPU changed from 7.342 to 0.216 ms in AB and from 9.729 to 0.127 ms in BA. The key histogram's own executor still used submillisecond CPU. First-use CPU improved, with wall time rising from 203 to 252 ms in AB and 216 to 252 ms in BA. All pressure RSS movements stayed under 2%. These comparisons identify pool sizing as a real contributor to the observed C4 tail on this host. They do not establish eight workers as a product default, a schema regression fix, or matched cumulative acceptance. The original environment-recorder trial failed before spawning the configured server because it tried to serialize OS-string map keys directly. The corrected control and raw stage evidence are in `/private/tmp/graphite-macos-real64-11e/request-phase-attribution/rayon-control-corrected/`.

### The repeated absent-term tail at matched eight workers (2026-12-05)

The two matched eight-worker runs localized the remaining large repeatable query gap to case 0. Case 7 has byte-identical Cypher and the same SHA-256 `a62e2ed9c84ac8e4278f26ab2f448757fb73f353c4eaf4995dd89b823eafd5e8`. Candidate C4 medians were 5.375 / 5.044 ms for case 0 and 0.399 / 0.368 ms for case 7. The separation is specific to the mixed workload. Case 0's isolated p95 was 0.506 / 0.672 ms. An AB tail sample overlapped the previous round's WITH, Group Count and traversal requests.

An additional paired native replay traced checked-source preparation joins. The diagnostic completed all eight checks and verified 9,198 complete responses. These are observations on one run and do not supply the performance acceptance verdict.

| Same candidate, eight Rayon workers | Condition | Complete response p95, ms | Executor wall, ms | Owner CPU, ms | Preparation joins, ms | Prepared graphs in joins |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Case 0, four-property absence | C4 | 5.810 | 5.481 | 0.069 | 5.446 | 63 |
| Case 0, four-property absence | C1 | 0.515 | 0.202 | 0.043 | 0.177 | 63 |
| Case 7, identical SQL | C4 | 0.605 | 0.233 | 0.057 | 0.201 | 63 |

The phase columns are from the request ranked by complete-response latency. Each of these requests joins four batches; the first source is prepared on the requesting thread. The elapsed joins explain the large case-0 tail. The data do not assign that time among Rayon computation, run-queue waits and join overhead. The isolated source and response-stage receipts are in `/private/tmp/graphite-macos-real64-11e/empty-query-attribution/`.

## Attempt 117 — prepare cheap cached CallSite misses on the requesting thread (2026-12-05)

**Hypothesis.** The immediately preceding trace placed 5.446 of 5.810 ms of the affected request in four Rayon preparation joins. Check eligibility without initializing a cache. For a checked batch with cached selected-property authority and a cached negative trigram answer, run the existing preparation on the requesting thread. This decision only sets the schedule. The usual preparation still establishes candidate emptiness and owns membership, validation, cancellation and source order. The hint declines cold or missing certificates, unsupported predicates, synthetic plans and nonempty node kinds that need their own preparation, including annotations. Budgeted requests keep their prior path.

**Correctness.** The initial scan suite reported 87 passes with persisted fixtures, including local and inherited budget checks. Independent review identified a scheduling scope issue with mixed-kind predicates, and the final source `9c49d976c` includes the explicit applicability restriction. Its focused test initially used a temporary-directory dependency unavailable to the Cypher package and a missing import. The corrected test creates an ordinary imported graph and confirms cold-cache, warm-negative and mixed-kind eligibility. Both production replay orders used the exact same 64 compact outputs and an explicit eight-worker Rayon setting in both arms. Each matched 9,198 complete typed responses and passed all eight checks.

| Pair | Measurement | Parent | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Four-property absent C4 p95, ms | 6.643 | 0.520 | −6.123 |
| BA | Four-property absent C4 p95, ms | 5.961 | 0.508 | −5.453 |
| AB | Identical later case C4 p95, ms | 0.422 | 0.488 | +0.066 |
| BA | Identical later case C4 p95, ms | 0.708 | 0.417 | −0.291 |
| AB | WITH aggregation C4 p95, ms | 42.074 | 43.693 | +1.619 |
| BA | WITH aggregation C4 p95, ms | 43.607 | 45.303 | +1.696 |
| AB | Pressure CPU, s | 7.510 | 7.432 | −0.078 |
| BA | Pressure CPU, s | 7.471 | 7.437 | −0.034 |

Load CPU changes were −0.17%/+0.46%. First-use CPU changes were −4.08%/+0.18%. All observed phase peak RSS differences stayed under 1%. Retain the repeatable correction to the affected C4 tail. The mixed-workload WITH p95 observations remain visible as a separate comparison. The exact local parent is `c034b88e1`. Sources, resource windows and all complete responses are under `/private/tmp/graphite-macos-real64-11e/inline-absent-source-preparation/`.

## Attempt 118 — compare dense postings during frame directory validation (2026-12-05)

**Hypothesis.** Registration builds a physical directory and then walks its owners and tags again to verify ordered kind membership. Compare each owner with its next posting during the directory traversal. Matching the exact length of every kind, including empty kinds, is required. A mismatch only disables the shortcut. Before publishing the usual canonical proof, registration still checks the captured offset generation and full lookup domain, then runs the inventory cancellation checkpoints. Historical, sparse and mismatched inputs follow the existing path. Frame bodies and adjacency retain their separate checks.

**Correctness.** Exact candidate `d6042194a` passed all 380 Storage library tests and strict library Clippy. The targeted test interrupts each of the replacement inventory checkpoints, retries, and checks missing, duplicate, reordered and excess postings without losing point access. Both uninstrumented macOS arm64 run orders consumed the same 64 saved compact outputs, with eight Rayon workers in both arms. Each matched 9,198 complete typed responses and passed all eight scope, correctness, recovery and host OOM checks.

| Pair | Measurement | Parent `9c49d976c` | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.587072 | 4.507931 | −0.079141 |
| BA | Load CPU, s | 4.468416 | 4.458747 | −0.009669 |
| AB | First-use CPU, s | 1.232158 | 1.200887 | −0.031271 |
| BA | First-use CPU, s | 1.216740 | 1.192173 | −0.024567 |
| AB | Pressure CPU, s | 7.405856 | 7.323177 | −0.082679 |
| BA | Pressure CPU, s | 7.360265 | 7.340775 | −0.019490 |
| AB | Load peak RSS, bytes | 1,233,223,680 | 1,244,266,496 | +11,042,816 |
| BA | Load peak RSS, bytes | 1,239,531,520 | 1,241,071,616 | +1,540,096 |
| AB | Filtered traversal C4 p95, ms | 0.768 | 5.997 | +5.229 |
| BA | Filtered traversal C4 p95, ms | 1.068 | 1.107 | +0.038 |
| AB | Equality C4 p95, ms | 7.805 | 12.436 | +4.631 |
| BA | Equality C4 p95, ms | 11.768 | 11.665 | −0.103 |

Both load CPU deltas are favorable, with a small and order-sensitive magnitude. Both peak RSS increases stay under 1% in loading and under 5% in the other phases. The larger AB query tails did not recur in BA. Keep the candidate isolated with both observations. This increment does not establish a cumulative loading pass or a general latency improvement. Construction did not run. Evidence is under `/private/tmp/graphite-macos-real64-11e/fused-dense-registration/`.

### Dense registration stage breakdown after Attempt 118

The isolated diagnostic binary `87dc4754a` adds thread CPU clocks around registry stages. The replay used the same 64 fresh compact graphs in both arms, with exact source `d6042194a` as the uninstrumented comparison and eight Rayon workers per arm. It matched 9,198 complete responses and passed all eight existing checks. Each stage below has 64 observations. Nested rows are included in the checked adjacency total. All figures are registering-thread CPU, excluding work on other threads.

| Stage | CPU, s |
| --- | ---: |
| Graph load | 1.164230 |
| Content fingerprint | 1.236917 |
| Checked adjacency total | 0.659541 |
| ↳ Build physical frame directory | 0.151816 |
| ↳ Finish ordered posting inventory | 0.001511 |
| ↳ Validate frame boundaries and bodies | 0.423239 |
| ↳ Check CSR rows and targets | 0.077397 |

With the comparison already fused into directory construction, the remaining inventory phase uses about 1.5 ms across all graphs. Frame validation accounts for 64% of checked-adjacency CPU on the registering thread. The `frame-framing` timer includes frame lookup, callbacks, and updates to proof words. It does not isolate those components. The metadata-only inventory counts 2,617,587,789 bytes across candidate files included in the directory fingerprint and 2,270,292,158 bytes in the corresponding main inputs, using the same exclusions. This describes work in the path, without attributing the process CPU difference to hashing. The instrumentation added 0.082 s in the observed whole-process loading comparison, so it is diagnostic evidence. The original stderr and `phase-summary.json` are under `/private/tmp/graphite-macos-real64-11e/current-load-breakdown/`.

## Attempt 119 — specialize generated structural framing without reference resolution (2026-12-05)

**Attribution.** A native 1 ms stack sample of the diagnostic server covered startup and the subsequent replay on the same 64 graphs. In the registering thread, the exact registration call site showed 192 samples under generated field validation and 26 under the final per-frame control callback. The former included repeated method and string-ID helpers. Disassembly identified the release atomic update separately, but grouped direct samples do not resolve its exclusive cost. The sampled replay also passed all eight checks and matched 9,198 complete responses. Results are under `/private/tmp/graphite-macos-real64-11e/current-load-breakdown/` in `registration.sample.txt` and `SAMPLE/`.

**Hypothesis.** Select compile-time reference resolution once per record so structural validation can compile out unused lookups in all generated field handlers. The same node and value definitions generate both specializations. Record extent checks, error handling, version rules, per-record cancellation checkpoints, and atomic framing publication are unchanged. Strict projection still applies its element limits. Exact source `9012c10b5` passed generated-file checking, strict Storage library Clippy and 380 Storage library tests, including reference batches, cancellation, corrupt domains, and existing legacy behavior.

Both uninstrumented orders ran natively on macOS arm64 with matched eight-worker pools and exactly the same 64 compact graphs. Each matched 9,198 complete responses and passed all eight scope, correctness, recovery and host OOM checks.

| Pair | Measurement | Parent `d6042194a` | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.458476 | 4.442927 | −0.015549 |
| BA | Load CPU, s | 4.477441 | 4.468235 | −0.009206 |
| AB | First-use CPU, s | 1.186452 | 1.195005 | +0.008553 |
| BA | First-use CPU, s | 1.185730 | 1.196976 | +0.011246 |
| AB | Pressure CPU, s | 7.343097 | 7.418250 | +0.075153 |
| BA | Pressure CPU, s | 7.449576 | 7.358187 | −0.091389 |
| AB | Relationship histogram C4 p95, ms | 17.910 | 18.399 | +0.488 |
| BA | Relationship histogram C4 p95, ms | 18.865 | 34.176 | +15.311 |
| AB | Filtered traversal C4 p95, ms | 0.798 | 1.088 | +0.290 |
| BA | Filtered traversal C4 p95, ms | 1.539 | 4.798 | +3.259 |

All six observed peak RSS changes and all phase CPU deltas are within the relative 5% ceiling for the incremental comparison. Query latency is mixed and remains open. Loading wall time is 3.488 → 3.861 s and 3.501 → 3.435 s at registry readiness. Construction did not run.

A separate diagnostic pair used identical instrumentation in both binaries (`87dc4754a` and `45eb1fcdb`), with 64 observations per phase and 9,198 matched complete responses. Registration thread CPU for frame validation fell from 0.420493 to 0.368057 s (−0.052436 s, −12.47%) and inclusive checked-adjacency CPU fell from 0.641048 to 0.597300 s. Whole-process loading CPU moved from 4.413660 to 4.397209 s in that run. The diagnostic confirms targeted savings and the uninstrumented pairs show a small positive total CPU direction. Keep the specialization isolated while tracking the measured query tail and unresolved cumulative loading threshold. Source and output are under `/private/tmp/graphite-macos-real64-11e/specialize-frame-walker/` and `/private/tmp/graphite-macos-real64-11e/specialized-load-breakdown/`.

## Attempt 120 — decode short gamma values from one bit window (2026-12-05)

**Hypothesis.** The current native startup sample shows gamma decoding and byte-window copies within both BVGraph offset loading and forward CSR decoding. For the nonzero codes whose unary prefix and payload fit in one 64-bit window, consume the complete code from that peek. Zero keeps its existing bit test. Wider codes and missing unary terminators retain the existing fallback. This changes neither persisted data nor validation.

**Correctness.** Exact source `5ba69e32b` passed strict Storage library Clippy and 381 Storage library tests. The targeted test compares both paths at all bit alignments, around the 31/32-leading-zero boundary, through 63, after empty input, and with a truncated payload. The initial test fixture incorrectly encoded the two-bit-prefix boundary and expected a terminator where it had removed it. Its debug run failed with an overflow in the test's reference expression. The corrected fixture generates the intended prefix as part of value + 1. The production change was unchanged. Both uninstrumented macOS arm64 pairs used the same 64 saved compact graphs and eight workers per arm. Each matched 9,198 complete responses and passed all eight checks.

| Pair | Measurement | Parent `9012c10b5` | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.437826 | 4.370943 | −0.066883 |
| BA | Load CPU, s | 4.447715 | 4.356982 | −0.090733 |
| AB | First-use CPU, s | 1.206753 | 1.206203 | −0.000550 |
| BA | First-use CPU, s | 1.224588 | 1.222023 | −0.002565 |
| AB | Pressure CPU, s | 7.414008 | 7.361099 | −0.052909 |
| BA | Pressure CPU, s | 7.382178 | 7.733998 | +0.351820 |
| BA | Group Count C4 p95, ms | 42.689 | 54.485 | +11.796 |
| BA | WITH aggregation C4 p95, ms | 43.441 | 54.809 | +11.369 |

All measured peak RSS changes stay within 5%. Registry-ready wall time moved from 3.475 to 3.817 s in AB and 3.482 to 3.466 s in BA. The larger query changes appear in BA, whose pressure CPU increased 4.77%. *Graph::load* drops the compressed decoder after building the resident CSR; the measured tail remains an observation and this comparison cannot assign its cause. Keep the repeatable loading CPU increment isolated. Cumulative loading, query latency and construction remain open. Evidence is under `/private/tmp/graphite-macos-real64-11e/gamma-single-lookahead/`.

A separate source and input inventory audit found all 64 current graphs use GTY05. The later declared-table reads hash 74,534,176 bytes of types, 156,435,264 bytes of metadata and 105,232,898 bytes of strings, for a possible overlap of 336,202,338 bytes with registration fingerprinting. The first type binding hashes the type component separately as well. These are bytes, not verified removable CPU. Captured inode identity alone does not bind later bytes to an earlier decoded arena. No digest caching change is part of this attempt.

### Current mixed-load WITH attribution after Attempt 120

The instrumented baseline `cafa5c813` is derived from main `b197eef15`. The instrumented candidate `468fea521` is derived from local review revision `26fd3a867`, with the same product source as `b0b98bddd`. Each arm read its own saved output for the same 64 input shards, at eight Rayon workers. Both orders passed all eight checks and matched 9,198 complete typed responses. The values below come from the actual complete-response p95 request in each arm, within the 20-repeat C4 mix.

| Order | Arm | Complete response, ms | Executor elapsed, ms | Executor owner CPU, ms | Bounded group work before output rows, ms | Winner rows with provenance, ms | Response construction, ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| AB | main | 43.185 | 42.796 | 42.406 | 41.283 | 1.464 | 0.115 |
| AB | candidate | 42.898 | 42.377 | 42.312 | 40.995 | 1.337 | 0.107 |
| BA | main | 42.827 | 42.355 | 42.259 | 40.909 | 1.418 | 0.105 |
| BA | candidate | 45.147 | 44.524 | 44.049 | 43.124 | 1.338 | 0.111 |

The group column sums only the two differently placed diagnostic markers around the bounded-group phase. The outer WITH admission remains outside that sum and accounted for 0.005–0.031 ms in these four requests. The AB p95 gap from the uninstrumented cumulative pair did not recur. In BA, most of the additional time appears inside the bounded aggregation before rows. Successful grouping already has the list of sources that contribute to each string, but row construction separately resolves the selected text in each source dictionary to recover its provenance. The row phase is large enough to measure as an isolated optimization, although it does not explain the difference between the two executors. Raw typed responses, header receipts and the independent phase calculation are under `/private/tmp/graphite-macos-real64-11e/latest-with-attribution/`.

## Attempt 121 — retain contributing sources during bounded CallSite grouping (2026-12-05)

**Hypothesis.** The old group row builder rechecks every certified source dictionary for each selected text. Carry a contributor bitmap while aggregating an unbudgeted cross-graph query that fits a word. Construct provenance with the existing sorted/deduplicated insertion for every set source. Keep the original proof admission, aggregation, row rank, exact graph IDs, cancellation at the rows and each contributing source, and final check. Budgeted requests and requests above 64 sources use the existing lookups. The group and winner structures grow, so the aggregation cost is part of the comparison.

**Correctness.** Exact candidate `ca281cb69` passed 11 bounded grouping tests and strict Cypher library Clippy. The targeted 64/65 case checks the last source bit and the larger-input fallback against the generic aggregation. Existing checks retain duplicate source IDs, selected-member integrity, ties, count thresholds, Unicode, and both direct and ancestor work budgets. The paired macOS arm64 runs used eight workers and the exact same 64 saved compact inputs, with 9,198 matched complete responses and all eight checks passing in each order.

| Order | Query | C4 p50, parent → candidate (ms) | C4 p95, parent → candidate (ms) | C1 p95, parent → candidate (ms) |
| --- | --- | ---: | ---: | ---: |
| AB | WITH aggregation | 41.420 → 41.027 | 43.421 → 43.316 | 32.790 → 32.313 |
| BA | WITH aggregation | 41.589 → 40.396 | 43.128 → 45.540 | 31.768 → 32.862 |
| AB | Group Count | 42.601 → 42.743 | 43.486 → 44.414 | 31.483 → 30.926 |
| BA | Group Count | 42.092 → 41.524 | 43.969 → 45.061 | 31.837 → 32.228 |

Load CPU moved from 4.552 to 4.380 s and from 4.342 to 4.390 s. First-use CPU moved from 1.212 to 1.153 s and from 1.225 to 1.209 s. Pressure CPU moved from 7.418 to 7.401 s and from 7.421 to 7.356 s. All six phase RSS comparisons meet the 5% limit, with pressure peak RSS increasing 12,730,368 and 6,733,824 bytes. Construction did not run.

**Matched diagnostic.** A separate AB replay used the same timestamps in substrate `468fea521` and `4e62dddde`. The historical tracing patch initially conflicted at the new setup line; it was resolved by placing the merge timer before bitmap setup in the candidate, at the same boundary used by the parent. Both binaries read the same 64 graphs and again matched 9,198 complete responses. For WITH at C4 p95, the winner row phase fell from 1.274 to 0.116 ms, while the preceding grouping and selection phase rose from 41.504 to 42.515 ms. The corresponding median phase times were 1.323 → 0.119 ms and 39.064 → 41.208 ms. For Group Count at C4 p95, winner rows went from 1.024 to 0.064 ms while the preceding phase went from 41.707 to 43.822 ms. These are diagnostic, nearest-rank request observations and independently computed phase medians. The mix does not establish that structure footprint alone caused the rise.

The provenance work is removed as intended, but the improvement does not establish an end-to-end p95 gain. Keep the variant isolated for the measured phase and WITH p50 gains, with the aggregation tradeoff and Group Count tail still open. The local review product tree remains unchanged. Inputs, raw receipts, and independent comparisons are under `/private/tmp/graphite-macos-real64-11e/group-source-provenance/` and `/private/tmp/graphite-macos-real64-11e/group-source-provenance-attribution/`.

## Attempt 122 — use engine source ordinals in bounded group ranks (2026-12-05)

**Hypothesis.** Attempt 121 added a contributor word to every group and winner. Use the engine's existing 32-bit source ordinal in the existing rank. Retain the initial cancellation check and decline the optimization before narrowing any unrepresentable ordinal. On native arm64 the group returns from 32 to 24 bytes and the selection tuple returns from 56 to 48 bytes. These are compiler layout measurements, independent of allocator RSS. Membership, rank comparison, counts, provenance, and budget handling are unchanged.

The first test build lacked the explicit source-index import. The corrected exact candidate `c49585552` passed all 11 bounded grouping tests and strict Cypher library Clippy. Both replay orders compared the uninstrumented candidate with `ca281cb69` on the same 64 saved graphs, at eight Rayon workers in each arm. Each passed all eight checks and matched 9,198 complete typed responses.

| Order | Query | C4 p50, parent → candidate (ms) | C4 p95, parent → candidate (ms) | C1 p95, parent → candidate (ms) |
| --- | --- | ---: | ---: | ---: |
| AB | WITH aggregation | 40.558 → 41.786 | 43.046 → 43.650 | 37.232 → 32.491 |
| BA | WITH aggregation | 40.863 → 40.616 | 43.727 → 42.574 | 35.937 → 32.858 |
| AB | Group Count | 41.364 → 40.924 | 42.759 → 44.961 | 30.753 → 30.151 |
| BA | Group Count | 41.456 → 40.909 | 43.386 → 45.620 | 31.261 → 33.560 |

Load CPU changed by +0.013/−0.008 s, first-use CPU by +0.043/−0.015 s, and pressure CPU by +0.180/−0.030 s. All six RSS comparisons and all incremental CPU comparisons meet 5%. Peak pressure RSS fell by 2,818,048 and 9,420,800 bytes. Construction did not run. The layout change restores the old structure footprint and shows repeatable C1 WITH p95 and C4 Group Count p50 benefits in these pairs. It leaves the C4 Group Count tail worse and does not establish an end-to-end recovery. Keep isolated alongside Attempt 121. Evidence is under `/private/tmp/graphite-macos-real64-11e/group-compact-rank/`.

## Attempt 123 — decode short Zeta(3) residuals from one bit window (2026-12-05)

**Hypothesis.** The current 64 graph artifacts use the default BVGraph compression flags and `zetak=3`. For prefix lengths below 16, read the prefix, payload and optional final bit of a Zeta(3) code from one 64-bit window. Longer prefixes and codes with another parameter use the generic decoder. The persisted representation, zero-padding behavior, and graph validation are unchanged. This extends the one-window observation of Attempt 120 to the default residual code.

**Correctness.** Exact `f4e121e20` passed strict Storage library Clippy and 382 Storage tests, with the explicitly fixture-gated full corpus test reported as ignored. The new differential case checks all bit alignments, both payload lengths, the 15/16 prefix boundary, next-code alignment, truncated payloads and empty input. Independent source review confirmed the formulas and fallback. Both uninstrumented macOS arm64 orders compared the candidate with `b0b98bddd` on the same 64 saved graphs. Each used eight workers per arm, matched 9,198 complete responses and passed all eight checks.

| Pair | Measurement | Parent | Candidate | Absolute change |
| --- | --- | ---: | ---: | ---: |
| AB | Load CPU, s | 4.451930 | 4.289028 | −0.162902 |
| BA | Load CPU, s | 4.312970 | 4.247144 | −0.065826 |
| AB | First-use CPU, s | 1.208307 | 1.182870 | −0.025437 |
| BA | First-use CPU, s | 1.204444 | 1.194129 | −0.010315 |
| AB | Pressure CPU, s | 7.332088 | 7.381909 | +0.049821 |
| BA | Pressure CPU, s | 7.437985 | 7.405561 | −0.032424 |
| AB | WITH aggregation C4 p50 / p95, ms | 40.531 / 42.691 | 41.286 / 43.794 | +0.755 / +1.103 |
| BA | WITH aggregation C4 p50 / p95, ms | 41.438 / 43.810 | 42.455 / 44.708 | +1.017 / +0.898 |
| AB | Relationship histogram C4 p95, ms | 17.763 | 18.535 | +0.772 |
| BA | Relationship histogram C4 p95, ms | 18.432 | 33.894 | +15.462 |

All six peak RSS comparisons meet 5%. Registry-ready wall time moved from 4.764 to 3.697 s in AB and from 3.400 to 3.405 s in BA. The changed bit reader runs during loading, before the server retains the decoded CSR. The paired query observations do not establish an overhead mechanism in the bit decoder. Retain the repeatable loading CPU savings in the isolated candidate, with measured query latency differences still open. Construction was not measured. The uninstrumented runs and exact source are under `/private/tmp/graphite-macos-real64-11e/zeta3-single-window/`.

### Current bounded grouping stack attribution after Attempt 123

On native macOS arm64, the same 64 source shards and eight Rayon workers were used for main `b197eef15` and the isolated Zeta(3) candidate `f4e121e20`, each reading its own saved output. The replay used the standard 73-case catalogue and C4 workload. The sampler attached to each server after the harness created its pressure directory. The three-second stack windows can include adjacent work. The table includes only stacks under the bounded CallSite grouping function. A sample here can reflect a scheduled or waiting thread. These are not exclusive CPU-time estimates. The replay matched 9,198 complete responses and passed all eight checks.

| Stack attribution | Main samples | Candidate samples |
| --- | ---: | ---: |
| Bounded grouping, all descendants | 1,228 | 1,157 |
| Table reserve and rehash, including descendants | 422 | 392 |
| SipHash write under reserve/rehash | 302 | 246 |
| SipHash write outside reserve/rehash | 266 | 249 |
| Executor tick at the leaf | 2 | 18 |

Hash table growth and the string hashes underneath it account for 392 of 1,157 candidate grouping samples. The executor-tick row describes only directly identified leaf samples and does not measure inlined polling. Every certified source has an exact distinct-bucket count for the selected property. The largest source's count is a lower bound on the global distinct count, so the existing randomized table can reserve that capacity without an upper-bound allocation based on total postings. This observation motivates the next isolated experiment. Exact traces and scripts are under `/private/tmp/graphite-macos-real64-11e/current-grouping-profile/`.

## Attempt 124 — reserve from certified per-source group cardinality (2026-12-05)

**Hypothesis.** In unbudgeted cross-graph grouping, use the largest certified source's posting-group count as the initial randomized HashMap capacity. This is a lower bound on eventual global distinct text count after validation establishes sorted, unique dictionary text and one nonempty run per used SID. A failed early reservation leaves gradual growth available. The exact key, hash function, encounter rank, control calls, and the budgeted algorithm are unchanged.

Exact `6c3fa3986` passed 10 focused bounded grouping tests and strict Storage and Cypher library Clippy. Both native pairs compared it with `f4e121e20`, at eight Rayon workers per arm, on the same 64 saved compact inputs. Each passed all eight checks and matched 9,198 complete responses.

| Pair | Query | C4 p50, parent → candidate (ms) | C4 p95, parent → candidate (ms) | C1 p95, parent → candidate (ms) |
| --- | --- | ---: | ---: | ---: |
| AB | WITH aggregation | 41.728 → 40.671 | 43.129 → 44.159 | 32.748 → 32.635 |
| BA | WITH aggregation | 40.870 → 40.468 | 43.629 → 47.323 | 32.262 → 31.426 |
| AB | Group Count | 42.418 → 40.869 | 43.390 → 42.555 | 31.586 → 32.479 |
| BA | Group Count | 41.118 → 41.096 | 47.514 → 42.837 | 32.272 → 40.140 |

Load CPU moved from 4.272 to 4.323 s and from 4.271 to 4.336 s. First-use CPU moved from 1.195 to 1.223 s and from 1.208 to 1.223 s. Pressure CPU moved from 7.463 to 7.454 s and from 7.400 to 7.409 s. All six RSS comparisons meet the 5% limit. Group Count C4 p95 improves in both orders, while WITH C4 p95 and Group Count C1 p95 rise in both. Keep the repeatable Group Count C4 observation isolated. The review product does not include the reservation and the experiment does not demonstrate a general grouping or cumulative acceptance improvement. Evidence is under `/private/tmp/graphite-macos-real64-11e/group-initial-capacity/`.

## Attempt 125 — reuse keyed hashes when the grouping table grows (2026-12-05)

**Hypothesis.** Attempt 124 showed conflicting tails with a reservation. Current samples show that much of the growth cost is hashing already inserted text. For unbudgeted cross-graph grouping, store the full hash from a fresh standard randomized seed and give table growth that stored value. Equality still compares full text after the hash check. Retain the original HashMap path for direct and inherited budgets, plus unrepresentable source ordinals, and retain the original ordered merge selection elsewhere. The shared header visitor preserves source checks, the same per-header ticks, positive run counts, checked additions, first encounter rank, and output provenance. The compact rank keeps the native arm64 bucket at 40 bytes, the previous key/value bucket size. The direct dependency uses the hashbrown 0.17.1 package already locked by Storage, with the same features as the parent.

Exact `8cc193791` passed 11 bounded grouping tests and strict Cypher library Clippy. The added test forces128 distinct texts to collide through growth and verifies their counts and first ranks. The first test build exposed a dropped-owner lifetime in that fixture. After correcting declaration order, a preliminary build with a crate-wide inlining feature was interrupted before any benchmark and the feature was removed to preserve the existing comparison feature set. The final source and successful test logs reflect the original feature set.

Each uninstrumented pair used the same 64 compact graphs and eight Rayon workers in both arms, with `f4e121e20` as parent. Both pairs passed all eight checks and matched 9,198 complete typed responses.

| Pair | Query | C4 p50, parent → candidate (ms) | C4 p95, parent → candidate (ms) | C1 p95, parent → candidate (ms) |
| --- | --- | ---: | ---: | ---: |
| AB | WITH aggregation | 41.241 → 28.155 | 44.001 → 29.714 | 36.043 → 24.564 |
| BA | WITH aggregation | 40.247 → 27.943 | 43.225 → 29.835 | 37.657 → 23.467 |
| AB | Group Count | 41.791 → 29.120 | 43.961 → 30.794 | 38.105 → 22.045 |
| BA | Group Count | 41.617 → 28.828 | 43.311 → 30.083 | 32.938 → 23.346 |
| AB | Relationship histogram | 17.699 → 18.157 | 18.169 → 34.703 | 17.956 → 18.542 |
| BA | Relationship histogram | 18.148 → 18.191 | 19.775 → 34.698 | 18.600 → 19.336 |

Pressure CPU fell from 7.398 to 6.961 s and from 7.403 to 6.935 s. Loading CPU moved from 4.276 to 4.375 s and from 4.285 to 4.338 s. First-use CPU moved from 1.180 to 1.204 s and from 1.243 to 1.214 s. All six RSS comparisons met 5%. The targeted grouping gains repeat. Relationship histogram has a separate mixed-load p95 rise in both orders while its isolated p95 and concurrent median nearly hold. These comparisons do not establish its cause. Keep the verified grouping gains in the isolated candidate and track the histogram separately. Construction did not run. Evidence is under `/private/tmp/graphite-macos-real64-11e/group-prehashed-growth/`.

### Relationship histogram worker attribution after Attempt 125

The native diagnostic pair uses main `b197eef15` and the isolated `8cc193791` candidate, each reading its own saved output for the same 64 input shards. The instrumented revisions are `46beaf128` and `dda39ab59`. Both orders explicitly use eight Rayon workers per arm. Each matched 9,198 complete typed responses and passed all eight checks. The rows below use the C4 sample ranked at complete-response p95 in each arm. Worker CPU is the sum of per-source thread CPU, so it can exceed elapsed time.

| Order | Arm | Complete response, ms | Joined scan elapsed, ms | Order checks and rank preparation worker CPU, ms | Edge sweep plus slot sorting worker CPU, ms | Row materialization, ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| AB | main | 18.447 | 17.292 | 5.709 | 120.514 | 0.382 |
| AB | candidate | 34.602 | 33.173 | 6.130 | 119.153 | 0.389 |
| BA | main | 19.578 | 18.334 | 6.262 | 130.497 | 0.392 |
| BA | candidate | 33.994 | 32.564 | 5.749 | 115.926 | 0.383 |

The isolated histogram p95 is 18.160 → 17.916 ms and 18.397 → 18.139 ms. In pressure the candidate's elapsed join grows by 15.881 and 14.230 ms while the combined worker CPU is lower in both orders. Dispatch stays under 0.01 ms, HTTP response construction under 0.15 ms, and read-through-EOF time after headers under 0.06 ms at these ranks. The trace localizes the added latency to the concurrent scan interval. It does not separate queue wait from interruption or scheduling of the Rayon workers.

The existing uninstrumented cumulative receipts show that the three requests at 34–35 ms overlap the workload's outgoing wildcard `count(*)` for roughly 17–18 ms. In BA the 19.822 ms baseline sample has no comparable overlap with that request. The histogram and outgoing count both run `MATCH (a)-[r]->(b)`; only the weighted projection differs. A reusable completed outgoing partition is therefore a larger target than bypassing the 5–6 ms of aggregate worker CPU spent on posting order checks. The two setup failures were in the diagnostic setup, before the compared server replays. The main closure has a different parameter list, and the sequential build wrapper also initially constructed the candidate log path relative to the baseline worktree. Both were corrected. Raw annotated headers and independent summaries are under `/private/tmp/graphite-macos-real64-11e/histogram-phase/`.

## Attempt 126 — reuse outgoing edge partitions across queries (2026-12-05)

**Hypothesis.** The relationship histogram and outgoing wildcard count run the same unrestricted directed pattern on the same graph generation. Keeping the completed partition at that generation removes the repeated scan while each query still calculates its own projection, filters, and provenance.

The candidate `441ec9e09f11aab015da311e113e89f7b2a768f3` memoizes sorted edge slots with counts and original encounter IDs after the complete outgoing scan and a cancellation checkpoint. A request may reuse the slots only for an unrestricted outgoing one-hop scan across all endpoint tags, with a matching immutable graph owner and without a direct or inherited work budget. Existing checked adjacency and row materialization still run. Filtered and incoming scans, budgeted requests, and executions without a bound generation use the existing path. Concurrent cold requests may finish separate scans, and publication retains the first complete result.

Strict Cypher library Clippy and all 39 partition tests passed with this product code. The final commit strengthens the work-budget test by priming a deliberately empty warm value for a graph with edges. That test also passed on the final commit and verified that both direct and inherited budgets bypass the cache and give the ordinary results. The partition tests exercise same-generation count and histogram reuse, query-specific graph provenance, graph-generation isolation, malformed or incomplete scans, cancellation and retry, and older graphs with unsorted node order.

### Incremental comparison

Both arms ran as native arm64 macOS processes on this workstation, using the same 64 real compact graphs and eight Rayon workers each. The parent is `8cc1937912603a583fe749acb1f788477ee23d40`. Each pair matched 9,198 complete typed responses and passed the controller's correctness and recovery checks. The target requests in each arm span all 64 graphs. The C4 mix uses 20 samples per case and the C1 pass uses 40. The latency table uses nearest-rank p50 and p95 with complete response consumption.

| Order | Query | C4 p50, parent → candidate (ms) | C4 p95, parent → candidate (ms) | C1 p95, parent → candidate (ms) |
| --- | --- | ---: | ---: | ---: |
| AB | Relationship histogram | 18.651 → 1.393 | 34.305 → 1.675 | 17.818 → 1.360 |
| BA | Relationship histogram | 18.138 → 1.321 | 35.666 → 1.849 | 21.665 → 1.387 |
| AB | Outgoing wildcard count | 17.323 → 0.963 | 18.065 → 1.061 | 17.372 → 0.921 |
| BA | Outgoing wildcard count | 17.674 → 0.875 | 18.470 → 1.119 | 18.164 → 0.962 |

Pressure CPU moved from 6.903 to 1.804 s and from 6.900 to 1.781 s. First-use CPU moved from 1.201 to 1.024 s and from 1.202 to 1.065 s. Load CPU moved from 4.396 to 4.279 s and from 4.363 to 4.303 s. The largest peak process RSS increase was about 0.30% across the six comparisons. The target reductions repeat across both orders. Several shorter queries still have higher p95, including the label count, whose largest absolute increase is 0.496 ms. Keep the repeatable outgoing-partition improvement in the isolated cumulative candidate. The raw local runs, environment receipts, and response audits are under `/private/tmp/graphite-macos-real64-11e/wildcard-hop-slots/`.

### Cumulative comparison against main

The same workstation and replay protocol compared `b197eef158305f53346cbc88ab5ab679edb3c870` with the exact candidate. Each arm read its own persisted format from the same 64 source inputs. Each order again matched 9,198 complete typed responses and passed the controller's correctness and recovery checks. The raw host-OOM receipt has no kernel counters on macOS. This run observed successful server completion and recovery, and leaves the hosted OOM gate independent.

| Order | Query | C4 p50, main → candidate (ms) | C4 p95, main → candidate (ms) | C1 p95, main → candidate (ms) |
| --- | --- | ---: | ---: | ---: |
| AB | Relationship histogram | 18.189 → 1.338 | 18.645 → 1.564 | 18.659 → 1.458 |
| BA | Relationship histogram | 18.359 → 1.316 | 21.299 → 1.592 | 20.194 → 1.576 |
| AB | Outgoing wildcard count | 17.662 → 0.907 | 17.855 → 1.088 | 18.053 → 1.005 |
| BA | Outgoing wildcard count | 17.816 → 0.886 | 20.807 → 1.126 | 18.182 → 1.102 |
| AB | WITH aggregation | 41.140 → 25.936 | 42.524 → 26.808 | 32.609 → 23.284 |
| BA | WITH aggregation | 39.473 → 26.836 | 44.089 → 27.741 | 30.992 → 24.657 |
| AB | Group Count | 40.695 → 25.607 | 43.179 → 26.753 | 30.247 → 21.913 |
| BA | Group Count | 40.135 → 25.721 | 43.154 → 27.470 | 31.279 → 24.397 |

| Order | Load CPU (s) | First-use CPU (s) | C4 pressure CPU (s) | Largest phase peak RSS increase |
| --- | ---: | ---: | ---: | ---: |
| AB | 3.796 → 4.366 (+15.02%) | 1.292 → 1.078 (−16.56%) | 7.650 → 1.776 (−76.78%) | +3.50% |
| BA | 3.788 → 4.374 (+15.45%) | 1.286 → 1.059 (−17.62%) | 7.661 → 1.845 (−75.92%) | +4.25% |

C4 end-to-end elapsed was 1,101.196 → 718.780 ms and 1,486.679 → 1,005.929 ms. Startup through complete first use was 4,366.535 → 4,510.151 ms and 4,442.599 → 3,761.774 ms. The targeted query gains persist against main. Each order still has 16 higher per-case C4 p95 values, with maximum absolute increases of 0.172 ms and 0.512 ms. Load CPU remains above the independent 5% limit in both orders. First-use and pressure CPU and all six phase RSS comparisons meet their limits. Construction and save were outside this replay. Cumulative acceptance remains open, and the cache is retained in the isolated candidate. The exact receipts and raw requests are under `/private/tmp/graphite-macos-real64-11e/wildcard-hop-slots/cumulative/`.

### Native startup CPU attribution after Attempt 126

Compared instrumented revisions `f7fa4e289` from main `b197eef15` and `db189adb2` from candidate `441ec9e09` on native arm64 macOS. Each graph had the same source shard across arms, read from its own persisted format. Both accepted diagnostic orders used eight Rayon workers per arm, matched 9,198 complete typed responses, and passed all eight controller checks. The initial AB run produced exact responses but failed the product-identity check because the two instrumented binaries lacked source receipt sidecars. That result is retained. The repeated AB and BA bind the exact committed Git objects and source trees in separate binary directories. Neither measurement substitutes for the uninstrumented cumulative comparison.

The values below are sums of thread CPU over the 64 graphs, except the declared-type worker, whose lifetime is recorded once. The parent Graph::load interval overlaps child phases and is excluded from the table. Thread intervals do not include scheduling wait or unrelated concurrent CPU.

| Loading phase | AB main (s) | AB candidate (s) | BA main (s) | BA candidate (s) |
| --- | ---: | ---: | ---: | ---: |
| BVGraph open and decoded offsets | 0.169 | 0.143 | 0.159 | 0.143 |
| String table load | 0.355 | 0.421 | 0.355 | 0.430 |
| Forward CSR | 0.836 | 0.715 | 0.833 | 0.725 |
| Reverse CSR | 0.093 | 0.092 | 0.092 | 0.092 |
| Metadata parse | 0.117 | 0.121 | 0.119 | 0.121 |
| Declared-type binding | 0.036 | 0.036 | 0.037 | 0.035 |
| Graph fingerprint | 1.119 | 1.186 | 1.104 | 1.205 |
| Checked adjacency admission | — | 0.586 | — | 0.601 |
| Declared-type preloading worker | 0.820 | 0.801 | 0.815 | 0.811 |

Adjacency admission is the largest candidate-specific cost. The fingerprint plus string-table phase also grows in both comparisons. The forward decoder already saves 0.109–0.121 s even though it remains a sizable shared cost. The total thread time of BVGraph open plus reverse CSR is 0.235–0.236 s in the candidate, smaller than the remaining whole-process excess above the 5% allowance. The instrumentation cannot establish potential savings within an individual phase. Receipts, full responses, instrumented source and exact phase sums are under `/private/tmp/graphite-macos-real64-11e/startup-cpu-current/`.

## Attempt 127 — write residual-only BVGraph rows directly (2026-12-05)

The forward CSR phase is a sizable shared loading cost. When an internal sequential decoder row has no copied or interval edges, decode its residuals into the existing output buffer. The row no longer needs a residual vector or a merge. The public random-access decoder and all mixed rows retain their previous path. The CSR loader still discards unsuccessful construction and checks the same target, count, label and offset contracts.

Exact `7f1a9443217178233fa7c7b8b41d9615790d60cf` passed 382 Storage library tests and strict Storage library Clippy. The separate production-fact corpus unit test explicitly requires two JVM manifests and remained ignored. Decoder coverage uses independent expected rows, copied and interval mixtures, duplicate edges, zero-window inputs, and malformed or truncated streams. The production native replay then ran both arms as local arm64 macOS processes with eight workers and the same 64 saved graphs. Both orders passed all eight controller checks and matched 9,198 complete typed responses per pair.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s | Largest phase peak RSS increase |
| --- | ---: | ---: | ---: | ---: |
| AB | 4.402 → 4.207 (−4.42%) | 1.044 → 1.061 (+1.71%) | 1.794 → 1.790 (−0.18%) | +0.40% |
| BA | 4.280 → 4.187 (−2.17%) | 1.047 → 1.125 (+7.48%) | 1.758 → 1.747 (−0.61%) | +0.42% |

These comparisons use isolated parent `441ec9e09`. Registry readiness was 4,223.482 → 3,578.666 ms and 3,361.386 → 3,373.658 ms. The largest C4 p95 increases were 0.776 ms in AB and 0.234 ms in BA. The loading CPU increment repeats. The first-use observation exceeds 5% relative to the local parent in BA, so preserve it and use the direct main comparison for the cumulative resource decision. The measurements do not isolate a cause for the first-use increase. The decoder is dropped before the query phase. Logs are under `/private/tmp/graphite-macos-real64-11e/bvgraph-residual-only/`.

### Cumulative comparison against main

Exact candidate `7f1a94432` and main `b197eef15` ran the same protocol using their own saved outputs from the same 64 sources. All eight controller checks passed and 9,198 complete typed responses matched in each order. The macOS replay verifies process completion and recovery. Linux host-OOM counters are outside this local evidence.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load CPU, s | 3.766 → 4.185 (+11.13%) | 3.614 → 4.151 (+14.85%) |
| First-use CPU, s | 1.255 → 1.060 (−15.53%) | 1.262 → 1.066 (−15.53%) |
| Pressure CPU, s | 7.679 → 1.789 (−76.71%) | 7.608 → 1.750 (−76.99%) |
| Relationship histogram C4 p50 / p95, ms | 18.120 / 18.712 → 1.412 / 1.549 | 18.287 / 25.190 → 1.369 / 1.832 |
| Outgoing wildcard count C4 p50 / p95, ms | 17.701 / 18.131 → 0.962 / 1.356 | 17.808 / 18.647 → 0.916 / 1.348 |
| WITH aggregation C4 p50 / p95, ms | 41.140 / 43.108 → 26.462 / 27.821 | 39.792 / 42.919 → 26.048 / 27.310 |
| Group Count C4 p50 / p95, ms | 40.499 / 42.958 → 25.931 / 27.374 | 40.259 / 41.864 → 25.556 / 26.257 |

All six peak RSS comparisons meet the independent ceiling. The largest increases are +4.05% and +4.78% in the loading phase. Pressure elapsed time moves from 1,099.888 to 736.559 ms and from 1,171.478 to 732.948 ms. Relative to main, loading CPU still exceeds the allowance by 0.231 and 0.356 s. Some C4 p95 values rise, with maximum increases of 0.274 and 0.386 ms in the two orders. Construction and save were outside this run. Keep the verified decoder improvement in the isolated candidate. The cumulative evidence is under `/private/tmp/graphite-macos-real64-11e/bvgraph-residual-only/cumulative/`.

A bounded inventory read of the 64 candidate type-index directories found 19,438,099 postings. Only 1,386,017 (7.13%) belong to fixed-width layouts in the authoritative legacy schema. LocalVariable and CallSite alone account for 15,123,830 (77.81%). This counts typed postings, rather than establishing a CPU split or proving that postings match frames. It favors examining the variable-length method-bearing frame validation and its repeated range checks before adding a special case for fixed-width nodes. The raw counts and layout classification are in `/private/tmp/graphite-macos-real64-11e/startup-cpu-current/frame-kind-inventory.json`.

## Attempt 128 — check legacy method descriptor bounds together (2026-12-05)

The current 64-graph corpus is dominated by LocalVariable and CallSite postings, both carrying variable-length method descriptors. The structural legacy walker now checks the two leading IDs and the parameter count as a single header, then checks the parameters and required return ID as one range. It commits the cursor on success. On failure the original walker produces the same error and cursor position. Reference resolution, its control callbacks and the portable element limit retain the ordinary path. Signed negative parameter counts retain the historical empty interpretation.

Exact `2c357f2f0` passed 383 Storage library tests and strict Storage library Clippy. One separate real64 fact-corpus unit test requires both production JVM manifests and was explicitly ignored. The added comparison checks every truncated prefix from a nonzero cursor for minimum and maximum signed counts, negative counts, zero, and positive counts. It compares both the resulting position and exact error, including when the parameters fit but the return does not. Existing semantic tests exercise short CallSite descriptors and cancellation.

Both native macOS arm64 real64 orders compared with `7f1a94432` over the same 64 saved graphs and eight Rayon workers per arm. All eight controller checks passed and 9,198 complete typed responses matched in each order.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s | Largest phase peak RSS increase |
| --- | ---: | ---: | ---: | ---: |
| AB | 4.243 → 4.151 (−2.17%) | 1.029 → 1.026 (−0.32%) | 1.764 → 1.790 (+1.48%) | +0.48% |
| BA | 4.165 → 4.144 (−0.49%) | 1.069 → 1.067 (−0.15%) | 1.752 → 1.832 (+4.55%) | +0.32% |

Registry readiness changed from 4,143.546 to 3,483.290 ms and from 3,259.718 to 3,274.975 ms. Loading CPU decreased in both orders. The largest observed C4 p95 increases were 0.577 ms (distinct) and 0.747 ms (group count). Keep the verified loading increment isolated for composition. This comparison does not establish cumulative resource or latency acceptance. Raw receipts and exact source are under `/private/tmp/graphite-macos-real64-11e/method-frame-bounds/`.

## Attempt 129 — publish registration framing in proof words (2026-12-05)

The exclusive registration pass now collects complete framing bits in the existing word that covers 32 frames. It reads the word once and merges completed framing bits once, including a valid prefix when a subsequent frame returns an error. The frame and cancellation checks retain their ordering. The semantic bits in the same word are preserved. The two registration methods take exclusive borrows and run before the graph is shared. Query readers retain the existing single-frame publication.

The initial Cypher test build found two callers that obtained their test graph through an immutable binding or an Arc. The corrected tests establish the dense proof before sharing. Exact `7a9d9b837ca32d2ee6060425a1b09842b4c0fb80` then passed 384 Storage tests, 11 Cypher node-integrity tests, the affected warm inline preparation test, and strict Storage and Cypher library Clippy. The explicitly fixture-gated production fact corpus unit test remained ignored. The new deterministic test interrupts within a word, checks that only the completed prefix was published, then retries across the word boundary and checks an existing semantic bit.

Both incremental orders compared with `2c357f2f0` on the same 64 saved graphs, running natively on the local macOS arm64 workstation with eight workers per arm. All eight controller checks passed and 9,198 complete typed responses matched per order.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s |
| --- | ---: | ---: | ---: |
| AB | 4.159 → 4.160 (+0.01%) | 1.037 → 1.048 (+1.03%) | 1.773 → 1.834 (+3.41%) |
| BA | 4.270 → 4.132 (−3.23%) | 1.064 → 1.049 (−1.43%) | 1.781 → 1.750 (−1.76%) |

All six phase RSS comparisons meet the limit. The largest C4 p95 increases were 0.512 and 0.443 ms. The loading reduction observed in BA did not repeat in AB, where the CPU change was +0.0004 s. The evidence is mixed. Keep the experiment in isolation and compare the combined revision directly with main. Raw evidence and the initial compile failure are under `/private/tmp/graphite-macos-real64-11e/dense-frame-proof-words/`.

### Cumulative comparison against main

Exact candidate `7a9d9b837` and main `b197eef15` ran both orders with the same 64 source shards, each revision's own persisted format and eight Rayon workers. Each order matched 9,198 complete typed responses and passed the eight controller checks. The native macOS run provides process completion and recovery evidence. Linux host-OOM counters were unavailable.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load CPU, s | 3.754 → 4.111 (+9.51%) | 3.629 → 4.098 (+12.92%) |
| First-use CPU, s | 1.237 → 1.066 (−13.85%) | 1.246 → 1.077 (−13.59%) |
| Pressure CPU, s | 7.672 → 1.789 (−76.68%) | 7.616 → 1.760 (−76.89%) |
| Relationship histogram C4 p50 / p95, ms | 18.179 / 18.379 → 1.295 / 1.456 | 18.295 / 19.011 → 1.449 / 1.819 |
| Outgoing wildcard count C4 p50 / p95, ms | 17.436 / 18.128 → 0.817 / 0.997 | 17.888 / 18.683 → 1.023 / 1.242 |

Loading CPU remains 0.169 and 0.287 s above the 5% allowance. First-use CPU, pressure CPU and the six phase peak RSS comparisons meet their limits. The largest C4 per-case p95 increases are 0.448 and 0.885 ms, both for the dense case-insensitive distinct query. Pressure elapsed time moved from 1,077.220 to 664.376 ms and from 1,152.061 to 740.512 ms. Construction and save were outside the replay. Preserve the exact combined candidate and the unresolved mixed standalone effect of proof batching.

**Endpoint inventory.** The dense admission pass currently frames all postings. The ordinary outgoing sweep consumes each posting's header and complete frames only for origins and destinations of actual edges. A read-only inventory of the exact 64 decoded graphs found 1,377,339 isolated postings out of 19,438,099 (7.09%), including 518,466 out of 10,071,916 LocalVariable and 6,192 out of 5,051,914 CallSite postings. That leaves most variable-length framing in place even with exact endpoint selection, which would also need to distinguish incident destinations from isolated nodes. The inventory gives no CPU estimate, and this selection change was not implemented. The first standalone helper build lacked the Cargo host dependency directory and failed to resolve the Storage crate. The retained count uses the exact release library after supplying both dependency directories. Raw counts are in `/private/tmp/graphite-macos-real64-11e/dense-frame-proof-words/endpoint-inventory.tsv`.

## Attempt 130 — read full BVGraph bit windows directly (2026-12-05)

The earlier registration sample showed variable-length copy calls inside BVGraph code reads. A full lookahead has nine bytes available. Read its fixed-width word and next byte directly, and retain zero padding for shorter input. The old lookahead's bit order and position updates remain the same. File encoding, decoder fallback and CSR validation are unchanged. This changes neither the header/payload validation boundary nor the eager registration proof policy.

Exact `0f6251022` passed 385 Storage library tests and strict Storage library Clippy. The new differential test compares the word reader with 64 individual bit reads for all start positions and every truncated prefix of its fixture, including empty and out-of-range input. Existing tests cover gamma, unary, Zeta(3), mixed BVGraph successor rows, and malformed decoding. The separately fixture-gated production corpus check was outside the ordinary Storage command.

The incremental AB and BA runs compared with `7a9d9b837`, both running native arm64 binaries on the local Mac with identical 64 saved v4 graphs and eight Rayon workers per arm. Both passed all controller checks and matched 9,198 complete responses per pair.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s |
| --- | ---: | ---: | ---: |
| AB | 4.172 → 4.017 (−3.72%) | 1.044 → 1.062 (+1.73%) | 1.788 → 1.785 (−0.19%) |
| BA | 4.136 → 3.950 (−4.50%) | 1.038 → 1.050 (+1.20%) | 1.757 → 1.780 (+1.32%) |

All six peak RSS changes satisfy the ceiling. Registry readiness was 3,361.485 → 3,487.446 ms and 3,249.543 → 3,135.240 ms. The largest C4 per-case p95 increases were 0.384 and 0.046 ms. The repeatable loading CPU reduction is retained in the isolated source. Exact source and paired receipts are under `/private/tmp/graphite-macos-real64-11e/bvgraph-fixed-window/`.

### Cumulative comparison against main, by catalogue encoding

The exact candidate `0f6251022` ran two direct orders against main `b197eef15` on each saved corpus. Main used its shipped legacy graph format in all four pairs. Candidate v3 was produced by the default schema writer. Candidate v4 was produced with the existing compact opt-in. The original 64 JAR shard identities and query cases match. Each order matched 9,198 complete typed responses and passed the controller's correctness and recovery checks. The macOS machine ran the native binaries directly. Linux host-OOM counters were unavailable.

| Candidate catalogue | Order | Load CPU, s | First-use CPU, s | Pressure CPU, s | Relationship histogram C4 p95, ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Default v3 | AB | 3.622 → 4.479 (+23.66%) | 1.262 → 1.065 (−15.56%) | 7.666 → 1.771 (−76.90%) | 21.665 → 1.599 |
| Default v3 | BA | 3.829 → 4.384 (+14.50%) | 1.294 → 1.043 (−19.43%) | 7.569 → 1.784 (−76.43%) | 19.019 → 1.725 |
| Compact v4 | AB | 3.741 → 3.970 (+6.12%) | 1.246 → 1.065 (−14.57%) | 7.638 → 1.800 (−76.44%) | 18.477 → 1.680 |
| Compact v4 | BA | 3.622 → 4.004 (+10.54%) | 1.281 → 1.080 (−15.69%) | 7.587 → 1.752 (−76.91%) | 18.866 → 2.248 |

All phase peak RSS comparisons and first-use and pressure CPU comparisons meet their separate resource limits. Loading CPU exceeds the 5% limit in both encodings and orders. The remaining gaps above the allowed main CPU are 0.676/0.364 s for v3 and 0.042/0.201 s for v4. Some C4 p95 cases still rise. The maximum regression was 0.098/0.420 ms for default v3 and 0.289/0.687 ms for compact v4. Construction and save were outside these runs. The v4 observations cannot establish acceptance of the default writer's v3 output.

An independent inventory comparison of all 64 pairs of writer manifests found that every non-fact component has the same recorded SHA-256 and size. The manifested bytes decrease from 3,259,526,295 to 2,617,587,789, while non-fact bytes remain at 2,270,292,158. The six fact family streams, catalogue and catalogue seal account for all recorded content changes. This identifies which inputs differ. The direct encoding replay below isolates their reader cost without comparing numbers across separate main runs.

### Direct v3 and v4 encoding comparison

Both arms used the same exact native binary, with no change to the query, load or CPU collection code. The AB and BA comparisons swapped arm order on the same workstation. Each checked 9,198 complete responses and passed all eight controller checks. The v3 and v4 artifacts were retained from the corresponding production JVM writer paths. Each matched source shard appears in both manifests.

| Order | Load CPU, v3 → v4 (s) | First-use CPU, v3 → v4 (s) | Pressure CPU, v3 → v4 (s) |
| --- | ---: | ---: | ---: |
| AB | 4.389 → 3.965 (−9.66%) | 1.078 → 1.057 (−1.97%) | 1.793 → 1.793 (+0.03%) |
| BA | 4.242 → 4.004 (−5.61%) | 1.070 → 1.017 (−4.92%) | 1.767 → 1.772 (+0.32%) |

Registry readiness was 4,038.555 → 3,155.141 ms and 3,593.113 → 3,143.208 ms. All peak RSS comparisons meet the limit. The largest relative peak RSS increases were 0.31% and 0.35% in the respective orders. The C4 per-case p95 maxima increased by 0.846 and 1.060 ms in two different aggregation queries. The loading CPU benefit repeats independently of the reader binary. The scope of this test is the incremental cost of the saved encoding, with cumulative loading and query acceptance against main remaining open.

The exact release Storage test compared the complete groups, record identities, encoded role values and qualification items, and verified the compact manifest on all 64 graphs. It established identical inventories of 1,596,342 typed facts and 896 qualification items across both encodings. The initial debug test was intentionally stopped after eight shards because it used an unnecessarily slow profile. The fresh optimized run completed the whole inventory in 58.15 s. A separate exact release run applied the current compact writer opt-in to the existing Storage suite. It passed all 385 ordinary tests. The fixture-gated test had already passed separately. These checks leave the ordinary v3 writer policy unchanged and do not establish that every JVM and Rust production writer route has been tested with a new default. Evidence is in `fact-compatibility.log`, `compact-normal-path-storage-tests.log` and `encoding-pair/` alongside the attempt.

## Attempt 131 — make compact records the ordinary writer output (2026-12-05)

Exact isolated candidate `8c9d1ea30` selects catalogue v4 in both production fact writers and removes their experimental environment switch. Reader dispatch for catalogues v1–v3, the full-frame fallback within v4, transport wire encoding, and raw generation-preservation saves retain their previous behavior. The published base `b197eef15` has no fact catalogue. Existing fact snapshots retain their original catalogue and dependency digest when saved through the preservation path.

The old JVM `V3Fixture` delegated to the default writer. The fixture now emits and seals explicit full frames at catalogue v3 and asserts that version on reopen and preservation. The regular producer assertion checks that an ordinary new JVM dataset is v4. The Rust ordinary producer assertion checks v4 in both its directory and packed views.

The Rust Storage gate passed 385 ordinary tests, with the real64 fixture test explicitly gated. Strict Storage library Clippy passed. The Rust CLI imported the actual v3 Android shard into a fresh v4 dataset without the prior switch. Public exports match byte for byte, including the inventory and 28,262 complete records and 14 qualification items. The JVM CompactFactRecord test consumed those fresh Rust and historical JVM artifacts and compared every typed record and inventory. The selected JVM results report 22 test cases and zero failures or skips. The optional old interop bundle was not supplied to the separate helper that conditionally opens it. The dedicated compact interop test used both real fixture paths. Initial JVM Detekt found two duplicated codec keys and a long catalogue-version check. All three were fixed and Detekt passed. The pre-existing Rust corpus test formatting was normalized in its touched file.

The first exact JVM build/save started under the workstation's shared temp directory. The existing lease arena was empty and had no ownership marker. The writer safely used its ordinary temporary-directory fallback. That JMH run was stopped, its logs retained, and the arena left untouched. The replacement uses a new private temp directory on the same native macOS arm64 host, with the trusted frontend validation harness and 4 GiB G1 settings. The candidate build exists to produce its own ordinary v4 inputs for the cumulative native replay. It is a single candidate construction observation, while a matched construction comparison remains necessary.

The private-temp JMH run completed all 64 production builds, saves and required mapped readbacks without a lease downgrade warning. Every ordinary output catalogue is v4, and the frozen shard identities match main. The complete file inventories, byte counts and SHA-256 digests match the previous explicitly compact production outputs on all 64 graphs. The fork observed 422.995 seconds of CPU, 314.028 seconds elapsed through the iteration boundary and 3,281,403,904 bytes peak process RSS. This single candidate sample supplies current artifacts and construction observations.

Both cumulative native orders used the fresh ordinary v4 outputs and main's corresponding saved inputs. Each used eight Rayon workers on the same Mac, matched 9,198 complete typed responses and passed the eight controller correctness and recovery checks. The server process is fresh in each arm. The operating-system file cache was left in its ordinary state.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Loading CPU, s | 3.707 → 4.153 (+12.04%) | 3.673 → 3.957 (+7.75%) |
| First-use CPU, s | 1.218 → 1.092 (−10.34%) | 1.220 → 1.078 (−11.61%) |
| Pressure CPU, s | 7.632 → 1.799 (−76.43%) | 7.621 → 1.758 (−76.93%) |
| Relationship histogram C4 p95, ms | 18.858 → 1.392 | 20.801 → 1.751 |
| Outgoing wildcard count C4 p95, ms | 18.336 → 1.002 | 18.280 → 1.294 |

Loading remains 0.261 and 0.101 s above the 5% CPU allowance. Both first-use and pressure CPU limits, and all six peak RSS limits, pass. The maximum observed C4 p95 rises are 0.442 and 0.404 ms. Time to verified registry readiness was 3,918.976 → 4,558.889 ms and 3,376.585 → 3,158.117 ms. The resource and latency gates remain open. Evidence is in `/private/tmp/graphite-macos-real64-11e/default-fact-catalogue-v4/`.

The exact release Rust reader also exported the current JVM v4 and explicitly historical JVM v3 fixtures. It subsequently compared the fresh 64 production JVM v4 outputs with the retained v3 outputs. All 1,596,342 complete typed facts and 896 qualification items matched, and the manifested bytes of the current v4 corpus passed verification. Logs are in `jvm-native-readback.log` and `fresh-corpus-readback.log` under the attempt directory.

## Attempt 132 — specialize the default BVGraph successor profile (2026-12-05)

The 64 ordinary v4 graphs contain 19,438,163 CSR rows and all use the default WebGraph successor code profile. Candidate `1114a7d9a2884e4b9db954e69154b96deb8efb84` selects the six parsed codes once per forward CSR and compiles the loop with fixed code constants on that path. Other profiles use the same body with their parsed codes. Public random access, persisted row offsets, offset decoding, numeric WebGraph properties, reference fallback, label and target validation are unchanged.

Strict Storage library Clippy and 387 Storage tests passed. The fixture-gated production corpus test remains outside this Storage command. Independent expected rows cover references, intervals and residuals. The new tests compare both dispatch paths on truncated input, reject each of six individual profile changes and a nondefault Zeta width, and verify that selecting a different offset code does not choose the successor profile. The offset selection assertion uses an already decoded offset array. The persisted offset reader did not change.

Both native macOS arm64 orders compare with `8c9d1ea30` using the same fresh ordinary v4 graphs and eight Rayon workers per arm. All eight controller checks passed and each pair matched 9,198 complete typed responses.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s |
| --- | ---: | ---: | ---: |
| AB | 3.975 → 3.951 (−0.59%) | 1.029 → 1.077 (+4.65%) | 1.786 → 1.785 (−0.02%) |
| BA | 3.952 → 3.990 (+0.96%) | 1.053 → 1.077 (+2.32%) | 1.748 → 1.785 (+2.08%) |

Peak process RSS met the ceiling in all six comparisons. Registry readiness changed from 3,582.033 to 3,356.343 ms and from 3,133.229 to 3,161.032 ms. Maximum C4 per-case p95 increases were 0.880 and 0.807 ms. The loading CPU benefit did not repeat. Keep the source and evidence isolated and keep the existing decoder in the working candidate. A cumulative run of this increment would not answer the remaining attribution question. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/default-bv-profile/`.

### Native startup attribution with the ordinary v4 writer

The instrumented main `f7fa4e289` and the instrumented ordinary-v4 candidate `f33a73b94` ran the same 64 shard sources with eight workers in both orders. Each order passed the eight controller checks and matched 9,198 complete typed responses. The candidate instrumentation splits the dense registration path into its concrete operations. Each displayed value is thread CPU summed over 64 observations. It excludes scheduling wait and unrelated concurrent work.

| Phase | AB main (s) | AB candidate (s) | BA main (s) | BA candidate (s) |
| --- | ---: | ---: | ---: | ---: |
| BVGraph open and offsets | 0.164 | 0.128 | 0.155 | 0.123 |
| Strings | 0.384 | 0.439 | 0.362 | 0.451 |
| Forward CSR construction | 0.862 | 0.522 | 0.843 | 0.504 |
| Reverse CSR construction | 0.095 | 0.094 | 0.093 | 0.091 |
| Fingerprint | 1.203 | 1.291 | 1.150 | 1.234 |
| Frame directory and header checks | — | 0.151 | — | 0.154 |
| Frame membership after directory validation | — | 0.001 | — | 0.001 |
| Complete physical frame extents | — | 0.300 | — | 0.299 |
| Decoded outgoing CSR admission | — | 0.067 | — | 0.066 |
| Total checked adjacency admission | — | 0.526 | — | 0.527 |

Forward decoding already saves about 0.34 seconds in each order. The checked adjacency phase is the largest added operation. Its constituent rows overlap the total and must not be summed with it. Structural frame extent work is the largest part of that phase. The renewed attribution uses the fresh ordinary v4 products and the existing decoder, without the profile specialization from Attempt 132. These are diagnostic results. The exact instrumented source, check receipts and phase sums are under `/private/tmp/graphite-macos-real64-11e/current-default-v4-load-attribution/`.

## Attempt 133 — generate complete structural extents for method-bearing records (2026-12-05)

The renewed attribution puts about 0.30 seconds in frame extents and about 0.15 seconds in frame-directory construction over the 64 ordinary v4 graphs. Candidate `d1c545ccc` generates a whole-record structural extent check from the existing legacy fields. The four supported method-bearing node kinds use a checked byte position and bounded count reads. A match with the entire record proves the same physical bounds that the field walker checked. It does not publish any property or reference proof. Nested-value layouts and any inconclusive extent fall back to the original walker, including precise extent-recovery errors and cursor offsets. Negative counts remain empty, optional booleans preserve the existing nonzero convention, and semantic reference validation and publication checkpoints retain their prior paths.

The checked-in generated files passed the schema generation check. Exact candidate passed 385 Storage tests and strict Storage library Clippy. The existing cross-runtime legacy fixture tests compare the generated extent with the original walker for applicable records and cover every truncation point, trailing bytes and all legacy node kinds. The separately fixture-gated production corpus test was outside this Storage command.

Both incremental orders against `8c9d1ea30` use the same 64 fresh ordinary v4 outputs and eight Rayon workers per arm on local macOS arm64. Both matched 9,198 complete typed responses and passed the eight controller checks.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s |
| --- | ---: | ---: | ---: |
| AB | 4.194 → 3.931 (−6.27%) | 1.053 → 0.985 (−6.45%) | 1.771 → 1.782 (+0.62%) |
| BA | 3.967 → 3.859 (−2.73%) | 1.056 → 1.090 (+3.24%) | 1.781 → 1.762 (−1.05%) |

All six phase peak RSS comparisons meet 5%. Registry readiness changed from 4,564.221 to 3,376.499 ms and from 3,066.108 to 3,052.765 ms. Maximum C4 p95 increases were 0.710 and 0.275 ms. The loading CPU gain repeats, while first-use CPU measurements move in different directions. Keep the scoped change for cumulative verification. Evidence is under `/private/tmp/graphite-macos-real64-11e/generated-frame-extent/`.

### Cumulative comparison against main

The candidate also passed all 11 Cypher node-integrity tests. Both cumulative orders compared exact `d1c545ccc` with main `b197eef15`. Each arm read its own saved format for the same 64 input shards with eight Rayon workers. Each pair matched 9,198 complete typed responses and passed the eight controller correctness and recovery checks. The macOS replay uses fresh server processes and ordinary operating-system file caching.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load CPU, s | 3.892 → 4.074 (+4.67%) | 3.667 → 3.887 (+6.01%) |
| First-use CPU, s | 1.267 → 1.079 (−14.84%) | 1.265 → 0.997 (−21.21%) |
| Pressure CPU, s | 7.657 → 1.789 (−76.64%) | 7.653 → 1.758 (−77.03%) |
| Relationship histogram C4 p95, ms | 18.656 → 1.526 | 18.765 → 1.850 |
| Outgoing wildcard count C4 p95, ms | 18.101 → 1.128 | 18.477 → 1.319 |

The loading CPU limit is met in AB, while BA remains 0.037 s above it. The first-use and pressure CPU limits and all six phase peak RSS limits are met. C4 pressure elapsed moves from 1,068.100 to 712.468 ms and from 1,088.168 to 739.400 ms. The maximum C4 p95 increases are 0.407 and 0.668 ms. Matched construction, the complete query latency gate, and the overall loading CPU gate remain open. The new amount is the observed bound on the remaining gap in this pair, with the raw case variability retained. The actual measurement and the prior incremental pair support keeping the new frame extent check in the isolated cumulative source.

## Attempt 134 — read dense offset slots in order (2026-12-05)

Candidate `712bafd91` compares the already captured offset slots through one sequential view while the directory proves strictly ordered frames and contiguous owners. Any misaligned owner, missing slot or mismatched position still declines the dense path. Lookup bounds, recovery, posting checks and cancellation cadence retain their previous behavior. Independent source review found no change to shifted, sparse or reordered domains. Exact Storage validation passed 385 ordinary tests and strict library Clippy.

Both native arm64 orders compared with `d1c545ccc` using the same 64 ordinary v4 graphs and eight Rayon workers. Each matched 9,198 complete typed responses and passed the eight controller checks. Loading CPU changed from 4.130030 to 3.890390 s and from 3.859119 to 3.857080 s. First-use CPU changed from 1.043750 to 1.012104 s and from 1.070545 to 1.051704 s. Pressure CPU changed from 1.816064 to 1.774825 s and from 1.778003 to 1.779063 s. All phase peak RSS observations meet 5%. The 239.640 ms loading reduction in AB was effectively flat in BA, which measured a 2.039 ms reduction. The distinct loading benefit did not repeat. Keep the source and evidence isolated without composing the change into the next test. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/dense-offset-stream/`.

## Attempt 135 — use the supplied registration control (2026-12-05)

Exact `105eb3f19` passes the registry's optional caller token into adjacency preparation. Synchronous startup has no caller token. Its dense path retains all frame, posting and CSR checks while the control callback has no cancellation state to read. Update tasks still pass their existing token. Tokens with an ancestor or a work budget use the original metered fallback, and the final checks remain before and after remapping. A dense decline continues into the existing checked traversal. The contender excludes Attempt 134.

The first Cypher test run exposed an unrelated but real fixture race. Two concurrent tests picked the same clock-based directory name, then one test encountered a collision and the other lost its files. A process-local atomic sequence now distinguishes fixtures even at the same timestamp. No assertions or test scheduling were weakened. The concurrent rerun passed 11 node-integrity tests and 10 registry tests, along with 385 Storage tests and strict library Clippy in all three packages. The required fixture corpus test is separate from the ordinary Storage run.

The incremental native arm64 comparison against `d1c545ccc` uses the same 64 ordinary v4 graphs and eight Rayon workers in both orders. Both matched 9,198 complete typed responses and passed the controller checks.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s |
| --- | ---: | ---: | ---: |
| AB | 4.001 → 3.818 (−4.58%) | 1.088 → 1.079 (−0.85%) | 1.776 → 1.779 (+0.19%) |
| BA | 3.866 → 3.796 (−1.81%) | 1.056 → 1.072 (+1.58%) | 1.788 → 1.794 (+0.30%) |

All six phase peak RSS comparisons meet their limits. Registry readiness moved from 4,043.303 to 3,241.130 ms and from 3,033.718 to 2,923.383 ms. The p95 readings moved upward by at most 0.676 and 0.625 ms in the two orders. The loading CPU reduction repeats. The raw outcomes remain alongside the independent direct-main comparison. Evidence is under `/private/tmp/graphite-macos-real64-11e/startup-registration-control/`.

### Cumulative comparison against main

Both orders compared exact `105eb3f19` with `b197eef15`. Each read its own saved format for the same 64 inputs and used eight Rayon workers on the local macOS arm64 host. All eight controller checks passed and each pair matched 9,198 complete typed responses. Each server process was fresh and the operating-system file cache was left in its ordinary state.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load CPU, s | 3.814 → 3.837 (+0.61%) | 3.644 → 3.845 (+5.52%) |
| First-use CPU, s | 1.244 → 1.063 (−14.56%) | 1.243 → 1.055 (−15.10%) |
| Pressure CPU, s | 7.678 → 1.789 (−76.70%) | 7.589 → 1.756 (−76.87%) |
| Relationship histogram C4 p95, ms | 18.707 → 1.391 | 20.318 → 2.074 |
| Outgoing wildcard count C4 p95, ms | 18.334 → 0.961 | 18.747 → 1.519 |

Loading CPU is within 5% in AB and 0.019 s above the limit in BA. First-use and pressure CPU and all six phase peak RSS observations meet their limits. Pressure elapsed was 1,176.897 → 688.842 ms and 1,173.502 → 805.856 ms. C4 p95 increased by at most 0.187 and 0.701 ms. The load CPU limit remains unmet across the pair. The query latency and matched construction gates remain open. The verification uses the existing ordinary v4 artifacts, so it does not include a new JVM build and save.

## Attempt 136 — walk admitted dense frame boundaries in order (2026-12-05)

Exact `80e6ad379` walks the offset slots in physical order during registration. Full lookup coverage proves one slot per retained tag, and the frame directory has already checked those offsets against the physical frames. The end of the node data supplies the last boundary. Skipped and previously proved frames advance the boundary iterator. Their bytes are still outside the validation scope. Sparse or inconclusive coverage uses the existing fallback, and frame errors, per-word proof publication and cancellation checks keep their prior behavior. The candidate performs an offset read even for a skipped frame, so a selective or repeated validation pass can have a different cost from complete startup registration.

The exact build passed 385 Storage, 11 Cypher node-integrity and 10 Explore registry tests and strict library Clippy for the three packages, with one separately fixture-gated Storage test outside this run. An independent source review checked shifted dense domains and the exact end of the offset view.

Both incremental orders compared against `105eb3f19` on native macOS arm64 with eight Rayon workers and the same 64 ordinary v4 graphs. Both passed eight controller checks and matched 9,198 complete typed responses.

| Order | Load CPU, s | First-use CPU, s | Pressure CPU, s |
| --- | ---: | ---: | ---: |
| AB | 3.983786 → 3.810007 (−4.36%) | 1.074186 → 1.070738 (−0.32%) | 1.788188 → 1.788874 (+0.04%) |
| BA | 3.808142 → 3.772702 (−0.93%) | 1.068359 → 1.074809 (+0.60%) | 1.766713 → 1.877314 (+6.26%) |

All six phase peak RSS observations meet 5%. Registry readiness changed from 4,352.273 to 3,267.430 ms and from 2,939.847 to 2,934.319 ms. The largest increases in a case's C4 p95 were 0.364 and 1.194 ms. The load CPU reduction repeats. The incremental BA pressure CPU observation exceeds 5% and is retained in the record. Run the cumulative comparison against main before deciding whether the combined candidate meets the resource limits. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/dense-registration-frame-span/`.

### Cumulative comparison against main

Both native macOS arm64 orders compared exact `80e6ad379` with `b197eef15`. Each server read its own saved format for the same 64 shards with eight Rayon workers. Both passed all eight controller checks and matched 9,198 complete typed responses per pair. Each measured request selected all 64 graphs. Both orders used fresh server processes and ordinary operating-system file caching.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load CPU, s | 3.843690 → 3.901487 (+1.50%) | 3.625738 → 3.768775 (+3.95%) |
| First-use CPU, s | 1.259060 → 1.113331 (−11.57%) | 1.188525 → 1.057362 (−11.04%) |
| Pressure CPU, s | 7.663932 → 1.787663 (−76.67%) | 7.595408 → 1.768061 (−76.72%) |
| Load peak RSS, bytes | 1,194,704,896 → 1,233,485,824 | 1,188,954,112 → 1,236,303,872 |
| First-use peak RSS, bytes | 2,529,443,840 → 2,588,950,528 | 2,521,448,448 → 2,586,935,296 |
| Pressure peak RSS, bytes | 2,587,492,352 → 2,632,417,280 | 2,577,612,800 → 2,643,230,720 |
| Registry ready, ms | 3,958.052 → 3,654.445 | 2,999.925 → 2,942.840 |
| Startup through first use, ms | 4,358.425 → 3,898.806 | 3,394.761 → 3,192.117 |
| Pressure elapsed, ms | 1,337.955 → 705.858 | 1,114.161 → 702.052 |
| Relationship histogram C4 p95, ms | 34.088 → 1.514 | 34.902 → 1.575 |
| Regex C4 p95, ms | 0.689 → 0.862 | 0.735 → 1.076 |

Each observed phase CPU and peak RSS is within the 5% limits in both cumulative orders. Among 73 cases at C4, 21 p50 and 16 p95 readings increased in both orders. The largest repeated p95 increase was for the regex case (+0.174 and +0.341 ms). The maximum p95 increases across all cases were 0.277 and 0.367 ms in the two orders. The strict query latency gate remains open. Keep the scoped source change for its repeatable load CPU benefit. The raw evidence preserves the incremental pressure CPU overrun and all case samples. This comparison reuses the ordinary v4 saved corpus. The matched build/save comparison is separate.

### Matched local build/save observation

A separate native macOS arm64 JMH pair built the same 64 shards from the four pinned JARs, first with main `b197eef15` and then with the ordinary v4 writer `8c9d1ea30`. The relevant JVM product source is identical between `8c9d1ea30` and `80e6ad379`. Both used the trusted `d11023039` harness, identical compiled graph preparation and verification classes, separate private temporary directories, JDK 17, G1 and a measured 4 GiB launcher/fork heap ceiling. The fixed protocol used one fork and one single-shot invocation per arm. Both completed save, mapped readback and trusted output checks. The input/shard inventories matched, and all 64 candidate outputs had ordinary v4 fact catalogues.

| Metric | Main | Ordinary v4 | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 225.320 | 307.497 | +82.177 | +36.47% |
| Fork user and system CPU, s | 320.604 | 413.455 | +92.851 | +28.96% |
| Peak fork RSS, bytes | 3,266,101,248 | 2,844,934,144 | −421,167,104 | −12.90% |

The Darwin observer measures the fork and reports zero CPU for reaped children in both arms. The fork CPU exceeds the 5% bound in this pair, while the observed peak RSS meets it. The result comes from a single fixed-order pair and establishes neither repeatability nor attribution among writer phases. The full build/save gate remains open. Raw JMH output, manifests, JVM heap receipts and the Darwin audit are under `/private/tmp/graphite-macos-real64-11e/native-matched-construction-v4/`.

### Matched construction attribution with JVM Flight Recorder

A separate native macOS arm64 diagnostic pair used the same revisions, trusted JMH classes, 64 JAR shards, 4 GiB heap and full verification. This pair ran the v4 writer first and main second, with the same JFR settings in both forks. Both produced all 64 graphs, passed readback, matched source shard identities and preserved successful heap receipts. JFR adds overhead. The instrumented results belong to attribution and do not replace the uninstrumented construction comparison.

| Metric | Main | Ordinary v4 | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 232.206 | 333.860 | +101.654 | +43.78% |
| Fork CPU, s | 350.437 | 452.134 | +101.697 | +29.02% |
| Peak fork RSS, bytes | 3,032,580,096 | 3,201,318,912 | +168,738,816 | +5.56% |

JFR reported 9,211 main and 12,300 candidate Java execution samples inside the measured windows, with no clipped execution stacks or reported data loss. The table assigns each sample to one category by stack ancestry. It is a distribution of samples. JVM asynchronous work remains partly unclassified and the counts cannot be converted into per-stage CPU seconds.

| Execution sample ancestry | Main | Ordinary v4 | Difference |
| --- | ---: | ---: | ---: |
| Trusted final output verification | 2,328 | 3,253 | +925 |
| Trusted per-shard mapped readback | 1,216 | 1,866 | +650 |
| Production manifest and base-binding hashes | 571 | 1,015 | +444 |
| Fact writer encoding | 0 | 274 | +274 |
| Fact session spooling | 0 | 253 | +253 |
| JVM analysis | 1,538 | 1,544 | +6 |

The two larger verification categories include product work invoked by the trusted checks. Within them, sampled production call stacks show both the mapped record preflight and the nested structural walk of referenced target records. The two readback entry points account for 361 samples with the direct full frame preflight and 208 samples with the nested target walk in that preflight. The highest-hit hash leaf is SHA computation, with 343 sampled candidate stacks in the initial fact base binding under production save. The writer already reuses the post-write manifest seals for its final binding check. The profile supports investigating repeated validation within a pinned mapped generation and how to collect the initial binding without an extra disk pass. The complete harness readbacks, checks on emitted fact payloads, and post-callback verification of staged files have distinct correctness obligations. The profile establishes no product change or recovered performance threshold. The recordings and reproducible stack comparison are under `/private/tmp/graphite-macos-real64-11e/matched-v4-construction-attribution/`.

## Attempt 137 — reuse structural checks for embedded reference targets (2026-12-05)

The preceding JFR analysis found nested target framing during both trusted readbacks. Candidate `1d1f672fa` records one positive structural bit per physical ordinal in a pinned generation. The first lookup still validates the entire bounded target frame and checks for cancellation before publication. Hits still check cancellation, and aliases resolve to the physical occurrence through the existing lookup. The bit establishes only framing with no dictionary or nested membership check. Whole-source validation, materialization, ordinary unpinned reads and all trusted JMH readbacks retain their existing checks. The bitmap is lazy and adds eight bytes per 64 physical frames, rounded up.

The exact candidate passed 33 focused tests and WebGraph Detekt, with zero skips. Coverage includes cancellation before proof publication and on hits, repeat rejection of invalid structure, historical aliases, self-references and fact graph round trips. The first Gradle attempt could not load the linked worktree in the publishing plugin and was rerun from an independent checkout. A subsequent Detekt failure and a test fixture that initially corrupted a dictionary ID rather than a frame count were preserved. The final run used the intended malformed frame and kept the assertions.

The uninstrumented local macOS arm64 pair used the ordinary v4 writer `8c9d1ea30` first and `1d1f672fa` second, with matching 4 GiB heap, four pinned JARs, 64 shards, and byte-identical trusted JMH check classes. Both finished construction, save, mapped readback and output checks. Source-shard identities matched. The parent JVM files are identical in `8c9d1ea30` and `80e6ad379`, so the pair isolates the change to mapped validation.

| Metric | Parent | Candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 312.297 | 315.074 | +2.776 | +0.89% |
| Fork user and system CPU, s | 418.959 | 423.139 | +4.180 | +1.00% |
| Peak fork RSS, bytes | 2,907,193,344 | 2,872,557,568 | −34,635,776 | −1.19% |

This fixed-order screen did not demonstrate the expected CPU or elapsed benefit. The small RSS observation alone does not support adding the proof bitmap. Leave the experiment isolated and keep the cumulative product at `80e6ad379`. The sample establishes neither repeatability nor a causal slowdown. Raw evidence and preparation failures are under `/private/tmp/graphite-macos-real64-11e/mapped-target-structure/`.

## Attempt 138 — reuse complete-file digests for the first fact binding (2026-12-05)

Candidate `dc4425308` forwards complete-file SHA-256 digests already computed by the writer for node data, the serialized string table when available, and the declared-type table. The existing initial binding still uses the same filenames, presence flags, sizes and SHA-256 values. It streams files for which the writer has no complete digest. The final manifest still independently hashes the actual staged files after producer callbacks, and publication validates the fact binding with those fresh seals. The ordinary v4 corpus contains 985,285,648 bytes across the three files proposed for reuse.

The exact candidate passed 41 tests and WebGraph Detekt. The test checks captured hashes and the complete binding against independent file reads for empty and typed graphs. Existing tests verified same-size staged byte changes fail after producer callbacks, that failed publication preserves the original generation, and that emitted catalogues and opaque facts round trip. An initial Detekt failure was retained and resolved by moving digest collection out of the already-long save routine.

The uninstrumented native macOS arm64 pair compared `8c9d1ea30` to `dc4425308` in that order. Both used the same 64 JAR shards, 4 GiB heap and byte-identical trusted JMH check classes. Both completed construction, save, mapped readback and output verification, and matched source-shard identities. The relevant parent JVM source is identical in `8c9d1ea30` and `80e6ad379`.

| Metric | Parent | Candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 315.493 | 310.999 | −4.494 | −1.42% |
| Fork user and system CPU, s | 417.642 | 420.983 | +3.341 | +0.80% |
| Peak fork RSS, bytes | 2,655,813,632 | 2,898,493,440 | +242,679,808 | +9.14% |

The small wall-time reduction did not come with the expected CPU benefit and the observed peak RSS exceeds 5% relative to the parent. This single order cannot attribute the RSS change to digest reuse. It does not support composition or another identical run. The candidate remains isolated and the cumulative product stays at `80e6ad379`. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/writer-base-digests/`.

## Attempt 139 — carry the physical ordinal through mapped validation (2026-12-05)

Exact `fc8768986` resolves the physical ordinal once and uses it for current-occurrence admission, bounded frame validation and the final occurrence-tag comparison. The domain validation loop also reuses the ordinal it resolves while preserving logical ID order and alias repetitions. The frame body and exact end still precede occurrence-tag agreement. Reference lookups and structural target validation remain in the original paths, and materialization still reads the header itself. This experiment adds no retained frame state. The candidate passed 33 mapped-frame, occurrence and CallSite ordinal tests and WebGraph Detekt.

For faster attribution, both native macOS arm64 orders ran the trusted corpus verification directly on the same 64 ordinary v4 graphs. Each arm had a fresh JVM, measured 4 GiB G1 heap, the pinned input JARs and the original compiled checks. The verification covers every saved graph and checks class shards, saved identities, the persisted CallSite index, mapped result semantics, resources and cross-graph distribution evidence. Both orders passed and the saved input files retained their identities, sizes and modification times. No query percentile or construction acceptance is derived from this readback-only boundary.

| Order | CPU, s | Wall, s | Process peak RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 77.128511 → 72.258016 (−6.31%) | 62.134 → 57.872 (−6.86%) | 2,173,321,216 → 1,886,126,080 (−13.21%) |
| BA | 77.040158 → 72.230611 (−6.24%) | 61.385 → 58.701 (−4.37%) | 1,875,984,384 → 2,168,061,952 (+15.57%) |

CPU and wall savings repeat. Peak RSS moves in opposite directions and its BA observation exceeds 5%. Keep the isolated change available for cumulative validation. The covered readback path has a positive CPU result; no memory waiver, full construction acceptance or latency recovery follows. Raw receipts and the diagnostic runner are under `/private/tmp/graphite-macos-real64-11e/mapped-frame-ordinal/`.

### Cumulative construction against main

A fixed-order native macOS arm64 pair compared main `b197eef15` and exact `fc8768986`. Both built the same 64 real JAR shards from scratch, saved them and passed the complete trusted readback. Graph source-shard identities matched. The arms used the same JDK 17, G1, measured 4 GiB maximum heap, independent temporary directories and byte-identical trusted JMH classes. Every candidate output used the ordinary v4 catalogue.

| Metric | Main | Candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 230.464 | 310.579 | +80.115 | +34.76% |
| Fork user and system CPU, s | 337.074 | 423.349 | +86.274 | +25.60% |
| Peak fork RSS, bytes | 3,085,385,728 | 2,719,645,696 | −365,740,032 | −11.85% |

The complete construction CPU exceeds 5% in this pair. The observed full-fork RSS is below the main value. That observation covers a different boundary and comparator from the mixed incremental readback RSS results, which remain in the record. The readback optimization remains isolated with its measured repeatable benefit. The fixed-order cumulative run does not isolate how much work changed in individual phases or establish acceptance. Raw receipts are under `/private/tmp/graphite-macos-real64-11e/mapped-frame-ordinal/cumulative-construction/`.

A separate diagnostic overlay now marks consecutive fork-process CPU windows for fixture preparation, analysis, source verification, save, mapped readback, distribution scans, final corpus verification and the saved-facts oracle. Both product JMH jars built successfully with the same instrumented harness bytes. A collector smoke test passed in both jars. The overlay is prepared in the experiment directory. The phase workload has not run and the uninstrumented pair above remains the construction measurement.

### Matched construction CPU by phase

A separate native macOS arm64 diagnostic ran `fc8768986` before `b197eef15`. Both used the same instrumented JMH classes, JDK, measured 4 GiB G1 heap, four pinned JARs and all 64 shards. Both completed fresh build, save, mapped readback and saved-facts checks. Candidate outputs used the ordinary v4 catalogue. Whole-fork CPU was 333.729 s on main and 412.195 s on the candidate (+78.466 s). Summed contiguous process-CPU intervals leave 0.071 s and 0.074 s outside the ledger, respectively. This pair serves attribution. The uninstrumented run remains the construction comparison.

| Phase | Main CPU, s | Candidate CPU, s | Difference, s |
| --- | ---: | ---: | ---: |
| Product save and publication | 56.815 | 109.379 | +52.564 |
| Final corpus verification | 50.181 | 66.933 | +16.752 |
| Per-shard mapped readback verification | 31.083 | 39.331 | +8.248 |
| Cross-graph distribution scan and manifest writes | 8.993 | 12.748 | +3.755 |
| Product load | 130.849 | 132.322 | +1.473 |
| Harness source oracle | 13.808 | 11.798 | −2.010 |
| Fixture preparation | 41.906 | 39.490 | −2.416 |

The save increase repeats across Android, Tika, Hive and Kotlin compiler shards, with additional CPU of 20.431, 9.749, 14.533 and 7.851 s, respectively. Process CPU includes background JVM threads. Each phase describes a time interval and may include their work. The earlier matched JFR recordings independently contain 1,173 candidate native save samples. Of these, 627 sample a positional write in the exact temporary key index, including 387 on key inserts and 240 on deferred reference targets. These are sampled stacks, without a conversion to CPU time. The resolved hotspot is the length-prefix and payload writes in `FactKeys.append` during final qualified-fact validation. This supports batching writes to the private scratch files while preserving exact key and target checks. The phase ledger, raw receipts and stack counts are under `/private/tmp/graphite-macos-real64-11e/mapped-frame-ordinal/phase-construction/`.

## Attempt 140 — batch temporary fact key writes (2026-12-05)

Candidate `6c144c578` batches the append-only scratch keys and deferred reference targets identified by the phase and JFR attribution. Each file has one bounded 64 KiB tail. Prefix and payload stay together, original addresses remain valid across flushes, and oversized keys use the file directly. Exact reads and comparisons work on both sides of the boundary, including hash collisions. Closed or interrupted operations retain their failure behavior. The writer still validates the emitted fact inventory, references and coverage before publication.

The exact candidate passed 37 JVM tests, zero skips, and Core Detekt. Coverage includes empty, buffer-sized and oversized keys, collisions and index growth, missing deferred targets, interruption, publication rollback and fact-bearing graph round trips. Both product jars contained byte-identical trusted benchmark classes.

The fixed-order native macOS arm64 pair compared `fc8768986` and `6c144c578` using the same 64 real JAR shards and measured 4 GiB G1 heap. Both performed fresh construction and save, completed mapped readback and passed the trusted checks. Both emitted ordinary v4 catalogues. An independent content comparison matched all 576 saved fact files across the 64 graph pairs, including catalogues, seals, record payloads and qualification payloads.

| Metric | Parent | Candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 313.175 | 295.908 | −17.267 | −5.51% |
| Fork user and system CPU, s | 421.728 | 400.167 | −21.561 | −5.11% |
| Peak fork RSS, bytes | 2,854,649,856 | 3,017,359,360 | +162,709,504 | +5.70% |

The first incremental comparison supports retaining the candidate for validation. Its RSS observation exceeds 5% over its parent in this order. The raw record keeps the full observation; repeatability and the cumulative comparison with main remain open. No resource waiver follows from the CPU savings. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/buffer-fact-key-appends/native-pair/`.

### Reversed incremental order

The second native macOS arm64 pair ran the same `6c144c578` candidate before the same `fc8768986` parent. Each arm used a fresh fork, the same 4 GiB G1 heap, pinned input and trusted checks. Both completed all 64 builds, saves and mapped readbacks. The independent content comparison again matched 576 saved fact files, including every catalogue, seal and payload across all 64 pairs.

| Metric | Parent | Candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 307.886 | 298.554 | −9.333 | −3.03% |
| Fork user and system CPU, s | 414.897 | 398.673 | −16.224 | −3.91% |
| Peak fork RSS, bytes | 3,415,916,544 | 2,750,234,624 | −665,681,920 | −19.49% |

The complete construction CPU improvement repeats across the two orders. Peak RSS moves in opposite directions. The earlier +5.70% observation remains outside the incremental 5% limit. Retain the candidate for cumulative verification against main. These incremental pairs leave cumulative construction and query latency acceptance open. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/buffer-fact-key-appends/native-pair-ba/`.

### Cumulative construction and corpus equivalence

The fixed-order native macOS arm64 pair compared main `b197eef15` with exact `6c144c578`. Both forks built the same 64 pinned JAR shards under 4 GiB G1, completed save and mapped readback, and passed the trusted output checks. The compiled harness classes matched byte for byte.

| Metric | Main | Candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH build/save/readback, s | 229.110 | 293.771 | +64.661 | +28.22% |
| Fork user and system CPU, s | 316.550 | 404.981 | +88.431 | +27.94% |
| Peak fork RSS, bytes | 3,104,358,400 | 2,812,493,824 | −291,864,576 | −9.40% |

The build/save CPU exceeds the 5% limit in this pair. The complete-process peak RSS observation is within the limit. This pair compares against main and the prior incremental pairs establish the batched writer's improvement within the candidate line. Their own CPU and RSS baselines remain in the record.

Both sides' saved outputs matched the corpora used by the earlier native AB/BA comparison. Independent checks matched the workload fields and every saved file across the corresponding 64 shards per side, 1,536 files for main and 2,112 for ordinary v4. The native product source closure is identical between `80e6ad379` and `6c144c578`. The prior native load and query evidence remains applicable for its recorded workloads and controls. C4 case latency and cumulative construction acceptance remain open. Evidence is under `/private/tmp/graphite-macos-real64-11e/buffer-fact-key-appends/cumulative-construction/`.

### Saved-fact validation diagnostic

A shorter native arm64 diagnostic validated the same 64 saved v4 graphs in each arm. The two fresh 4 GiB G1 JVMs used `fc8768986` followed by `6c144c578`. Each opened every catalogue and ran the production `validateAll` path over the full inventories, together declaring 1,596,342 records. Both completed all graph validations. The operation boundary starts before opening the first graph and ends following validation of the final graph.

Fork CPU fell from 32.403 to 18.817 s (−13.586 s, −41.93%) and elapsed time fell from 31.456 to 17.359 s. Peak process RSS moved from 810,303,488 to 812,646,400 bytes (+0.29%). This single-order stage diagnostic corroborates the intended validation-path effect and gives a faster feedback cycle. The complete construction results above remain the resource evidence for that operation. Raw data and the diagnostic runner are under `/private/tmp/graphite-macos-real64-11e/buffer-fact-key-appends/saved-fact-validation/`.

## Attempt 141 — observe the physical fact extent per read batch (2026-12-05)

Candidate `d84f86bf7` observes the open file's length once before and once after each batch. Every frame keeps its positive size, upper bound, remaining-byte and exact-read checks. A persistent size change during a batch rejects that batch before yield. The reader closes and reopens at the consumed position, and the final count, byte length and digest checks still run. This relies on the published-generation immutability contract. Arbitrary in-place mutations that restore the length within a batch have a different observation window.

The exact candidate passed 38 JVM tests and WebGraph Detekt. The focused regression truncates a physical input during its last frame's decode and checks that the batch fails before yield. An independent walk of the 64 saved corpora counted 1,597,238 physical frames and 12,855 batches for a single complete pass, including qualifications. That models 1,597,238 old per-frame length observations and 25,710 new per-batch observations. These are counts derived from the bytes and the batch rule. The actual validation may visit some families more than once.

Both native arm64 diagnostic orders compared `6c144c578` with `d84f86bf7` on the same 64 ordinary v4 graphs using fresh measured 4 GiB G1 JVMs. Each opened the full fact inventories through the product reader and completed validation on every graph.

| Order | CPU, s | System CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: | ---: |
| AB | 18.380 → 17.814 (−3.08%) | 2.729 → 2.343 | 16.848 → 15.657 | 818,888,704 → 811,384,832 |
| BA | 18.213 → 18.032 (−1.00%) | 2.636 → 2.348 | 16.196 → 15.948 | 804,028,416 → 794,443,776 |

The CPU and elapsed reductions recur at this boundary, and observed peak RSS also falls in both orders. Keep the scoped change isolated for cumulative comparison. The measured gain is under one CPU second per pair. The diagnostic uses saved graphs and establishes neither fresh construction acceptance nor server query acceptance. Evidence is under `/private/tmp/graphite-macos-real64-11e/fact-frame-batch-extent/saved-fact-validation/`.

### Native 64-shard save-phase attribution

The fixed candidate-first diagnostic compared instrumented builds of `d84f86bf7` and main `b197eef15` on the local macOS arm64 host. Each 4 GiB G1 JMH fork rebuilt, saved, and checked all 64 matching JAR shards. The compiled harness classes matched byte for byte. The audit reconciled the phase totals against measured process CPU with less than 0.08 s unassigned in either arm.

| CPU time, s | Main | Candidate | Change |
| --- | ---: | ---: | ---: |
| Complete JMH operation | 331.630 | 398.489 | +66.858 |
| Product save | 54.914 | 94.350 | +39.436 |
| Fact payload write | — | 14.870 | +14.870 |
| Pre-publication fact validation | — | 13.064 | +13.064 |
| Initial fact binding | — | 5.778 | +5.778 |
| Legacy graph write | 46.535 | 49.892 | +3.357 |
| Manifest write | 8.345 | 10.374 | +2.029 |
| Mapped readback oracle | 31.581 | 40.386 | +8.805 |
| Final corpus oracle | 49.368 | 62.445 | +13.078 |

The fact payload interval includes reading the producer spool, validating rows, rebinding node references, and encoding and writing the resulting frames. Together, payload writing and pre-publication fact validation account for 27.934 s of candidate save CPU. Attribute those paths further before changing their representation or validation. The mapped readback and final corpus oracle ran outside product save. Complete elapsed time was 232.883 → 297.881 s and peak JVM RSS was 3,384,410,112 → 2,730,606,592 bytes. This fixed-order instrumented comparison is for diagnosis. The uninstrumented cumulative build comparison above remains the latest acceptance evidence. Raw data, harness hashes, and the phase audit are under `/private/tmp/graphite-macos-real64-11e/save-subphase-attribution/`.

### Current writer and validation stack attribution

A second run profiled only the same instrumented `d84f86bf7` JMH artifact on native macOS arm64. Its 4 GiB G1 fork rebuilt, saved, and checked all 64 matching source shards. The profile run measured 14.863 s of JVM CPU within fact payload writing and 14.209 s within pre-publication validation. Sampling increases and redistributes measured JVM work, so these times serve as diagnostics.

The stack audit kept execution and native-method samples separate. Among 596 payload-write execution samples, 220 were in spool framing, 129 in JSON tree parsing, and 89 in compact encoding. SHA-256 compression accounted for 218 of the 220 spool-framing samples. Allocation samples point to the JSON reader and UTF-8 decoding buffers on spool reads, and to temporary maps and output buffers on compact encoding. Allocation weights estimate the allocation stream and cannot be treated as live heap or CPU time.

During pre-publication validation, 97 of 105 native-method samples were within the exact key index. Sequential replay of pending targets accounted for 42 positional read samples. Looking up those targets in the primary key file accounted for another 36. These stack counts support buffering the sequential replay while preserving the hashed lookup and full key comparison. A change to the physical format, producer scope digest or published validation would need separate evidence. The recorded native JDK 17 reported both SHA flags disabled even when requested explicitly. No JVM flags were changed for the profile or previous comparisons.

The raw recording, folded samples, source and heap checks, and classification scripts are under `/private/tmp/graphite-macos-real64-11e/payload-write-profile/`.

## Attempt 142 — buffer sequential replay of deferred fact keys (2026-12-05)

Candidate `c2ee8a0a8` scans deferred targets in order using a 64 KiB stream over the private scratch channel and then the unflushed tail. It checks each frame against the remaining bytes and observes channel openness and thread interruption per key. Repeated validation rewinds the stream. The primary key search, duplicate handling, exact byte comparisons and publication integrity checks use their existing paths.

The exact candidate passed 34 focused Core/WebGraph tests with zero skips, including the Rust v4 to JVM comparison with its matching v3 fixture, and passed Core Detekt. Independent code review checked repeat scans, replay after append, oversized keys, hash collisions and channel lifetime. The first focused run reported one fixture-dependent skip. After supplying the two matching fixtures, the fixture run executed with the Gradle build cache disabled.

Both diagnostic orders used fresh native 4 GiB G1 JVMs and validated all 64 ordinary v4 graphs through the production reader.

| Order | Total CPU, s | System CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: | ---: |
| AB | 18.144 → 16.935 (−6.67%) | 2.568 → 1.551 | 17.296 → 15.309 | 809,140,224 → 809,254,912 |
| BA | 18.084 → 16.871 (−6.70%) | 2.327 → 1.557 | 16.540 → 15.327 | 817,201,152 → 778,518,528 |

Retain this verified incremental improvement. The measured CPU gain is about 1.21 s in saved-fact validation. The cumulative build/save and server latency gates still require their end-to-end comparisons. The candidate, raw receipts and audit are under `/private/tmp/graphite-macos-real64-11e/sequential-fact-target-replay/`.

## Attempt 143 — attribute remaining warm C4 request latency (2026-12-05)

The trusted benchmark ranks twenty complete responses to each case at C4. The separately sampled C1 results cannot substitute for those ranks. In the previous uninstrumented cumulative pair, 34 p50 and 30 p95 readings increased in AB, and 24 p50 and 23 p95 readings increased in BA. Those counts describe the 73 individual comparisons. The protocol defines no pooled quantile or across-order acceptance rule.

The source for the latest JVM-only candidate `c2ee8a0a8` still has the native product source closure of `80e6ad379`. The diagnostic used `b197eef15` and `80e6ad379` with the same request-phase overlay on each native build. A fresh server in each arm read its corresponding saved corpus. Both orders used eight Rayon workers and the existing 73-case workload, including first-use, warmup, C4 pressure and separately timed C1. The audit independently verified each body's length and SHA-256 and the 64 distinct graph IDs per request. Both corrected pairs passed all eight controller checks and matched 9,198 complete typed responses each. The first AB had matching responses and failed the semantic gate because the diagnostic head lacked its product-identity sidecar. The raw run was retained and both predeclared orders ran in a fresh directory after generating that receipt from the exact instrumented commit.

| Case and rank | AB complete, ms | BA complete, ms | Change attributable to the ranked request |
| --- | ---: | ---: | --- |
| Regex p95 | 0.535 → 0.836 | 0.921 → 1.041 | Executor reduced by 0.026 and 0.030 ms. The unpartitioned time before headers increased by 0.327 and 0.153 ms. |
| Dense wrapped DISTINCT p50 | 2.823 → 3.052 | 3.084 → 3.108 | Executor wall increased by 0.180 and 0.054 ms. Separately ranked median owner-thread CPU increased by 0.179 and 0.153 ms. |
| Zero-result parameterized p95 | 0.267 → 0.530 | 0.651 → 0.688 | Executor increased by 0.032 and 0.027 ms. The unpartitioned time before headers increased by 0.227 and 0.007 ms. |
| Relationship histogram p95 | 18.594 → 1.584 | 21.928 → 1.712 | Executor wall fell by 17.174 and 20.421 ms. |

The unpartitioned interval includes client/runtime/HTTP work and handler time before dispatch. The diagnostic cannot isolate scheduling from route overhead. For the regex tail, subdivide that boundary before changing query execution. For dense wrapped DISTINCT, examine work within the owner-thread portion of the existing fast path. Each statement refers to the observed diagnostic distribution. Phase instrumentation affects the timing and the previous uninstrumented latency comparison remains open. All ranks, the fixed protocol, binary hashes and the first failed run are under `/private/tmp/graphite-macos-real64-11e/cumulative-c4-request-attribution/`.

### Selection and provenance replay inside dense wrapped DISTINCT

Matched native diagnostic builds of main `b197eef15` and `80e6ad379` added the same probes around both fused DISTINCT passes and their projections. The fixed 64-graph, 73-case AB and BA runs each passed eight controller checks and matched 9,198 complete typed responses. The audit matched response length and SHA-256 and checked each request's 64 graph IDs. The first compile of the probe used the wrong Rust pattern for a property expression and never launched a server. The corrected probes were built in isolated checkouts and did not change the product.

Both arms projected 262 input rows in the initial pass and 885 in the replay for the focused case. In C4, the separate per-phase medians for initial projection increased from 0.125 to 0.191 ms and from 0.123 to 0.202 ms. Replay projection increased from 0.333 to 0.577 ms and from 0.325 to 0.601 ms. The rest of replay includes scan and provenance merge, and moved differently, so these phase medians cannot be added to a percentile. C1 observations also showed increased projection time on both passes. The probe times each projected row and adds overhead. It separates the projection cost from a difference in input count, while leaving uninstrumented latency acceptance open.

Both passes evaluate each of the four scalar projections separately. The existing non-DISTINCT compact scan can read those fields from one checked record. The measured projection costs support adapting that shared read where the DISTINCT projection admits it, with the same selected-field validation, projection names and source provenance. The phase data, fixed protocol and initial build failures are under `/private/tmp/graphite-macos-real64-11e/cumulative-dense-distinct-attribution/`.

## Attempt 144 — complete DISTINCT provenance for non-text projected values (2026-12-05)

A limited cross-graph DISTINCT may stop choosing rows before visiting every selected graph. If its first projected property was null or numeric, the string replay filter could not be built. The old path then omitted provenance replay. The regression reproduced a row with only `first` despite the same row appearing in `first` and `second` in the complete result.

Candidate `9f6cd2bed` uses the existing narrowed replay when its filter exists. Otherwise it reuses the original predicate and scan/hop plans to replay matches, merging graph IDs only into the keys already selected. The selection order and LIMIT are unchanged. Existing matching, integrity checks, cancellation and work charging still govern the replay. Null and integer first projections passed the regression, all 503 Cypher library tests passed with no skips, and strict Cypher library Clippy passed.

An independent HTTP check registered the same 64 v4 graphs in parent `80e6ad379` and the candidate. It requested a limited two-column DISTINCT over a missing property and callee name. A separate complete query using the returned callee name established all 64 contributing graph IDs. The parent included 1 of 64 and the candidate included all 64. The preliminary one-column check omitted the extra distinct value needed to observe the faulty prefix and also assumed that a null property was serialized explicitly. Its response is retained. The finished check uses the declared column and the API's existing null representation.

Both uninstrumented cumulative orders against main `b197eef15` passed the eight controller checks and matched all 9,198 complete typed responses per order. The unchanged 73-case workload retains open latency and resource results. The focused dense wrapped DISTINCT C4 p95 was 2.891 → 3.421 ms in AB and 3.525 → 3.860 ms in BA. Loading CPU increased by 9.49% in AB and 3.98% in BA. All observed phase peak RSS values were within 5%. These are cumulative comparisons. The correctness fix does not establish latency recovery or a cause for the variable loading result. Source, test logs, releases and complete HTTP receipts are under `/private/tmp/graphite-macos-real64-11e/distinct-nontext-provenance/`.

## Attempt 145 — share checked CallSite projection across DISTINCT passes (2026-12-05)

Candidate `cffdd3d` shares the compact scan's checked CallSite frame and scalar-field decoding with each of the two fused DISTINCT passes. It applies to two to four direct properties of the scanned node, with an empty seed, cross-graph DISTINCT, no ORDER BY and no work budget. Both passes keep their predicates, row/provenance merge, aliases and limits. Non-CallSites, unsupported projections and invalid selected string IDs use the existing evaluator. The focused test checks that corrupt unused fields can remain unread, that invalid selected fields still fail in projection order, and that successful rows include both source graphs.

The exact candidate passed 23 focused tests and strict Cypher library Clippy. Both native macOS arm64 orders ran the original 73-case suite with the same 64 v4 graphs and eight Rayon workers per arm. Each passed all eight control checks and matched 9,198 complete typed responses.

| Warm dense wrapped DISTINCT | AB, parent → candidate, ms | BA, parent → candidate, ms |
| --- | ---: | ---: |
| C4 p50 | 2.824 → 2.613 (−0.211) | 3.301 → 2.688 (−0.613) |
| C4 p95 | 3.086 → 2.821 (−0.265) | 3.515 → 2.986 (−0.529) |
| C1 p50 | 2.708 → 2.486 (−0.222) | 2.959 → 2.565 (−0.394) |
| C1 p95 | 2.774 → 2.698 (−0.076) | 3.092 → 2.675 (−0.416) |

The focused p50 and p95 improved in both orders. C4 timing directions across the rest of the suite were order-sensitive. The complete suite recorded increases in 72 p50 and 71 p95 readings in AB and in 3 p50 and 10 p95 readings in BA. Pressure CPU increased by 0.21% and 1.15%. Load and first-use CPU and peak RSS for all three phases stayed within 5% in both incremental pairs. Pressure elapsed increased by 57.748 ms in AB and decreased by 40.419 ms in BA. Retain the scoped, repeated gain. The order differences prevent broader latency attribution from these pairs. Evidence is under `/private/tmp/graphite-macos-real64-11e/distinct-shared-callsite-projection/`.

### Cumulative native comparison

The exact candidate passed all 504 Cypher library tests with no skips. The uninstrumented candidate also ran both orders against `b197eef15`. Both passed the eight controller checks and matched 9,198 complete typed responses per pair. The separate 64-graph HTTP regression retained all 64 source IDs after the non-text replay correction. The old native reader reported only one.

| Warm dense wrapped DISTINCT | AB, main → candidate, ms | BA, main → candidate, ms |
| --- | ---: | ---: |
| C4 p50 | 2.795292 → 2.636458 (−0.158834) | 2.948916 → 2.751625 (−0.197291) |
| C4 p95 | 3.334292 → 3.333458 (−0.000834) | 3.269667 → 2.980459 (−0.289208) |

The focused case recovered in both measured orders. The AB p95 difference is 0.834 µs. The full per-case latency gate remains open, including the regex C4 p95 at 0.582 → 0.818 ms and 0.780 → 0.949 ms. The complete suite recorded 54 and 52 positive p50 deltas and 53 positive p95 deltas in each order. Any post hoc pooling would change the accepted sampling boundary.

First-use CPU fell by 14.12% and 15.97%, and pressure CPU by 76.64% and 77.20%. All three phase peaks stayed inside the RSS limit. Loading CPU rose by 8.36% in AB and 4.21% in BA, so the loading CPU gate remains open. The changes affect query projection and do not establish the cause of loading variation. Build/save acceptance remains separate.

## Attempt 146 — measure the remaining regex tail across the HTTP route boundary (2026-12-05)

Diagnostic builds of main `b197eef15` and the retained native candidate `cffdd3d` added identical clocks around the Axum route, handler entry, registry acquisition, permit preparation, worker dispatch, execution and response construction. Both orders ran the existing workload on the local arm64 host with eight Rayon workers and fresh server processes. Each passed the eight controller checks. The independent audit verified complete response bodies, hashes, per-case timings and 64 graph IDs for all 9,198 responses per pair.

| Regex p95 request stage | AB, main → candidate, ms | BA, main → candidate, ms |
| --- | ---: | ---: |
| Through complete HTTP body | 0.551417 → 0.729125 | 0.764000 → 0.847292 |
| Axum route elapsed | 0.259583 → 0.245000 | 0.262750 → 0.222125 |
| Registry acquisition, inside route | 0.004959 → 0.001042 | 0.002333 → 0.001208 |
| Executor elapsed, inside route | 0.212209 → 0.198625 | 0.209833 → 0.185000 |
| Time before headers outside the route timer | 0.263834 → 0.467542 | 0.477209 → 0.597625 |

For both requests ranked at p95, the candidate used less time in the measured route and more before headers outside it. Registry acquisition includes lock wait and source collection. These data do not support changing registry ownership or query evaluation for the regex difference. The residual includes any work before the outer Axum layer or after it returns, together with HTTP transport and client scheduling. The probe does not separate those contributors. The fixed uninstrumented latency gate remains open. The scratch patch, run protocol, request receipts and independent split are under `/private/tmp/graphite-macos-real64-11e/cumulative-cypher-route-attribution/`.

## Attempt 147 — decode framed JVM fact roles without intermediate JSON maps (2026-12-05)

Isolated candidate `54511fa` streams the record role table and the tagged value wrapper. Nested payloads continue using the same strict JSON and fact-value readers. It preserves recorded role order, accepted field order, duplicate detection, limits, local reference expansion and transport errors. The source review found a different first-reported error is possible when a malformed record has multiple independent defects.

Thirty focused WebGraph tests and strict Detekt passed. The tests include the Rust v4 to JVM comparison with matching v3 input, and differential acceptance and rejection against the existing tree decoder. The initial Detekt failure was fixed before building the measured candidate.

Both native diagnostic orders opened and completely validated the same 64 ordinary v4 graphs in fresh 4 GiB G1 JVMs, with `c2ee8a0a8` as the JVM parent.

| Order | CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 16.874 → 16.460 | 15.915 → 15.780 | 813,039,616 → 823,164,928 |
| BA | 16.799 → 16.904 | 14.833 → 15.141 | 817,397,760 → 830,570,496 |

The small CPU and elapsed reductions did not repeat. Peak RSS rose in both orders. The result does not justify composing a second record parser or running an expensive cumulative construction test for this candidate. The retained native and JVM code remains at `cffdd3d` and the JVM changes already included there. Evidence and all results are under `/private/tmp/graphite-macos-real64-11e/stream-fact-record-envelope/`.

## Attempt 148 — reuse validated staged fact seals when publishing the manifest (2026-12-05)

The session publication path previously hashed each fact payload for the manifest and then read and hashed it again during mandatory semantic validation. Candidate `5f068f1` writes the manifest after full validation. It uses the actual post-callback base hashes and the fact payload seals confirmed by complete validation. Every local family and qualification stream, including empty ones, still reaches record count, byte length and SHA-256 verification. Other files still use the manifest's ordinary hashing path. Reused files must still exist at their verified size. This relies on exclusive ownership of the unpublished stage between validation and publication. Ordinary manifest writers and readers keep their existing behavior.

All 51 focused tests passed with no skips, and strict WebGraph Detekt passed. A new regression changes a syntactically valid payload of the same size in the last producer callback and checks that publication fails and the stage is removed. Existing tests cover changes to base files after callbacks and the precedence of an explicit fold report. Independent review confirmed complete family and qualification consumption and that supplied snapshots cannot contribute entries to the local manifest.

The paired diagnostic ran the real final publication methods in fresh native macOS arm64 4 GiB G1 JVMs on private copies of the same 64 v4 graphs, in both orders. Setup ran before timing. Every resulting manifest matched its original byte for byte, and the independent audit rehashed all 2,048 listed files per arm.

| Order | CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 20.386 → 19.744 | 18.870 → 18.814 | 809,582,592 → 802,930,688 |
| BA | 20.685 → 19.790 | 19.280 → 18.858 | 791,166,976 → 807,682,048 |

The CPU reduction is 0.642 s and 0.895 s. Peak RSS changed by −0.82% and +2.09% relative to the JVM parent `c2ee8a0a8`. Retain the reduction as a publication-stage improvement. The two pairs do not measure analysis or payload writing. Evidence is under `/private/tmp/graphite-macos-real64-11e/manifest-after-fact-verification/`.

A fresh production build of `5f068f1` subsequently rebuilt all 64 matching JAR shards in a 4 GiB G1 JMH fork. The trusted compiled harness classes matched the saved baseline. All producer-output checks and mapped readbacks passed. Independent comparison found identical workload fields and all 2,112 output files byte for byte against the previously verified ordinary v4 corpus. The single head run measured 289.239 s elapsed, 386.953 s fork CPU and 3,059,089,408 bytes peak RSS. It establishes fresh output equivalence. The historical main run remains a separate observation and has not been rerun as a matched cumulative pair for this head.

## Attempt 149 — initialize the exact validation key index from bounded inventory counts (2026-12-05)

The real64 catalogue counts describe 3,192,620 record and semantic-identity keys. At the original 64-slot starting capacity, a model of the existing growth rule predicts 704 growths and 8,450,048 old slots read during rehashing. The model derives these counts from the 64 inputs and does not time the implementation.

Candidate `c098e6b` uses the declared occurrence counts and identity roles to size the initial index. The hint saturates before multiplying and stays within the existing slot-cache capacity. Exact insertion, full-key comparison, count verification, reference replay and growth remain active. The new test checks maximum declared hints, exact hash collisions and missing then resolved targets. All 47 focused Core and WebGraph tests passed with no skips. Core Detekt passed.

Both native macOS arm64 diagnostic orders completely validated the same 64 ordinary v4 graphs with fresh 4 GiB JVMs.

| Order | CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 16.906 → 16.384 | 15.562 → 14.215 | 831,684,608 → 805,437,440 |
| BA | 16.879 → 16.458 | 14.681 → 14.327 | 804,208,640 → 803,110,912 |

Retain the repeated CPU and elapsed reductions, with RSS lower in both orders. These observations cover saved-fact validation for `c098e6b`. The latest fresh full-construction and byte-equivalence proof above covers `5f068f1`. The cumulative construction comparison follows below. Raw phase evidence is under `/private/tmp/graphite-macos-real64-11e/fact-inventory-key-capacity/`.

### Cumulative construction against main after the validation changes

The fixed uninstrumented macOS arm64 AB pair rebuilt the same 64 real JAR shards with main `b197eef15` and the exact retained candidate `c098e6b`. Both used the matching trusted JMH harness and fresh 4 GiB G1 forks. Both completed save, mapped readback and product-output verification. Independent checks matched every input shard and the saved corpus bytes against prior outputs: 1,536 files for main and 2,112 for the ordinary v4 candidate.

| Complete JMH operation | Main | Candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| Elapsed, s | 229.777 | 286.271 | +56.494 | +24.59% |
| JVM user and system CPU, s | 324.417 | 389.632 | +65.215 | +20.10% |
| Peak JVM RSS, bytes | 3,099,082,752 | 3,417,833,472 | +318,750,720 | +10.29% |

Construction CPU and peak RSS both exceed their limits in this authoritative matched pair. The earlier standalone candidate run and the prior paired results are retained as separate observations. This pair does not isolate the cause of its peak RSS. The cumulative run and its audit are under `/private/tmp/graphite-macos-real64-11e/fact-inventory-key-capacity/cumulative-construction/`.

### Current saved-fact validation stacks

Before the cumulative pair, a separate 4 GiB G1 JVM on the same host profiled exact `c098e6b` while it checked all 64 saved v4 graphs. Within publication-style fact validation, the largest execution-sample groups were scratch key SHA-256 (141 of 433), compact wire decoding (109) and frame digest work (90). Of the 50 native-method samples within validation, 27 were positional reads in exact primary-key lookup. These counts identify active code paths and do not give CPU seconds or per-file syscall totals. There were no detected JFR data-loss events. The strict saved-file SHA-256 seals are distinct from scratch key hashing, and remain in force. The recording and classification are under `/private/tmp/graphite-macos-real64-11e/fact-inventory-key-capacity/validation-profile/`.

## Attempt 150 — compare exact scratch keys with a bounded read buffer (2026-12-05)

Candidate `665fa80` compares a hash candidate against the stored bytes. A normal persisted key uses one positional read of its length and bytes into a reusable buffer. The read stops at the persisted extent, including when a colliding key is shorter than the queried key at EOF. Oversized keys compare in chunks, and tail-resident keys compare directly. Full equality, probing, reference validation and interruption checks remain active. The implementation operates on the exclusively owned scratch index. An early mismatch can stop without reading the rest of a stored key. The published fact payload definition and byte validation are unchanged.

All 48 focused Core and WebGraph tests passed with no skips, and strict Core Detekt passed. New coverage forces collisions across the on-disk/tail boundary and across chunks, including a difference in the last byte. Both native macOS arm64 orders fully validated the same 64 saved v4 graphs in fresh 4 GiB JVMs.

| Order | CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 16.786 → 15.982 | 15.690 → 14.288 | 829,587,456 → 785,285,120 |
| BA | 16.645 → 15.967 | 14.760 → 14.095 | 793,493,504 → 816,857,088 |

Retain the repeated CPU and elapsed reductions. The RSS observations vary by order and remain inside the incremental limit. The raw evidence and lint corrections are under `/private/tmp/graphite-macos-real64-11e/compare-fact-key-bytes-in-place/`. The full paired construction results above apply to its parent `c098e6b`.

An independent walk of the verified v4 rows reconstructed the pending-target order, excluding separately validated qualifications. Of 1,740,442 reference occurrences, 1,314,546 repeat the previous exact target and 1,602,810 match one of the two most recent distinct targets. These counts predict opportunities for coalescing within the validation replay. They do not measure CPU or authorize omitting any membership check that was not already performed. The model and per-graph data are `target-order.py` and `target-order.json` in the same evidence directory.

## Attempt 151 — coalesce adjacent exact target checks in the validated replay (2026-12-05)

The verified real64 target order shows that 75.53% of pending reference occurrences repeat the immediately preceding exact key. Candidate `f30ea81` still consumes each pending frame, including its length and interruption checks. After an exact membership lookup succeeds, the next identical key can reuse the successful result in the same fixed primary index. Distinct keys still perform the normal hash, full comparison and missing-target check. The previous key is local to one replay and is never retained across graph validations. The test forces hash collisions, checks the count of actual lookups, and appends a missing target to verify it is still rejected.

All 49 focused Core and WebGraph tests passed with no skips, and strict Core Detekt passed. Both native 4 GiB JVM orders fully validated the same 64 real v4 graphs.

| Order | CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 16.109 → 15.277 | 14.038 → 12.860 | 842,072,064 → 816,365,568 |
| BA | 15.926 → 15.105 | 13.571 → 12.804 | 806,502,400 → 807,714,816 |

Retain the repeatable stage benefit. RSS moved by −3.05% and +0.15% relative to the direct parent. These stage results do not replace the current cumulative construction failure or native acceptance. The exact patch, tests and independent resource audit are under `/private/tmp/graphite-macos-real64-11e/coalesce-adjacent-fact-target-checks/`.

## Attempt 152 — attribute the construction peak to a measured phase (2026-12-05)

The exact retained `f30ea81` candidate completed native macOS arm64 construction and independent readback for all 64 real graphs under a 4 GiB G1 heap. All 2,112 persisted files matched the previous uninstrumented candidate corpus by SHA-256. The instrumented JVM used 392.273 s CPU over 297.493 s wall and reached a kernel lifetime peak RSS of 3,162,718,208 bytes. The phase ledger accounted for 392.211 s of process CPU and located the final increase in peak RSS inside the legacy graph write. At entry RSS was already 3,155,099,648 bytes. During that interval the kernel high-water mark rose by 4,980,736 bytes, while sampled heap used fell from 2,048,089,808 to 889,037,480 bytes. Heap samples were taken at the boundaries. They give neither the exact heap occupancy at the RSS peak nor its memory composition.

The measured save phases used 89.177 s CPU in total, including 48.421 s for the legacy graph write, 15.162 s for the fact payload, 10.345 s for final validation, and 11.903 s for the two legacy binding passes together. The fact phases can contribute to collection pressure across phases. The interval that set the kernel peak gives no causal attribution for the retained memory. In particular, this run gives no basis for treating final validation alone as the source of excess peak RSS.

Only the candidate was instrumented in this run. Its RSS differs materially from the previously paired candidate observation. Background `mediaanalysisd` CPU was also visible during one progress sample. Neither observation establishes the cause of the difference. The matched uninstrumented construction comparison retains its two failing resource conclusions. Raw phase and GC logs, native process receipts and the exact corpus audit are under `/private/tmp/graphite-macos-real64-11e/phase-rss-current-construction/results/`.

## Attempt 153 — preserve provenance when a projection overwrites an output name (2026-12-05)

The cross-graph bounded DISTINCT replay could choose an earlier property as its filter when a later return item reused that output name. The row already held the later item's value. Comparing that value to the earlier property could omit contributing graphs. The red regression reproduced a loss of the second graph with the selected row value and the duplicate column names intact.

Local candidate `f31a6a1` derives the replay filter from a surviving projected property using the same column names as projection. A later plain property can supply the filter. If every plain property has been overwritten by an expression, provenance completion uses the existing scan. The regression covers both cases. All 505 Cypher tests passed before the final test-only Clippy cleanup, and the module passed strict all-targets and all-features Clippy afterward.

The native HTTP reproduction loaded and queried the 64 freshly rebuilt graphs from Attempt 152. The existing candidate returned one contributing graph for the selected row. The fix returned all 64, agreed with an independent unbounded query using the effective column's property, and preserved the two headers and every other response field. The unbounded oracle responses were byte-identical across both binaries. Raw HTTP responses and test logs are under `/private/tmp/graphite-macos-real64-11e/repeated-output-alias-provenance/`. This verifies query correctness on the representative corpus. The cumulative native performance gate remains open for this revision.

## Attempt 154 — reuse the node-domain check from private spool replay (2026-12-05)

Candidate `7e46fa2` keeps the existing deferred frame and SHA verification and the traversal that changes provisional scopes into the final scopes. The writer skips its separate node-domain copy only for the private, final spool dataset whose base binding matches the write. Arbitrary datasets still receive the ordinary mapping and unrelated-domain rejection. The registry validates every emitted row, and the private stage is checked after writing before publication.

All 26 selected JVM tests ran with no skips, and WebGraph Detekt completed. The new regression reruns the same finished dataset and checks that a same-length alteration to its scratch bytes is rejected. The original test setup accidentally decoded a binary length prefix with the JSON payload, which changed its size before the intended assertion. The revised test preserves the original prefix. The first interoperability invocation paired directories from unrelated producers. The final invocation used the Rust v4 and JVM v3 representations of the same Android shard.

The native 4 GiB diagnostic rebuilt, saved and read back all 64 graphs. All 2,112 files matched the existing candidate corpus by SHA-256. The same instrumentation observed the following adjacent candidate runs. Their JVM parent sources match even though a Rust-only change separates the Git revisions.

| Metric | Parent | Candidate | Absolute change |
| --- | ---: | ---: | ---: |
| Whole fork CPU, s | 392.273 | 391.581 | −0.693 |
| Fact payload phase CPU, s | 15.162 | 15.275 | +0.113 |
| Peak JVM RSS, bytes | 3,162,718,208 | 2,710,061,056 | −452,657,152 |
| Iteration wall, s | 297.493 | 293.261 | −4.232 |

The targeted phase did not show a CPU reduction. The observed lower RSS warrants keeping the tested candidate isolated for a paired repeat. The single-order comparison cannot establish the cause of the RSS difference or clear the cumulative gate. An initial audit script resolved the reference manifest relative to the invocation directory. Resolving the absolute script path recovered the audit without rerunning the workload. Exact artefacts, logs and phase comparison are under `/private/tmp/graphite-macos-real64-11e/bound-fact-spool-replay/`.

## Attempt 155 — derive a flat replay encoding from the declared roles (2026-12-05)

Candidate `c14929c` derives an ordered private layout for definitions whose roles are all required text or local record references. This covers the 1,451,922 MethodDeclaration facts in the exact real64 corpus. Optional roles, nested values and node references use the original spool. Producer identity still incorporates the original length-framed canonical JSON digest. The private replay digest covers the actual flat frame bytes, and decoding enforces strict UTF-8, per-field lengths and full consumption. The existing final publication validation remains in force.

All 27 selected JVM tests ran with no skips and WebGraph Detekt passed. Codec tests include supplementary Unicode, empty and greater-than-65,535-byte strings, truncated and malformed frames, deterministic ordering and fallback eligibility. The initial lint run rejected the combined selection condition. The final implementation checks supported role types separately from the empty-definition case.

The exact native 64-graph build, save and readback matched all 2,112 previously saved files by SHA-256. The instrumentation records the cost of producer observation and spool emission in product load, and the cost of replay in fact payload write.

| CPU or resource metric | Parent | Candidate | Absolute change |
| --- | ---: | ---: | ---: |
| Fact payload phase CPU, s | 15.162 | 7.747 | −7.415 |
| Product load phase CPU, s | 128.776 | 139.846 | +11.070 |
| Whole fork CPU, s | 392.273 | 400.691 | +8.417 |
| Peak JVM RSS, bytes | 3,162,718,208 | 2,798,092,288 | −364,625,920 |
| Iteration wall, s | 297.493 | 289.174 | −8.319 |

The single-order diagnostic shows that the replay path is faster but gives no end-to-end CPU benefit. The two emission formats now both run during product load, so retaining the replay improvement requires reducing the cost of emission. Keep the experiment isolated. The cumulative performance gate is unchanged. Evidence is under `/private/tmp/graphite-macos-real64-11e/flat-fact-spool/`.

## Attempt 156 — emit canonical identity without intermediate wire maps (2026-12-05)

Candidate `f314c5a` writes the canonical JSON identity envelope for the same flat definition layout directly through the reusable Gson writer. It preserves sorted role names, escaping, the full reference fields in the identity digest, the private flat replay format and its independent seal. A focused oracle compares the specialized bytes against the existing canonical encoder. The native 4 GiB run rebuilt all 64 graphs and matched every one of their 2,112 files by SHA-256. All 37 selected JVM tests ran with no skips and WebGraph Detekt passed.

| CPU or resource metric | Generic spool | Flat spool | Flat with direct identity writer |
| --- | ---: | ---: | ---: |
| Fact payload phase CPU, s | 15.162 | 7.747 | 8.835 |
| Product load phase CPU, s | 128.776 | 139.846 | 146.690 |
| Whole fork CPU, s | 392.273 | 400.691 | 399.140 |
| Peak JVM RSS, bytes | 3,162,718,208 | 2,798,092,288 | 2,550,022,144 |
| Iteration wall, s | 297.493 | 289.174 | 279.021 |

The first flat candidate and this specialization both show a faster payload phase and greater whole-fork CPU than the generic spool. The direct writer did not reduce product-load CPU in the observation. The earlier Graphite-only Colima VM was confirmed idle and stopped before this arm, so a difference in elapsed time or RSS cannot be assigned to the source change. All benchmark processes ran directly on macOS. Keep the two flat variants isolated.

An independent frame walk found that all 1,451,922 MethodDeclaration frames in the 64 exact v4 outputs already use the scope-free compact envelope. Their maximum payload size is 6,601 bytes, and there are zero full-frame fallbacks in this corpus. This establishes an opportunity to produce the final compact payload during the single producer traversal. The identity digest would still use canonical frames, but publication could use the already encoded compact frames. The general path must continue to handle any record that requires an explicit final scope and independently validate actual staged bytes. This observation does not establish any performance or compatibility result for such a writer.

The latest matched construction comparison still requires about 48.994 seconds of CPU reduction to meet the 340.638-second ceiling. The current experiment addresses one phase of that gap and leaves the cumulative gate open. Raw measurements and the frame inventory are under `/private/tmp/graphite-macos-real64-11e/flat-fact-direct-identity/`.

## Attempt 157 — publish compact frames already encoded during production (2026-12-05)

Candidate `4a58b3d` uses the same definition-derived layout for canonical identity and compact publication for required text and declared local record references. The producer identity still hashes the exact historical canonical frames. Compact admission uses the final scope's exact encoded width. If any row in a family needs an explicit scope, the whole family uses the existing replay and re-encoding path. The generic dataset facade still yields fresh typed rows.

Only the private finished dataset can copy the prepared family bytes, with matching base binding, declared count and definition. The copy is independent of the scratch file. The catalogue retains the original scratch seal. Final validation reads the staged bytes independently and verifies digest, length, count, definitions, references and qualification after producer callbacks. Neither the public catalogue version nor the ordinary untrusted dataset path changes.

All 38 selected JVM tests ran with no skips. WebGraph Detekt passed after naming the repeated wire keys and the scope digest width. Tests compare the direct and ordinary payloads and catalogues, check exact canonical bytes, cover a near-limit record that forces full replay, and confirm a valid same-byte-length scratch edit fails staged digest verification. The typed variant can be replayed repeatedly with the final scope. It also verifies that subsequent mutation of the scratch file cannot alter a prior copy.

The native candidate-first pair ran with the old Colima instance stopped in both arms, matching JDK 17, 4 GiB G1, the trusted instrumented harness, all 64 source graphs and mapped readback. Each arm independently matched all 2,112 files against the same existing v4 corpus.

| Metric | Retained JVM control `f30ea81` | Candidate `4a58b3d` | Absolute change |
| --- | ---: | ---: | ---: |
| Whole fork CPU, s | 396.416 | 385.618 | −10.798 |
| Product load CPU, s | 142.906 | 140.700 | −2.205 |
| Fact payload CPU, s | 14.817 | 2.541 | −12.275 |
| Iteration wall, s | 283.047 | 273.184 | −9.863 |
| Peak JVM RSS, bytes | 2,675,687,424 | 2,720,956,416 | +45,268,992 |

Keep the candidate with the observed whole-fork CPU and elapsed reductions. RSS increased 1.69% relative to this control. A reverse order is still needed for repeatability. This instrumented pair compares against the retained writer, while cumulative acceptance uses the matching main baseline. Both resource gates remain open on that baseline. The exact source, test logs, raw process and phase receipts and corpus audits are under `/private/tmp/graphite-macos-real64-11e/direct-fact-publication/`.

## Attempt 158 — preserve family identity and shorten temporary reference keys (2026-12-05)

The low-level multi-dataset validator assigned a new ordinal even when a scope and definition pair had already been registered. A later distinct pair could receive the same ordinal. The new regression provides an empty family view twice, then adds an occurrence in a different scope and family with the same queried record ID. The old membership oracle incorrectly reports the absent record as present. Candidate `4f12796` allocates an ordinal only on first encounter. Core passed all 608 tests and Detekt after the red regression.

Candidate `733aba2` uses those exact scoped family ordinals, plus complete record IDs, in temporary semantic keys whose declared identity roles are direct record references. Exact bytes remain the equality authority for scratch index matches. Other identity types keep their previous normalization. The dependency test distinguishes identical record IDs in two independently scoped targets and still rejects a repeated semantic key in the same target scope. The full Core suite passed all 609 tests and Detekt. The initial compile identified a test caller of the generic identity normalizer. The final implementation preserves its default behavior.

The real64 inventory contains 1,596,150 direct reference identity occurrences. Their string scopes and definition keys account for an estimated 198,066,700 bytes of avoidable key material under the old layout. This is a catalogue-based estimate of serialized fields. The validation replays measured actual process resources with fresh native 4 GiB JVMs. Every arm validated all 64 byte-verified v4 outputs from Attempt 157.

| Order | CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 15.072 → 14.305 | 12.760 → 11.965 | 802,652,160 → 829,046,784 |
| BA | 14.982 → 14.394 | 12.713 → 12.099 | 794,951,680 → 813,187,072 |

Keep the repeated CPU and elapsed reductions. The peak RSS increases were 3.29% and 2.29% relative to the direct parent. The temporary layout changes neither published frames nor producer identity. Exact tests, failing regression, census and raw native receipts are under `/private/tmp/graphite-macos-real64-11e/{stable-fact-family-ordinals,ordinal-fact-identity-keys}/`. This stage evidence does not establish cumulative construction or query acceptance.

Local integration `8f3e508` combines the direct publication candidate with the family ordinal fix and the shorter temporary identity keys. The integrated source passed 609 Core and 38 selected WebGraph tests with zero skips or failures. Core and WebGraph Detekt completed. The uninstrumented native build artifact was rebuilt with seven source overlays from the trusted `d1102303` harness. Five central compiled harness classes match the main artifact byte for byte. The original source, integrated test logs and harness receipts are under `/private/tmp/graphite-macos-real64-11e/integrated-fact-publication/`.

## Attempt 159 — compare the integrated candidate with main (2026-12-05)

The native uninstrumented AB run compares main `b197eef15` and integrated `8f3e508` with JDK 17 and the same 4 GiB G1 heap, 64 pinned source shards and trusted JMH check classes. It completed both builds, saves, mapped readbacks and full corpus checks. Main matched all 1,536 expected files and candidate matched all 2,112 expected v4 files by SHA-256. Observed reaped-child CPU is zero on both arms.

| Complete construction operation | Main | Integrated | Absolute change | Relative change |
| --- | ---: | ---: | ---: | ---: |
| JMH elapsed, s | 222.456 | 276.417 | +53.961 | +24.26% |
| JVM user plus system CPU, s | 322.901 | 385.358 | +62.457 | +19.34% |
| Peak JVM RSS, bytes | 2,747,645,952 | 2,917,318,656 | +169,672,704 | +6.18% |

This current pair exceeds both 5% limits. At this measured main baseline, the remaining CPU reduction is 46.312 seconds and the RSS excess above the limit is approximately 32.29 MB. A candidate-arm host sample observed macOS `mediaanalysisd` around one core, and the following sample did not show it in the leading processes. The time spent by that service, and its effect on the individual measurements, are unquantified. Both instrumented stage results and the full raw uninstrumented results remain in the history. This is one order with a failing result, and there is no repeatability claim.

Artifacts, heap guards, controller receipts and a complete independent byte audit are under `/private/tmp/graphite-macos-real64-11e/integrated-fact-publication/cumulative-AB/`.

## Attempt 160 — resolve physical frame ordinals with the authoritative offset (2026-12-05)

The exact integrated v4 corpus contains 19,438,099 physical node records and the same number of occupied lookup offsets across 64 graphs. In every graph, physical owners form a contiguous interval, and each corresponding lookup slot matches the persisted frame start. Only 64 slots are empty. This count comes from the persisted indexes and offsets.

Candidate `a0032ab` uses the lookup ID and first physical owner to predict the ordinal. It accepts the prediction only when the proposed frame start equals the authoritative lookup offset. The existing binary search remains available for mismatches and historical layouts. The shared path still checks frame boundaries, claimed tags, dictionary references, nested framing and cancellation. Keeping the checked ordinal adds no index allocation. The exact candidate passed 29 focused JVM tests and WebGraph Detekt.

Both orders verified all 64 saved graphs with the same trusted readback and fresh 4 GiB G1 JVMs on macOS arm64. The independently checked corpus remained unchanged across all arms.

| Order | CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 68.110 → 63.951 | 52.098 → 48.161 | 2,258,485,248 → 2,060,550,144 |
| BA | 72.363 → 65.520 | 53.533 → 48.516 | 2,083,766,272 → 2,147,418,112 |

The CPU and elapsed reductions repeat. Peak RSS moved by −8.76% and +3.05% relative to `8f3e508`. Retain the candidate for cumulative work. The readback comparison does not settle end-to-end construction or request latency. Source, input counts and receipts are under `/private/tmp/graphite-macos-real64-11e/checked-mapped-ordinal-hint/`.

## Attempt 161 — validate method-node frames before resolving their strings (2026-12-05)

The mapped reader separately preflights and decodes a complete node record. Isolated candidate `4841122` derives a fused path for LocalVariable, Parameter and Return records from the same generated layout. It validates the frame and retains only bounded primitive IDs until exact extent and occurrence-tag checks succeed. Dictionary strings and node objects are materialized afterward. The large-frame, other-node, reference-validation and proof-backed paths retain their existing checks.

The initial fused path materialized parameter strings as their IDs were read. Review identified a decoded-size amplification in late-corrupt frames. The tested candidate defers string resolution until the full frame is valid and keeps large encoded frames on the existing preflight path. The tests check all three admitted kinds, a bad late string ID and the precedence of frame extent over string resolution. Generated bindings matched source. All 24 selected JVM tests passed with no skips and WebGraph Detekt completed after correcting two initial lint findings.

Both native 4 GiB G1 orders read the same 64 saved graphs and passed the trusted corpus checks. The post-run corpus audit matched every saved file.

| Order | CPU, s | Elapsed, s | Peak JVM RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 67.509 → 66.265 | 49.385 → 48.168 | 1,934,802,944 → 2,625,224,704 |
| BA | 66.805 → 67.249 | 48.832 → 47.948 | 2,177,875,968 → 2,312,962,048 |

CPU moved in opposite directions. Peak RSS increased 35.68% and 6.20%. The elapsed gains are retained as observations. The candidate remains isolated. The checked ordinal lookup from Attempt 160 stays available for cumulative validation. Sources and receipts are under `/private/tmp/graphite-macos-real64-11e/fused-mapped-method-read/`.

## Attempt 162 — verify the current native source closure on the fresh corpus (2026-12-05)

Both native uninstrumented orders compare main `b197eef15` with exact native `f31a6a1`, whose product Rust sources, CLI and Cargo inputs match integrated `8f3e508`. Each arm used its own freshly constructed 64-graph corpus from Attempt 159. Each order passed all eight controls. An independent audit checked that every request targeted all 64 graph IDs and matched the SHA-256 multiset of all 9,198 complete bodies by stage and query across both arms. The first AB execution had complete response equality but lacked the candidate product identity receipt. It remains recorded separately. The corrected pair carried the exact Git-tree receipt.

| Native stage | AB main → candidate | BA main → candidate |
| --- | ---: | ---: |
| Registry load CPU, s | 3.519 → 3.787 (+7.62%) | 3.580 → 3.776 (+5.49%) |
| First-use CPU, s | 1.243 → 1.034 (−16.80%) | 1.206 → 1.056 (−12.49%) |
| Pressure CPU, s | 7.632 → 1.764 (−76.88%) | 7.605 → 1.768 (−76.75%) |

All six phase RSS comparisons meet 5%. Registry loading misses the CPU ceiling by about 0.092 and 0.018 s. At fixed C4, the largest positive per-case p95 deltas are 0.166 ms in AB and 0.440 ms in BA, on different cases. The per-case latency gate remains open. Individual case distributions remain available. Build/save acceptance applies separately. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/integrated-fact-publication/native-f31/`.

## Attempt 163 — compare the current construction phases against main (2026-12-05)

A candidate-first native macOS arm64 pair rebuilt and verified the frozen 64 source graphs on main `b197eef15` and the checked ordinal candidate `a0032ab`. Both ran in 4 GiB G1 JVMs with six identical compiled harness classes. Independent checks matched all 1,536 main and 2,112 candidate files. The initial baseline preparation omitted the trusted JMH init script and one harness module. The corrected pair uses the exact trusted preparation and the same probes in both JVMs.

| Process CPU interval, s | Main | Candidate | Change |
| --- | ---: | ---: | ---: |
| Whole fork | 330.009 | 371.578 | +41.569 |
| Save and publication | 54.669 | 73.587 | +18.918 |
| Per-shard mapped readback | 29.314 | 38.067 | +8.753 |
| Final corpus verification | 51.222 | 60.951 | +9.728 |
| Product load | 129.742 | 136.467 | +6.725 |

Candidate save includes 5.610 s for initial fact base binding and 5.845 s for rechecking it after producer callbacks, plus 9.998 s of saved-fact validation. Both bindings hash the actual file bytes, and the final pass independently catches stage mutations. Peak RSS was 3,509,518,336 → 3,389,767,680 bytes in this diagnostic. The kernel peak was first reached in product load on main and legacy graph write on the candidate. These are interval observations and do not identify the memory responsible for the peak. The uninstrumented cumulative resource verdict remains separate. Raw phase and corpus receipts are under `/private/tmp/graphite-macos-real64-11e/current-matched-phase-attribution/`.

## Attempt 164 — generate one portable inventory for fact base binding (2026-12-05)

Candidate `947706b` makes the same physical file catalogue generate both the graph writers' required file list and the versioned fact-base component list for JVM and Rust. The contract preserves the order of all 13 digest inputs and the different roles of node offsets in new archives and old fact bindings. The old readers' fallback for absent offsets and both hash domains remain in place.

Seven generation tests passed. The JVM ran 25 targeted tests without skips and passed WebGraph Detekt. Rust passed 29 fact tests and scoped Clippy, and the exact required-file test passed separately. An initial selection by source filename matched no tests. The corrected selection matched the registered Rust test name. The separate real64 payload test remains fixture-gated. Independent JVM and Rust executables recalculated the base binding of all 64 ordinary v4 graphs and matched each other and every persisted catalogue binding. Logs and exact outputs are under `/private/tmp/graphite-macos-real64-11e/shared-fact-base-components/`.

## Attempt 165 — lower the cost of both independent fact base digests (2026-12-05)

Candidate `48e450b` uses a bounded streaming CommonCrypto SHA-256 implementation on native macOS arm64 for fact-base binding. The JVM implementation remains available on other platforms, on non-default file systems and when the native known-answer probe fails. Read and digest errors after selecting the native path still fail publication. Each binding pass still reads the actual staged file, including the pass after producer callbacks, and final persisted validation still runs.

An isolated digest experiment used every one of the 832 components (1,468,672,905 bytes) from the 64-graph fixture with two observations of each route in reverse order. Every digest matched its manifest. Current JVM CPU was 5.565/5.451 s, JVM with a larger heap read buffer was 5.333/5.337 s, and CommonCrypto was 0.708/0.716 s. The product candidate passed 19 targeted JVM tests without skips and WebGraph Detekt. The first compile revealed a private constructor signature error, which was corrected before the tests and measurement.

The exact candidate then rebuilt all 64 fresh graphs with the same phase harness on the native Mac under JDK 17, 4 GiB G1. Full readback passed and an independent comparison matched all 2,112 files to the existing candidate corpus.

| Process CPU interval, s | Earlier candidate `a0032ab` | Current `48e450b` | Change |
| --- | ---: | ---: | ---: |
| Initial fact binding | 5.610 | 1.190 | −4.420 |
| Final fact binding after callbacks | 5.845 | 0.842 | −5.003 |
| Both independent binding passes | 11.455 | 2.031 | −9.424 |
| Whole fork | 371.578 | 362.767 | −8.811 |

Elapsed whole-fork time was 266.968 → 261.585 s and peak RSS was 3,389,767,680 → 3,056,467,968 bytes against the earlier candidate observation. Product load CPU also varied by −7.576 s and legacy graph write by +3.377 s, although this change targets neither stage. Retain the binding improvement. The older candidate comparison is a phase diagnostic and the cumulative uninstrumented CPU/RSS verdict against main remains open. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/darwin-full-seal-attribution/` and `/private/tmp/graphite-macos-real64-11e/darwin-fact-base-seals/`.

## Attempt 166 — reduce repeated materialization of legacy dictionary strings (2026-12-05)

A fresh native real64 corpus readback at `48e450b` passed the trusted checks under JDK 17 with 4 GiB G1. The JFR diagnostic includes 867 JVM execution samples in front-coded dictionary materialization and 86 samples in one-hop reference framing. The counts establish which path to test first. The JFR run measured 71.210 s process CPU and 52.044 s elapsed, without supplying comparative performance evidence.

Candidate `352fc99` caches decoded immutable short strings inside each mapped graph's dictionary. It retains at most 256 entries of up to 128 UTF-16 units each, plus entry and slot overhead. Atomic publication binds the exact ID and immutable value together. The loaded dictionary still checks ID bounds before access and decodes misses from the persisted source. The eager entry point, reusable-buffer scans and persisted representation retain their prior behavior.

An initial check found a Detekt return-count violation. The next compiled harness comparison detected a changed default-argument JVM call in a trusted class. The corrected candidate keeps the original loading entry point and adds a distinct mapped entry point. An interim lint run included the phase-probe overlay; the clean-source run passed Detekt and all 35 targeted tests with no skips. The final two measured artifacts matched every audited harness class byte for byte.

| Native real64 readback order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 71.611 → 50.494 (−21.117) | 51.970 → 37.052 (−14.918) | 1,876,410,368 → 2,319,826,944 (+23.63%) |
| BA | 68.874 → 50.813 (−18.061) | 49.562 → 36.782 (−12.780) | 2,484,240,384 → 2,175,795,200 (−12.42%) |

Both measured orders used the same verified 64 saved graphs, 4 GiB G1, trusted corpus readback and fresh JVMs on the local Mac. All four arms completed. CPU and wall reductions repeat. Peak RSS moved in opposite directions, including an increase above 5%. Preserve the isolated source for cumulative main comparison and evaluate peak RSS independently. The diagnostic covers readback. The uninstrumented build/save and query verdicts remain open. Raw CPU profiles, source identities and test receipts are under `/private/tmp/graphite-macos-real64-11e/current-real64-readback-attribution/` and `/private/tmp/graphite-macos-real64-11e/bounded-mapped-string-decode/`.

## Attempt 167 — independently verify real64 fact service recovery (2026-12-05)

On the freshly rebuilt `48e450b` corpus, a standalone decoder checked all 64 catalogue digests and independently decoded 256 origin, input, content and resolution-context frames. It verified each selected frame's length and digest and reconstructed scoped references from the declared roles. The native server built from `f31a6a1` returned matching inventories and snapshot bindings for all 64 graphs. Two pages each returned 32 origin records and followed 64 references. Every record and reference matched the independent decoder, and every successful page scanned all 64 scopes. A request with zero timeout returned HTTP 504 and no partial records. The next fully consumed request returned the same first page. The run covers JAR64 correctness and immediate timeout recovery. Sustained mixed load, qualification selection under load and real cross-snapshot dependency queries still need evidence. Complete requests, responses and the oracle are retained under `/private/tmp/graphite-macos-real64-11e/real64-fact-service-oracle/`.

## Attempt 168 — compare the latest cumulative JVM writer with main (2026-12-05)

Two fresh uninstrumented native macOS arm64 orders compared main `b197eef15` and candidate `352fc99` with matching JDK 17, 4 GiB G1 forks and the same trusted compiled harness. Each arm completed the fixed 64-shard construction through saved output and both mapped verification passes. Independent SHA-256 checks matched all 1,536 files in each main corpus and all 2,112 files in each v4 candidate corpus to their respective reference outputs. The receipts contain zero reaped-child CPU.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 321.584 → 342.554 (+20.970, +6.52%) | 222.806 → 232.119 (+9.314) | 2,506,948,608 → 2,547,892,224 (+1.63%) |
| BA | 340.753 → 332.827 (−7.925, −2.33%) | 227.869 → 233.014 (+5.145) | 2,624,225,280 → 2,857,009,152 (+8.87%) |

The AB CPU observation is 4.890 seconds above its allowed 5% increase. The BA peak RSS observation is 101,572,608 bytes above its allowed 5% increase. Two orders establish independent failures: AB CPU and BA peak RSS. Preserve the observations and the isolated candidate. Construction remains open. Sources, complete receipts and per-arm file checks are under `/private/tmp/graphite-macos-real64-11e/bounded-mapped-string-decode/cumulative-AB/` and `/private/tmp/graphite-macos-real64-11e/bounded-mapped-string-decode/cumulative-BA/`.

## Attempt 169 — exercise the fact-service lane and saturation with real64 graphs (2026-12-05)

The native macOS `f31a6a1` server loaded the 64 fresh graphs written by `352fc99` in Attempt 168. The independent frame oracle from Attempt 167 matched all inventory fields, both pages, followed records, and source generations. Each request selected all 64 graphs. Latency covers the full HTTP response. An origin transaction includes both pages and consumes the second result through the terminal cursor. Percentiles use the nearest rank within one operation, after the initial correctness replay.

| Native single-lane operation | Complete transactions | p50, ms | p95, ms |
| --- | ---: | ---: | ---: |
| Inventory | 32 | 576.076 | 592.226 |
| Two origin pages including followed records | 32 | 1,238.585 | 1,270.658 |

The initial four-client screen incorrectly expected unrestricted success. The observed 429 envelopes matched the server's one-permit facts lane. The revised saturation run retained all responses, including 24 completed and 72 rejected transactions. Every rejection reported `facts_concurrency_limit` without partial records. Inventory and full pagination succeeded immediately after saturation. Each operation opens and binds its selected fact stores before dispatch. The exact cost of that binding requires separate attribution. Absolute service limits and a realistic external-dependency and system-workload mix remain open. Raw per-transaction receipts, full bodies and both test runs are under `/private/tmp/graphite-macos-real64-11e/real64-fact-service-oracle/`.

## Attempt 170 — attribute cumulative JVM saved-fact validation (2026-12-05)

The uninstrumented `352fc99` product JAR ran the same complete saved-fact checks on all 64 newly written graphs with a local JDK 17, 4 GiB G1 and a diagnostic JFR recording. It validated every base binding, catalogue, family payload, reference and qualification. Process CPU was 10.184 s, elapsed 8.959 s and peak RSS 817,332,224 bytes. Initial loader setup and other JVM work are included in the process measurement.

Among 400 Java execution samples recorded through the validation program, schema and identity processing accounts for 179 samples, frame decoding and digest for 109, scratch key indexing for 107, and other work for 5. The scratch index's most frequent Java leaf is in SHA-256. Frame samples include the compact JSON reader. Native samples are reported separately and include file operations in the expected base binding and index paths. This diagnostic establishes where to look, with no counterfactual speed claim. The full recording, counted stacks and process receipt are under `/private/tmp/graphite-macos-real64-11e/current-real64-fact-validation-attribution/`.

## Attempt 171 — reuse the native file digester for remaining manifest entries (2026-12-05)

Candidate `7742119` passes the existing streaming file digester into manifest publication for a validated fact stage. Entries already verified during base, payload and qualification checks use those exact existing seals. Every other regular component is independently read and hashed during manifest construction. The ordinary public manifest writer still uses its original default digester. The candidate passed all 23 targeted JVM tests without skips and WebGraph Detekt.

Both isolated real64 orders used private copies of the same 64 fresh graph directories under native macOS arm64 with measured 4 GiB G1 forks. In each arm the full fact binding and payload validation ran before manifest construction. All 256 manifest writes across the four arms matched their original manifest bytes exactly.

| Native real64 publication order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 12.826 → 10.065 (−2.761) | 11.967 → 8.673 (−3.294) | 813,170,688 → 801,177,600 |
| BA | 12.631 → 10.024 (−2.607) | 10.546 → 8.458 (−2.088) | 799,965,184 → 803,733,504 |

Retain the isolated increment. These orders scope publication validation, and the cumulative construction verdict remains that of Attempt 168. Raw observations, test logs and exact source are under `/private/tmp/graphite-macos-real64-11e/manifest-unsealed-digests/`.

## Attempt 172 — attribute checksum work in the native real64 facts endpoint (2026-12-05)

A native macOS process sample of `f31a6a1` captured the all-64 inventory and two-page origin workload from Attempt 169. Ten complete transactions per operation matched the independent source oracle; measurement with the sampler was diagnostic. Within the blocking task's 9,089 samples under `facts::execute`, 8,624 appeared under `BoundBase::open_mode`. SHA-256 compression while hashing its files accounts for 8,125 samples and copying mapped chunks accounts for 467. The sample covers the blocking workload rather than an aggregate across idle runtime threads.

Every query still opens and binds its selected stores. The base components of this fixture total about 1.47 GB per request. Captured directory handles and archive ranges pin the original file object across path replacement. Existing tests also require rejection of equal-length in-place mutations to the captured object. A file handle or a previous successful digest does not make the next request's bytes immutable. Keep checking the current byte stream. The full call trees and byte-oracle receipts are under `/private/tmp/graphite-macos-real64-11e/native-fact-base-attribution/`.

## Attempt 173 — hash the captured byte range directly (2026-12-05)

Native candidate `3681c36` feeds captured byte ranges directly into SHA-256 in the existing 64 KiB chunks. It still reads current bytes and preserves work accounting, cancellation polls and the EOF checkpoint. File-based streams keep their existing path. The private verified-copy path still hashes the same copied bytes it writes. Thirty-three factual Storage tests and strict library Clippy passed; the separate external corpus test remains fixture-gated. The initial shared Cargo build reused the parent binary, producing two identical hashes. That run was ended and preserved separately. The rebuilt binaries have distinct verified hashes and the parent/candidate source difference is confined to the digest route and regression test.

Each native macOS arm ran twenty inventory transactions and twenty two-page origin transactions on the same 64 real graphs, after verifying the source oracle. Response bodies match independently across both orders and the repeated reverse order, apart from the query digest scoped to each server process. All requests consumed complete responses. The table reports server process CPU and nearest-rank request or transaction p95; its resource receipts sample RSS at boundaries.

| Order | CPU, s | Inventory p95, ms | Complete origin p95, ms |
| --- | ---: | ---: | ---: |
| AB | 37.126 → 34.492 | 616.939 → 554.616 | 1,328.236 → 1,214.798 |
| BA | 36.532 → 35.898 | 592.976 → 622.292 | 1,326.674 → 1,384.635 |
| BA repeat | 36.076 → 34.405 | 584.927 → 552.205 | 1,260.451 → 1,215.208 |

CPU and both p50 measurements improved in all three pairs. The initial BA candidate window overlapped a local directory search; the effect on its higher p95 measurements is unquantified. Its raw observations remain in the record. The repeat ran without the directory search and showed lower p95 for both operations. Retain the verified scoped improvement. The workload covers two typed facts operations; the full legacy query, resource and hosted acceptance gates remain open. Raw artifacts, profiling inputs and full responses are under `/private/tmp/graphite-macos-real64-11e/native-fact-borrowed-digests/`.

## Verification 174 — resolve a source-backed route across the PetClinic release (2026-12-05)

Built all eight service modules from Spring PetClinic Microservices `v3.4.1` at `f9fd559361f11b79e622ee0c0c660f42980a36ac` on native macOS with JDK 17. JVM revision `7742119` produced eight independent graphs from the actual packaged Boot JARs. Native fact selection matched all eight original file digests and the `BOOT-INF/classes/` input roles. The gateway's embedded request and routing resources matched the fixed source files, and the customer JAR's class descriptor and exact Graphite method declaration both matched `OwnerResource.findAll()Ljava/util/List;`. [Upstream pinned source](https://github.com/spring-petclinic/spring-petclinic-microservices/tree/f9fd559361f11b79e622ee0c0c660f42980a36ac)

The source-backed fixture declares the normalization of `GET /api/customer/owners` to `GET /owners` under the bundled gateway configuration. Its handler, deployment and view observations are distinct profile snapshots. The source snapshots remain independent exact dependencies. An initial import into a copy containing the original fact files refused to discard them. The corrected fixture explicitly creates private base-only copies for the newly derived observations and verifies that the original catalogues and base bindings still match their initial snapshots. An initial result assertion used the singular `candidate` spelling and was corrected to the public `candidates` status.

Native revision `3681c36` derived one candidate and retained the typed request, route, provider and handler references. Live HTTP and MCP produced equal results using all eleven snapshots. Impact reports one possible site, eight services with unexamined request coverage and an unknown exact total. Removing the original customer artifact from the supplied dependencies returns HTTP 400 and no partial result. Changing a byte in a private copy of its already registered node data while preserving the inode and length causes HTTP 500, also without partial results. Restoring the byte restores the exact successful response. This verifies a concrete static route with actual release inputs and bundled configuration. Deployment overrides, runtime dispatch, exhaustive endpoint extraction and multi-service performance still need their own evidence. Complete source receipts, artifact checks, captured HTTP/MCP responses and CLI results are under `/private/tmp/graphite-macos-real64-11e/petclinic-real-system/`.

## Attempt 175 — locate the cumulative construction peak in the exact JVM candidate (2026-12-05)

Native macOS arm64 JDK 17 rebuilt and checked all 64 graph shards with JVM candidate `7742119` in a 4 GiB G1 fork. Independent SHA-256 comparison matched all 2,112 files. The diagnostic records contiguous phase CPU, kernel current and lifetime peak RSS, and heap use and commitment at phase boundaries. JFR allocation samples were associated with those phase intervals by timestamp.

The exact kernel lifetime peak was 3,173,335,040 bytes. `product_load` accounted for the largest increases after fixture preparation. The final high-water increase occurred in a product-load interval that started within 81,920 bytes of that peak. Used heap fell from about 1.94 GB to 0.66 GB over the same interval. Committed heap fell from about 2.57 GB to 1.98 GB. These boundaries identify when the kernel peak advanced. They do not establish which objects remained resident at that instant.

The product-load allocation sample has about 3.99 GB of weight attributed to `FactJsonWriter.bytes` across all graphs, alongside larger upstream SootUp sources. The sampled weight estimates allocation traffic across the run. It is not the live heap or a predicted RSS saving. CPU intervals were 152.336 s for product load, 51.429 s for legacy graph writing, 42.832 s for final corpus verification, 30.917 s for mapped readback, 10.308 s for final fact validation and 0.451 s for the manifest write. The JVM phase run used diagnostic events; cumulative resource acceptance continues to use the uninstrumented main comparisons.

Attempt 147 already tested the streaming decoder and found no repeatable benefit. The current experiment instead addresses the short-lived UTF-8 output arrays during product load. This record does not mix the two changes. The JFR recording, raw phase ledger, corpus receipts and allocation summary are under `/private/tmp/graphite-macos-real64-11e/latest-jvm-construction-attribution/`.

## Attempt 176 — reuse bounded UTF-8 scratch storage and test cumulative construction (2026-12-05)

In candidate `59b069a`, each reusable producer encoder owns one 8 KiB UTF-8 scratch buffer. Small records reuse it and still return independently owned bytes. Larger records use the previous allocation path. The encoder retains the same strict UTF-8 checks, frame limit, output bytes and failure recovery. All 31 selected JVM tests passed without skips, including canonical byte parity, ownership after subsequent writes, incomplete-write and malformed-input recovery, and final publication checks. WebGraph Detekt passed.

Both uninstrumented native macOS orders used fresh 4 GiB G1 forks, the same 64 pinned input shards and the same trusted compiled harness. Each arm completed mapped readback. Independent file checks matched 1,536 main files and 2,112 candidate files in each order.

| Order | CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 330.399 → 325.184 (−1.58%) | 227.720 → 228.624 (+0.904) | 2,677,489,664 → 3,019,816,960 (+12.79%) |
| BA | 335.418 → 332.524 (−0.86%) | 229.083 → 229.680 (+0.597) | 3,116,826,624 → 2,891,415,552 (−7.23%) |

Both cumulative CPU observations meet the 5% ceiling. AB peak RSS exceeds that ceiling by 208,452,813 bytes. Peak RSS also varies between the two main-arm observations by 439,336,960 bytes. Keep the individual paired verdicts. The experiment does not isolate the contribution of the encoder change or identify the memory responsible for the remaining overrun. Exact test logs, build source, byte checks and measurement receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-reuse-fact-utf8/`.

## Verification 177 — check current persisted format handoffs (2026-12-05)

JVM `59b069a` passed all eight selected JVM input and producer tests with no skips, covering Boot JAR, AAR, APK/DEX with ordered application and platform inputs, and recovery of the independent pre-save typed fact inventory. The same real PetClinic customer-service class bytes were repackaged as JAR and WAR and loaded from a class directory. All three layouts preserved the expected primary origin and yielded the same 15 class and 92 method declarations after JVM save and native read, including `OwnerResource.findAll`. The WAR is a controlled layout fixture using the actual application classes.

The current native source closure exactly matches `3681c36`. All six release-mode native input tests passed, covering ELF, Mach-O and embedded IPA images, dSYM architecture and UUID checks, and refusal of invalid inputs or unsafe publication. The unchanged Web producer's JS and TS fixtures and the equivalent JS/ES selections passed the native handoff and independent pre-import fact inventory check (6 families and 10 rows). Two exact current consumers imported the unchanged AcmeShop Swift IR and agreed with the independent oracle for 13 families and 244 records across directory and archive forms.

The exact historical Signal IR passed its pinned input hash. Current JVM import and native verify/unpack succeeded. Both current query engines independently returned 331,236 nodes, 147,002 call sites and 153,346 dataflow edges from the resulting archive. The native inventory records one import provenance entry and does not infer coverage or qualifications for that historical input. These checks cover concrete compatibility handoffs. Full suites, system load acceptance and hosted validation have separate evidence. Receipts, exact source closures and complete commands live under `/private/tmp/graphite-macos-real64-11e/latest-format-correctness/`.

## Attempt 178 — compare heap and mappings around the real64 construction peaks (2026-12-05)

One matched native macOS diagnostic pair reran the same two uninstrumented build artifacts from Attempt 176 with 4 GiB G1 forks, a shared Darwin observer sampling at 250 ms, and GC logs. The fork receipts show exact kernel peaks of 3,086,155,776 bytes for main and 2,937,618,432 bytes for `59b069a`. Both arms completed all 64 graphs and mapped readback. Independent output SHA-256 checks matched all 1,536 main files and 2,112 candidate files.

The peaks occurred in different parts of the iteration. Main first reported its peak about 179.1 seconds in, after all 64 graph directories had been written and before the final corpus manifest. Its immediately preceding sample measured 2,420,113,408 bytes of committed heap and 188,798,139 bytes of mapped buffers. A Full GC between the two samples was followed by 188,743,680 bytes of committed heap and 20,668,816 bytes of mapped buffers. The separate Attempt 175 JFR identifies the `ClosedGraphMappings` process budget as the caller of the explicit collections during that candidate's full corpus readback. Its source is identical on main and `59b069a`.

The candidate first reported its peak at about 51.8 seconds while graph construction was still in progress. The preceding sample had 2,411,724,800 bytes of committed heap and 64,816,855 bytes of mapped buffers. A humongous-allocation collection and concurrent-mark remark occurred between the samples. The later sample had 2,168,455,168 bytes of committed heap and 28,034,002 bytes of mapped buffers. The mapped-buffer pool reports mapped capacity rather than resident bytes. Heap commitment and mapped capacity cannot identify resident categories at the exact kernel peak. This pair supports focusing the candidate's construction attribution before corpus readback. It gives no basis to tune mapping reclamation or change the acceptance decision from Attempt 176. Observer source, raw samples, GC logs, exact fork identities, output receipts and the prior JFR call stacks are under `/private/tmp/graphite-macos-real64-11e/paired-construction-memory/`.

## Attempt 179 — consume compact producer frames without copying the encoded prefix (2026-12-05)

Candidate `23f8c34` makes the private flat spool consume the valid prefix of each reusable UTF-8 buffer synchronously. The canonical identity digest and the independently framed replay are still generated separately. The generic encoder still returns owned bytes. The compact expansion and fallback rules, oversize and Unicode checks, and independent final saved-fact validation remain in place. All 21 selected JVM tests and WebGraph Detekt passed, and the five central compiled harness classes matched parent `59b069a` byte for byte.

The candidate-first exact native macOS comparison used fresh 4 GiB G1 forks and the same 64 pinned input shards. Both arms completed build, save and mapped verification. Independent checks matched all 2,112 files on both sides against the existing v4 corpus. Parent to candidate, process CPU went from 324.607 to 325.427 s (+0.820 s), elapsed time from 228.767 to 229.836 s (+1.069 s) and peak RSS from 3,062,824,960 to 3,148,972,032 bytes (+86,147,072 bytes; +2.81%). The candidate window overlapped macOS MediaAnalysis work. Its effect on these deltas is unquantified. This observation does not demonstrate the desired benefit. Preserve the isolated candidate and measurements. The retained source and whole-candidate acceptance verdict remain unchanged. Exact tests, replay receipts, workload seals and host observations are under `/private/tmp/graphite-macos-real64-11e/jvm-consume-fact-utf8/`.

## Attempt 180 — identify resident heap pages near the candidate's construction peak (2026-12-05)

Calibrated native macOS page accounting against a process with a touched 128 MiB Java array and a separate touched 32 MiB file mapping. HotSpot NMT detail identified the Java heap address range, and Darwin `vmmap` resident page counts recovered 135,593,984 bytes inside that range and exactly 33,554,432 bytes for the file. The two categories are identifiable without using Java heap commitment or mapped-buffer capacity as residency substitutes.

The retained `59b069a` then rebuilt all 64 graphs with the original JMH artifact, 4 GiB G1, NMT detail, the Darwin high-water sampler and ten external page snapshots. It passed full mapped readback and independent byte comparison of all 2,112 files. The exact kernel peak was 3,105,325,056 bytes. Snapshot 05 ended less than 1.1 seconds before the first detected peak, with the post-snapshot RSS within 98,304 bytes of the kernel maximum. It identifies 2,437,005,312 resident bytes inside the Java heap address range and 87,146,496 bytes in named graph file mappings. The heap makes up about 78.5% of the observed process RSS. The named file count covers the recognized mappings in that snapshot. The remaining bytes have other VM regions, including allocator and runtime regions.

This is one instrumented candidate run. It verifies that heap residency dominates this candidate's early construction peak but cannot attribute the candidate-to-main delta or distinguish live Java objects from already committed and touched heap pages. The normal uninstrumented CPU/RSS verdict is unchanged. Calibration, raw VM maps, the exact fork high-water receipt and corpus verification are under `/private/tmp/graphite-macos-real64-11e/darwin-heap-residency-probe/`.

## Attempt 181 — measure main's heap residency with the same page probe (2026-12-05)

Main `b197eef15` completed the 64-graph native macOS diagnostic with the same JDK, 4 GiB G1, NMT detail, Darwin sampler and page snapshot schedule as `59b069a` in Attempt 180. All 1,536 main files matched the pinned baseline corpus by independent SHA-256. This diagnostic ran after the candidate. The two runs used the same 64 source shards and completed mapped readback. The native receipts report lifetime peak RSS of 2,717,958,144 bytes on main and 3,105,325,056 bytes on the candidate (+387,366,912 bytes, +14.25%).

At the four early snapshots spaced around 30, 42, 53 and 65 seconds, main's Java heap had approximately 1.921 GB resident. The candidate had approximately 2.437 GB resident. The pairwise differences were 515,899,392, 515,899,392, 515,883,008 and 515,883,008 bytes. The logged early G1 heap commitment reached 1,836 MiB following a young GC at 26.597 seconds on main, and 2,328 MiB following a young GC at 28.247 seconds on the candidate. Same-time snapshots can correspond to different graph shards or phases. The difference persists across these samples and identifies expansion of the candidate JVM heap as a contributor, without making a claim about which schema-specific objects were still live or what triggered the different G1 sizing decision. The ordinary ASM class parsing body is identical across these two sources.

The page probes and NMT alter the runtime. The earlier uninstrumented comparisons retain their own resource verdicts. Raw snapshots, source receipts, corpus verification and the pair summary are under `/private/tmp/graphite-macos-real64-11e/darwin-heap-residency-probe/`, with main in the `main/` subdirectory.

## Verification 182 — exercise the exact current schema consumers and format round trip (2026-12-05)

The shared catalogue generator's stale-output check passed on `59b069a`. Native source `3681c36` has the exact same Rust, native frontend, Cargo and schema closure as that commit. Its five CLI integration tests passed. They exercise export and reimport of unfamiliar definitions, selected-definition conflict refusal before results, distinct scopes with matching local IDs, explicit snapshot dependencies, typed legacy values, and qualification side streams. The initial command lacked Cargo on PATH and did not execute the tests. The successful retry used the installed toolchain and the locked offline release build.

The exact native binary exported the pinned historical JVM v3 Android shard through the public CLI and imported the dataset into a fresh v4 graph. Re-export matched the entire original specification, all 28,262 records and all 14 qualification items byte for byte, across six fact families and three coverage claims. The catalogue retains the same scope and base binding. JVM `59b069a` then validated both formats and compared every typed record in order. Its three selected suites passed all 19 tests, including the cross-runtime fixture that initially skipped without the v3 and v4 paths. Exact source closure, CLI outputs and both JVM test receipts are under `/private/tmp/graphite-macos-real64-11e/current-schema-contracts/`. This is compatibility and integrity evidence for the exercised paths.

## Attempt 183 — use the existing flat producer spool for optional roles (2026-12-05)

The ordinary real64 catalogue contains 144,164 JVM class declarations and 64 resolution input origins with optional roles. Candidate `b837b7c` admits supported optional text and local references to the existing flat encoding. Previously these definitions made the generic producer envelope and were re-encoded during save. The shared shape validator still runs before normalization and emission. Omitted roles stay omitted in both encodings, and admission accounts only for references actually present. Explicit empty text, an empty set of local references, both canonical and compact encodings, and the reference-expansion boundary are covered by focused byte comparisons. All 20 selected tests ran without skips and WebGraph Detekt passed. The shared trusted harness classes match the parent.

The first native macOS 64-graph comparison with parent `59b069a` ran parent first and independently matched all 2,112 published files on both sides. Process CPU fell from 341.039 to 330.628 s (−10.410 s), elapsed from 232.652 to 228.914 s (−3.738 s), and peak RSS from 2,958,475,264 to 2,851,274,752 bytes (−107,200,512 bytes). macOS MediaAnalysis appeared during the candidate interval. The magnitude of any effect on the observation is unknown. The reverse order also matched all 2,112 files on both sides. Process CPU fell from 335.198 to 326.258 s (−8.940 s), elapsed rose from 229.802 to 234.310 s (+4.508 s), and peak RSS fell from 3,112,878,080 to 2,707,259,392 bytes (−405,618,688 bytes). Retain the repeated CPU and peak RSS reductions. The elapsed change reverses between orders. These pairs do not determine cumulative acceptance against main. Exact sources, raw native receipts and independent corpus checks are under `/private/tmp/graphite-macos-real64-11e/jvm-flat-optional-facts/`. The exact retained candidate subsequently passed eight more JVM input tests with no skips, covering Boot JAR and AAR artifact entry identity, saved producer facts and APK/DEX declarations and resolution inputs.

## Attempt 184 — test retained optional fact spooling against main (2026-12-05)

The exact native macOS construction comparison used main `b197eef15` and cumulative candidate `b837b7c`. Both orders ran the same 64 pinned real graphs, matched 4 GiB G1 forks and byte-identical compiled harness classes. Each arm completed build, save and mapped readback. Independent SHA-256 checks matched all 1,536 baseline files and 2,112 candidate files in each order.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 323.817 → 329.346 (+1.71%) | 224.773 → 230.132 (+5.359) | 2,760,507,392 → 2,962,161,664 (+7.30%) |
| BA | 321.723 → 330.520 (+2.73%) | 226.290 → 235.311 (+9.020) | 3,556,425,728 → 2,889,547,776 (−18.75%) |

Both CPU comparisons meet the 5% ceiling. AB peak RSS exceeds its own ceiling by about 63.63 MB, so cumulative construction RSS remains open. Main's measured peak varies by 795,918,336 bytes and the candidate's by 72,613,888 bytes across the two orders. Background macOS media analysis was observed during the first candidate interval and at the beginning of the reverse order and during its baseline interval. Its effect cannot be isolated from these runs. Preserve the paired verdicts and the repeatable direct-parent improvement in Attempt 183. Exact artifacts, host observations, process receipts and corpus comparisons are under `/private/tmp/graphite-macos-real64-11e/jvm-flat-optional-facts/`.

## Attempt 185 — run the fixed native query gate on the retained corpus (2026-12-05)

The exact native macOS product at `3681c36` shares the Rust, native frontend and Cargo source closure of retained JVM build `b837b7c`. It ran both uninstrumented orders against main `b197eef15`, using their freshly built, independently checked 64-graph corpora from Attempt 184. Each arm registered all 64 graphs, used eight Rayon threads and exercised the 73-case catalog. Each pair passed all eight controller controls and matched all 9,198 complete response bodies across the two arms. The audit checked each receipt's complete body, digest and actual 64-graph request scope. It recomputed nearest-rank p50 and p95 against the fixed C4 pressure samples, and separately against the isolated samples.

| Native stage | AB CPU (s) | BA CPU (s) |
| --- | ---: | ---: |
| Registry load | 3.521159 → 3.764122 (+6.90%) | 3.581598 → 3.749082 (+4.68%) |
| First-use oracle | 1.247976 → 1.026467 (−17.75%) | 1.212684 → 1.052861 (−13.18%) |
| Pressure | 7.623695 → 1.763990 (−76.86%) | 7.838649 → 1.752375 (−77.64%) |

All six phase peak RSS comparisons meet 5%. Registry CPU in AB exceeds its allowance by about 0.067 s. Under C4 pressure, 43 p50 and 35 p95 cases have positive deltas in both orders. The largest repeated p95 increases include null check (0.455 → 0.784 ms and 0.883 → 1.468 ms), label count (0.269 → 0.569 ms and 0.688 → 1.084 ms), and incoming traversal (0.528 → 0.807 ms and 1.147 → 1.411 ms). These observations leave the per-case latency and loading CPU gates open. The profile of elapsed costs needs independent attribution before changing query execution. Exact binaries, source receipts, request traces, body audits and stage metrics are under `/private/tmp/graphite-macos-real64-11e/current-native-cumulative/`.

## Attempt 186 — attribute short-query latency to the HTTP route boundary (2026-12-05)

Diagnostic builds of `b197eef15` and `3681c36` used the same route clocks as Attempt 146 and the same freshly verified 64-graph inputs as Attempt 185. Both orders again passed eight controls and matched all 9,198 complete bodies per pair. For each case, the table follows the exact complete-response p95 observation on each side. The residual is time through receipt of HTTP headers minus measured time inside the outer Axum route.

| C4 p95 case | AB complete, ms | AB execution delta, ms | AB residual delta, ms | BA complete, ms | BA execution delta, ms | BA residual delta, ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Null check | 0.465 → 0.719 | +0.050 | +0.223 | 0.901 → 0.831 | +0.056 | −0.112 |
| Label count | 0.254 → 0.549 | +0.000 | +0.294 | 1.202 → 0.549 | +0.004 | −0.676 |
| Incoming traversal | 0.515 → 0.870 | +0.068 | +0.320 | 1.267 → 0.919 | +0.067 | −0.410 |
| Parameterized zero selection | 0.289 → 0.486 | +0.029 | +0.162 | 1.087 → 0.710 | +0.035 | −0.419 |
| Relationship histogram | 18.804 → 1.499 | −17.438 | +0.096 | 19.103 → 1.577 | −17.023 | −0.499 |

The original controller disables the idle connection pool and sends `Connection: close` on every measured request. The residual includes TCP establishment, HTTP parsing and delivery before or after the library route, and client scheduling. The route observations support small repeated execution costs in some cases and demonstrate that the larger complete-response differences can reverse without an execution improvement. They do not isolate a transport mechanism or change the uninstrumented verdict in Attempt 185. Exact clock-only source changes, binaries and per-request audits are under `/private/tmp/graphite-macos-real64-11e/current-native-route-attribution/`.

### Diagnostic follow-up with connection pooling

Controller `45741b9f4` changes only the transport policy for measured requests. It removes the explicit close header and allows four idle connections per host. The two clocked server executables, all graph inputs, the 73 query texts, concurrency and complete-body checks match the fixed-connection protocol above. Each pooled order passed the eight controls and all 9,198 response body digests matched the corresponding close-per-request run. The local port had 34 and 51 TCP entries in the snapshots after AB and BA, respectively. These are point-in-time socket counts, not totals of accepted connections.

| C4 p95, ms | AB close, main → candidate | AB pooled, main → candidate | BA close, main → candidate | BA pooled, main → candidate |
| --- | ---: | ---: | ---: | ---: |
| Null check | 0.465 → 0.719 | 0.318 → 0.339 | 0.901 → 0.831 | 0.354 → 0.352 |
| Label count | 0.254 → 0.549 | 0.149 → 0.151 | 1.202 → 0.549 | 0.141 → 0.146 |
| Incoming traversal | 0.515 → 0.870 | 0.378 → 0.433 | 1.267 → 0.919 | 0.358 → 0.431 |
| Parameterized zero selection | 0.289 → 0.486 | 0.195 → 0.160 | 1.087 → 0.710 | 0.197 → 0.185 |

Across the two pooled orders, absolute residual differences for these eight ranked requests are about 0.0004–0.026 ms. The incoming traversal still has a repeated complete-response increase of 0.055–0.073 ms. Connection policy changes the shape of the short-request observations, and the measurements give no basis for treating the larger fixed-connection residuals as executor time. The pooled samples are diagnostic and leave the original acceptance protocol and verdict intact. Controller source, socket samples, raw results and the complete comparison are under `/private/tmp/graphite-macos-real64-11e/native-route-connection-reuse/`.

## Attempt 187 — accelerate the captured-directory fingerprint on Apple Silicon (2026-12-05)

Registry attribution repeatedly identifies SHA-256 compression in the captured-directory fingerprint. Candidate `4dc2250` uses the system CommonCrypto SHA-256 implementation as the per-component digest sink on macOS arm64. The stream still comes from the captured generation, retaining positioned reads, byte and length checks, and matching-opened-file identity checks. Other platforms keep the portable SHA-256 implementation. Component selection, manifest rendering and the final aggregate digest are identical. The C context layout and argument widths were checked against the installed SDK and independently reviewed. Thirteen directory tests passed, including held-generation replacement, observable in-place mutation, truncation, refill boundaries and unknown extensions. Strict release-mode Storage Clippy passed. All 64 persisted graph fingerprints reported by the native server's public metrics matched portable SHA-256 exactly.

Two local native complete 73-case comparisons used the same 64 frozen candidate graphs with parent `3681c36` and candidate `4dc2250`. All eight controls passed in both orders. Independent checks matched the full response body multisets and verified body hashes, complete consumption and all 64 request targets for all 9,198 responses per comparison.

| Order | Registry CPU, s | Registry ready, s | Registry peak RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 3.752126 → 3.635216 (−0.116910) | 2.935 → 2.846 (−0.090) | 1,238,843,392 → 1,237,368,832 |
| BA | 3.758290 → 3.618908 (−0.139382) | 2.912 → 2.738 (−0.175) | 1,237,303,296 → 1,239,449,600 |

Retain the repeated stage improvement. It has no intended query-engine change. Full CPU, RSS and query comparisons and the public fingerprint receipts are under `/private/tmp/graphite-macos-real64-11e/native-directory-sha/`.

## Attempt 188 — verify cumulative native registration resources against main (2026-12-05)

The uninstrumented retained native revision `4dc2250` ran both orders against main `b197eef15` on the corresponding 64 real graphs saved and independently verified in Attempt 184. Each order checked all eight controls and matched all 9,198 complete HTTP responses. The independent audit checked the actual 64-graph request scopes and recomputed the fixed per-case p50 and p95 from raw complete-body timings.

| Stage | AB CPU, s | BA CPU, s |
| --- | ---: | ---: |
| Registry load | 3.570670 → 3.695327 (+3.49%) | 3.601211 → 3.636978 (+0.99%) |
| First-use oracle | 1.253135 → 1.051457 (−16.09%) | 1.188606 → 1.061789 (−10.67%) |
| Pressure | 7.682130 → 1.803139 (−76.53%) | 7.584797 → 1.747854 (−76.96%) |

All six CPU comparisons and six peak RSS comparisons meet the separate 5% limits. Registry readiness still takes 199.2 and 155.8 ms longer in the measured orders. Under the fixed concurrent workload, 28 p50 cases and 30 p95 cases have positive deltas in both orders. The class-pair zero selection p95 moves from 0.449 to 0.687 ms and from 0.602 to 0.858 ms. The per-case latency gate remains open. Raw measurements, sealed corpus receipts and independent request checks are under `/private/tmp/graphite-macos-real64-11e/native-directory-sha/cumulative/`.

Local integrated source `e379a4d` contains the retained JVM writer `b837b7c` and this native change. Git tree equality verifies its tested native and JVM/schema source closures separately. The integrated source and closure receipt are under `/private/tmp/graphite-macos-real64-11e/schema-cumulative-candidate/`. The JVM build/save RSS result from Attempt 184 still applies to the identical JVM writer source. Hosted checks and publication of the cumulative source are separate.

## Attempt 189 — write flat producer scopes without cloning each reference (2026-12-05)

Earlier construction JFR attributed approximately 439 MB of sampled allocation weight to the `LocalDomains.record` role maps across 64 graphs. The flat encoder already knows the local scope to serialize. This candidate captures immutable flat role values into a reusable per-family map, checks the original producer scopes, and writes the normalized scope directly into the existing canonical encoding. The compact payload and independent replay and identity digests keep their previous contracts. Generic values still use the recursive normalizer.

Independent review of unretained `b16c059` found that a caller-provided map could reenter the emitter during iteration and clear the outer capture. The running benchmark was stopped and its partial output retained. The new regression reproduced a missing required role on that revision. Exact guarded candidate `0e5d5a5` uses an independent temporary map on reentry, rejects unknown keys before adding them to the capture, and clears the capture on all exits. The regression verifies both published rows, their order, their text and their self-references. The existing publication test verifies that foreign row scopes and foreign role references are rejected and a following valid record still publishes. The final 21 selected tests passed without skips, WebGraph Detekt passed, and the independently compiled trusted benchmark classes matched.

In the candidate-first native macOS exact comparison, both 4 GiB G1 forks built and verified the complete set of 64 shards. Each matched all 2,112 published files independently. Parent `b837b7c` to candidate `0e5d5a5`, fork CPU was 349.421 → 324.032 s, elapsed was 229.946 → 228.634 s and peak RSS was 3,251,224,576 → 2,838,003,712 bytes. Both arms showed brief system background activity. The measured parent CPU is above the parent results recorded in Attempt 183. In the parent-first order, fork CPU was 327.514 → 328.285 s, elapsed was 233.505 → 228.404 s and peak RSS was 2,949,791,744 → 2,859,925,504 bytes. Both outputs again matched all 2,112 saved files. The lower peak RSS and elapsed time repeat, while CPU is mixed. Retain the measured benefit and evaluate the exact cumulative source against main. Source, failure and success receipts and raw comparisons are under `/private/tmp/graphite-macos-real64-11e/jvm-flat-scope-write/`.

## Attempt 190 — verify cumulative construction RSS after guarded role capture (2026-12-05)

Uninstrumented native macOS orders compared main `b197eef15` with exact cumulative `0e5d5a5` on the same 64 pinned graphs under matched 4 GiB G1 forks. Both completed mapped readback. Independent SHA-256 checks matched all 1,536 main files and 2,112 candidate files in each order. The candidate also passed another eight input tests with no skips, covering Boot JAR/AAR entry identity, saved producer facts, and APK/DEX declarations and resolution input ordering.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 325.666 → 343.846 (+5.58%) | 227.131 → 231.188 (+4.057) | 2,880,700,416 → 2,957,099,008 (+2.65%) |
| BA | 330.143 → 326.964 (−0.96%) | 227.338 → 228.159 (+0.820) | 3,026,026,496 → 2,724,675,584 (−9.96%) |

Both paired peak RSS readings meet the 5% limit. AB process CPU exceeds its separate ceiling by 1.897 s. System background work appeared in observations during the AB arms and in BA main. Its impact cannot be isolated from these runs, and the paired CPU verdicts stand. Retain Attempt 189's repeated peak RSS and elapsed improvements. The cumulative construction CPU and exact native query per-case latency verdicts remain open. The integrated source `0e5d5a5` retains the verified native code from Attempt 188, with exact Rust source-tree equality and byte-identical graphs. Raw benchmarks, product receipts and the input checks are under `/private/tmp/graphite-macos-real64-11e/jvm-flat-scope-write/`.

## Attempt 191 — reuse JVM fact frame reader storage across batch closes (2026-12-05)

An earlier real64 JFR attributed 322.7 MB of sampled byte-array allocation weight to the framed-items sequence across 64 graphs. Candidate `b6dddb5` uses a buffer and length prefix owned by each iterator. Each batch still opens its own file at the consumed position, checks the same frame sizes and physical extent, updates the digest from the original prefix and bytes, and closes its file before yielding any decoded records. A paused iterator retains a bounded 64 KiB buffer, with no descriptor. Existing tests cover exact byte digest, prefix truncation, file truncation during decode, removal and replacement across batches, and malformed lengths. All 26 selected tests and WebGraph Detekt passed. The independent static review verified iterator-local storage, no descriptor escape and unchanged digest and EOF behavior.

Two local 4 GiB G1 pairs independently completed all 64 real saved-fact inventories with `0e5d5a5` and the isolated candidate. Process CPU moved from 9.711 to 9.588 s in AB and from 9.599 to 9.513 s in BA. Elapsed time moved from 7.539 to 7.475 s and from 7.502 to 7.517 s. Both observed peak RSS values declined slightly. These small CPU gains are preserved with the isolated candidate. They do not justify an expensive construction pair on this source with cumulative CPU still open. Raw phase receipts, the exact source and unchanged input digests are under `/private/tmp/graphite-macos-real64-11e/jvm-fact-frame-buffer/`.

## Attempt 192 — reduce JVM scratch key probe cost with keyed hashing (2026-12-05)

In the real64 saved-fact validation profile, 180 of 400 execution samples hit SHA byte-array access on the scratch/identity path. The local arm64 JDK reported SHA instructions unavailable. Candidate `8bb0d593` replaces the private scratch-table probe digest with SipHash-2-4 under a fresh key per index. Every matching fingerprint still triggers a complete byte comparison. Table growth and pending replay keep the per-index key. The persisted hashes, format, and validation semantics remain unchanged. Core passed 610 tests without failures or skips, including the 64 SipHash reference vectors and the existing forced-collision tests. Core Detekt passed. Independent review checked the implementation, key lifetime, collision resolution, table growth, and pending replay. The first harness proof used a wrong class name and stopped before measurement. The corrected proof verified the trusted harness classes and the candidate-specific class in the previously built artifact.

Both native macOS orders used matching 4 GiB G1 runtimes and completed validation of the same 64 saved real graphs.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 9.605 → 8.231 (−1.374) | 7.484 → 6.378 | 819,101,696 → 789,708,800 |
| BA | 9.593 → 8.222 (−1.371) | 7.590 → 6.323 | 803,209,216 → 802,504,704 |

Retain the diagnostic gain. The two whole-operation construction and save orders against main were started separately with fresh graph output and the same pinned real input. The diagnostic result alone does not establish construction CPU or RSS acceptance. Exact source, input proofs, reference vectors, tests and receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-scratch-key-hash/`.

## Attempt 193 — verify cumulative construction after the scratch index change (2026-12-05)

Main `b197eef15` and exact cumulative `8bb0d593` completed native macOS AB and BA orders. Each 4 GiB G1 fork built, saved and completed mapped validation of the same 64 pinned real shards. Independent checks verified the launched artifact hashes, the normal 4 GiB JVM shutdown receipts and the producer output. Each order matched all 1,536 main files and 2,112 candidate files against the corresponding retained reference byte for byte. Eight format-aware input tests also passed without skips on exact `8bb0d593`, covering JAR/AAR entry identity, saved producer facts, APK/DEX declarations and resolution-input ordering.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 322.936 → 335.156 (+3.78%) | 226.326 → 228.348 (+2.022) | 2,684,567,552 → 2,796,879,872 (+4.18%) |
| BA | 323.959 → 318.778 (−1.60%) | 227.418 → 226.311 (−1.107) | 3,182,084,096 → 3,066,494,976 (−3.63%) |

Both pairs meet the independent 5% CPU and peak RSS limits. Paired elapsed changes have opposite signs. macOS background activity was observed during the run. Its effect cannot be isolated from these samples, and all samples remain in the comparisons. Raw results, host observations and independent audits are under `/private/tmp/graphite-macos-real64-11e/jvm-scratch-key-hash/`. Retain `8bb0d593` as the integrated local candidate. The Rust/native and schema closures match the previous candidate, and both fresh v4 output sets are byte-identical to the inputs used in the existing native benchmark. The per-case native p50/p95 verdict and the hosted prerequisite checks remain open.

## Attempt 194 — reduce fact snapshot binding time in the 64-graph API (2026-12-05)

The current native server returned the independently verified inventory, both origin pages, timeout and recovery for all 64 graphs. A separate 12-second local sampling run measured 4,657 stack observations in the fact handler, including 4,373 within SHA-256 compression during `Pinned::digest`. This is sampling attribution for the fact API. Earlier general Cypher endpoint clocks cover a separate workload.

Candidate `8f95403` shares the existing component SHA-256 implementation between directory capture and fact snapshot binding. Apple Silicon uses the existing CommonCrypto implementation. Other targets retain the existing portable backend. Each digest consumes the same pinned bytes with the same checkpoints, byte charges, and EOF check. Binding identities, file formats, and verified-copy behavior stay unchanged. The diff moves the existing digest implementation unchanged. Storage fact tests passed 33 tests. The fixture-gated real64 test ran separately and verified all 1,596,342 typed facts and 896 qualifications across paired historical v3 and current v4 graphs. Directory capture passed 13 tests, Explore facts passed 11, and strict Storage Clippy passed.

Both unprofiled local orders compared the exact previous native product with the candidate on the same 64 saved graphs. Each arm measured 32 complete inventory transactions and 32 two-page origin transactions at C1. The two-page transactions consumed both pages and their followed records. Each arm retained 24 completed and 72 explicitly rejected transactions in the separate C4 saturation check, with successful inventory and pagination afterward. An independent audit verified each successful response, percentile calculation, and measurement identity. Across fresh processes, the first page carries a distinct query identity by design. After comparing that field independently, all response content matched. All inventory and terminal-page bodies also matched byte for byte.

| Order | Inventory p50/p95, ms | Two-page p50/p95, ms | C1 process CPU, s | Lifetime peak RSS, bytes |
| --- | ---: | ---: | ---: | ---: |
| AB | 587.263 / 623.835 → 482.906 / 523.573 | 1,258.855 / 1,416.908 → 1,061.098 / 1,108.289 | 58.569 → 49.058 | 2,716,811,264 → 2,719,072,256 |
| BA | 547.642 / 551.854 → 477.489 / 487.183 | 1,182.487 / 1,199.627 → 1,041.087 / 1,075.957 | 55.049 → 48.333 | 2,720,448,512 → 2,721,087,488 |

The repeated absolute improvements are 70–104 ms at inventory p50, 65–100 ms at inventory p95, 141–198 ms at two-page p50, and 124–309 ms at two-page p95, rounded to milliseconds. CPU falls 9.510 and 6.715 s. Peak lifetime RSS is practically unchanged and does not identify a query-only peak. The samples establish an incremental improvement on the JAR64 fact API and do not replace the general Cypher regression gate. Evidence, exact code, raw receipts and the source/result audit are under `/private/tmp/graphite-macos-real64-11e/fact-service-component-digest/`.

## Attempt 195 — verify the integrated fact-binding candidate against main (2026-12-05)

The first AB run completed the original fixed workload with exact queries and response equality. Its controller correctly rejected the semantic transition because the candidate's product-identity sidecar was missing. The failed run remains under `cumulative/AB/`. The corrected pair independently reproduced the previous product identity from committed objects before computing the new committed identity. The test commands, executables, pinned inputs and thresholds were otherwise unchanged.

Exact integrated `8f95403` and main `b197eef15` passed all eight controls and matched all 9,198 complete responses in each of the corrected native macOS real64 orders. The independent audit checked each complete response, its exact 64 graph IDs and the percentile calculation for every fixed query case.

| Stage | AB CPU, s | BA CPU, s | AB peak RSS | BA peak RSS |
| --- | ---: | ---: | ---: | ---: |
| Registry load | 3.536323 → 3.617027 (+2.28%) | 3.534479 → 3.607303 (+2.06%) | +3.05% | +4.00% |
| First-use oracle | 1.231080 → 1.028752 (−16.43%) | 1.247651 → 1.082891 (−13.21%) | +2.12% | +2.54% |
| Pressure | 7.651479 → 1.776323 (−76.78%) | 7.651833 → 1.764362 (−76.94%) | +1.99% | +1.95% |

All six CPU and six peak RSS comparisons pass their separate 5% limits. Registry ready wall time rises by about 103 and 88 ms. In the fixed C4 pressure workload, p50 increases in both orders for 50 cases, and p95 increases in both orders for 46. The highest candidate p50 and p95 among these respective repeated-regression sets are 1.181 and 1.676 ms. The approved latency verdict for this run is recorded in Verification 205. No broader Cypher optimization was performed. The change is retained for the fact API gains measured separately in Attempt 194. The JVM/frontend and schema source closures still match the exact construction candidate. Raw evidence is in `/private/tmp/graphite-macos-real64-11e/fact-service-component-digest/cumulative-qualified/`.

## Verification 196 — repeat public format and system handoffs on the integrated candidate (2026-12-05)

Exact integrated source `8f95403` built the JVM CLI and used the independently verified native executable from Attempt 195. Eight JVM entry and producer tests and all six native release input tests passed without skips. The native suite covers ELF, Mach-O, embedded IPA images and dSYM. Actual PetClinic customer-service classes retained the same 15 class and 92 method declarations in packaged JAR, controlled WAR and raw class-directory layouts. Current JS, TS and ES handoffs match the six-family, ten-record independent inventory. The pinned Swift producer IR matches the independent inventory of 244 records in 13 families in both directory and archive forms, through both readers.

The historical Signal IR was imported into a fresh JVM directory, which the native CLI verified, packed and unpacked. An initial adapter passed the JVM directory directly to the archive-only unpack command. The corrected run preserved the original JVM output and produced an explicit archive. JVM and native queries matched the prior oracle for 331,236 nodes, 147,002 call sites and 153,346 dataflow edges. The historical fact inventory still carries a single import-provenance fact with no inferred coverage or qualification.

All eight pinned PetClinic release JARs were built again with the exact JVM product. Native CLI, HTTP and MCP confirmed the same source-backed candidate across eleven bound snapshots. Impact still reports one possible site with unknown exact count. Omission of the customer artifact returns 400. An in-place, same-length byte change in a private customer graph returns the integrity error at 500. Neither returns partial results, and restoring the original bytes restores the exact successful result. The source JAR digests match before and after the full replay.

The isolated evolution rehearsal added one optional parameter field to the copied catalogue and its IR binding, regenerated the codecs, and advanced only the isolated storage header to version 5. The JVM reader consumed the evolved Rust output, spilled, saved and read the evolved value, and the Rust reader consumed the JVM result. The production graph format remains 4. This is local correctness evidence on the integrated source. Hosted/platform gates and the fixed Cypher latency verdict remain independently open. Receipts and original logs are under `/private/tmp/graphite-macos-real64-11e/integrated-format-correctness/`.

## Verification 197 — check native short-query repeatability and the delivery tree (2026-12-05)

Two negative controls used the exact existing native real64 protocol on local macOS. One compared main `b197eef15` to itself, and one compared integrated `8f95403` to itself. Both arms of each control used the same executable, the same saved 64-graph manifest and the fixed connection-close C4 workload. Both controls passed all eight checks and matched all 9,198 complete responses. The independent audit recomputed each nearest-rank percentile from the full response samples.

| Control | Cases with higher p50, of 73 | Median signed p50 change, ms | Cases with higher p95, of 73 | Median signed p95 change, ms |
| --- | ---: | ---: | ---: | ---: |
| Main vs same main | 72 | +0.107 | 69 | +0.217 |
| Candidate vs same candidate | 31 | −0.003 | 50 | +0.068 |

For 31 of the 50 repeated main-to-candidate p50 increases and 33 of the 46 repeated p95 increases, the smaller of the two AB/BA deltas is no larger than the maximum observed absolute self-pair change for that exact case. In 17 p50 and 26 p95 cases, both AB/BA deltas meet that description. These are descriptive comparisons with one self-pair per product. They demonstrate variation with the product held fixed and do not establish a noise bound or explain every specific AB/BA difference. Verification 205 corrects the original latency verdict using the approved rule. Raw evidence and the exact comparison are under `/private/tmp/graphite-macos-real64-11e/native-real64-repeatability-control/`.

In an isolated index, applying the integrated delta to the actual #238 head `5da551732` produced the exact tested tree `b810c0756cbe3941690c3e7984ca9a76cced1209`. Local merge-tree checks against the current #239 base `d11023039` and main `b197eef15` both produced that exact tree without conflicts. The live #239 head still has no check results and is blocked by GitHub. No worktree or remote reference changed. The local tree receipt is under `/private/tmp/graphite-macos-real64-11e/integrated-delivery-tree-check/`.

## Verification 198 — check mixed system facts and Cypher behavior under PetClinic load (2026-12-05)

Native macOS `8f95403` loaded the eight exact PetClinic service graphs and three static-route snapshots from Verification 196. Three simultaneous clients alternated system resolution and impact requests against all 11 bound snapshots while one client issued a Cypher query against all eight service graphs over 24 synchronized rounds. The Cypher oracle sums the eight graph-local CLI counts, each independently confirmed from the v4 node-file header. Every Cypher response completed and returned 17,501 nodes with the exact eight service graph IDs. All 24 Cypher HTTP intervals overlapped an eventually successful fact request in the same round. These are client-observed overlaps, with no claim about execution instruction timing.

The fact lane completed 24 requests with the exact known results. It rejected 48 with the typed `facts_concurrency_limit` envelope, `Retry-After: 1` and no partial result. The Prometheus counters confirmed 48 fact-lane rejections and zero Cypher-lane rejections. Both active counts returned to zero, and system resolve, impact and cross-graph Cypher each returned their expected result immediately afterward. A second correctness replay preserved all preflight and recovery bodies, repeated the same counts, and verified exact executable, input and oracle file hashes before and after. A preflight launch initially used the wrong bind option and exited before loading graphs. The corrected run uses the real `--bind-address` flag.

This verifies expected bounded overload, cross-graph query availability and recovery for this mixed, finite system workload. It does not set a latency, sustained-capacity or production throughput target and does not change the separate real64 latency gate. Raw responses, verified fixture references and counters are under `/private/tmp/graphite-macos-real64-11e/petclinic-mixed-workload/`.

## Verification 199 — repair the current-format directory rebuild acceptance test (2026-12-05)

The integrated native macOS JVM run at `8f95403` found one WebGraph failure in 709 tests, with eleven platform or environment skips. Rebuilding a flat graph with interrupted publication artifacts produced the expected current v4 catalogue. The test incorrectly required the historical fixture's v3 version, and looked for the catalogue at the logical root instead of the new selected directory. The original XML failure records `expected:<3> but was:<4>`. All six other JVM modules completed and their local Kover reports show zero missed lines.

Test-only commit `c10d84b` checks the actual selected generation and requires the current compact catalogue. It preserves the existing checks for complete records, qualifications, applicability, and preservation of the original foreign attachments. Historical fixtures still require v3 by default, including the original v3 graph and its preserved resave. All nine focused directory tests and WebGraph Detekt passed. The normal product source and benchmark artifacts remain byte-identical. The corrected integrated tree applies to #238's current head and merges locally against both its #239 base and `main` with the same tree and no conflicts.

The first corrected full WebGraph run passed but reported 62 missed lines, including five entries outside the previously identified platform-only gaps. Candidate `d54e8ab` adds behavior checks for duplicate roles in the two compact maps, a disappeared verified publication entry, and optional CommonCrypto loading failures. It removes an unused default argument and places the unchanged compact prefix at file scope. A fixture assertion initially referred to `size` instead of `bytes` and was corrected before execution. The 23 selected tests passed and the optional imported fixture test was skipped. The revised complete WebGraph run passed 701 tests with eleven skips. Across the seven JVM modules, the final aggregate is 3,979 passes, eleven skips and zero failures. The macOS native lock test ran without skips. All seven Detekt tasks passed.

Six modules have zero missed lines locally. WebGraph reports 11,469 covered lines and 57 missed lines. All 57 are in six platform-support source files unchanged relative to the published PR head. Hosted platform aggregation remains required. Native and schema source closures are identical to Attempt 195. The added JVM production refinements need a current build/save comparison; Attempt 193 remains the verified observation for the previous writer. The final repaired integrated tree also applies and merges locally without a conflict while retaining the same tree. Exact scopes, original failure XML, all final report XML files and the merge receipt are under `/private/tmp/graphite-macos-real64-11e/integrated-jvm-coverage/`.

## Attempt 200 — measure construction on the coverage-repaired JVM candidate (2026-12-05)

Exact `d54e8ab` and main `b197eef15` built, saved and read back the same 64 real graphs in both native macOS orders with matching 4 GiB G1 forks. The trusted driver bytecode and execution artifact hashes matched. The independent corpus verification matched all 1,536 main files and 2,112 candidate files against their earlier reference corpora in each order.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 329.604 → 336.829 (+2.19%) | 224.805 → 228.308 (+3.503) | 3,005,005,824 → 3,185,934,336 (+6.02%) |
| BA | 328.936 → 335.979 (+2.14%) | 228.472 → 231.687 (+3.215) | 3,225,731,072 → 3,099,443,200 (−3.92%) |

Both CPU comparisons pass. AB peak RSS exceeds its independent 5% ceiling by 30,678,221 bytes. BA peak RSS passes. Both elapsed observations are higher. macOS MediaAnalysis activity was observed during the run, and its effect was not isolated. Both pairs retain their original results. The previous writer's resource pass remains in Attempt 193. The coverage-repaired candidate still has an open construction RSS verdict. Raw measurements, host observations, and the byte checks are under `/private/tmp/graphite-macos-real64-11e/jvm-coverage-repaired/`.

## Attempt 201 — precompute flat fact reference expansion costs (2026-12-05)

An instrumented native macOS build of the exact `d54e8ab` product completed all 64 real graphs. The independently verified corpus matches all 2,112 files from the exact prior uninstrumented candidate. The sampler attributed the final lifetime peak of 2,971,271,168 bytes to product load at 46.697–48.355 seconds, before save and mapped readback. JFR weighted the `CompactFactRecord.withinExpansionLimit` linked-key iterators at 575,783,976 bytes across 52 events. Two heavily weighted events in the peak interval contribute 244,524,512 bytes of that estimate. These sampled allocations identify an existing per-record iterator, rather than measuring live retained objects or explaining the earlier uninstrumented RSS overrun. A failed diagnostic build omitted its phase helper. The successful retry used the prior helper and left both logs in the scratch directory.

Candidate `f68454f` computes the cost of required local references once per flat family and keeps optional reference names and costs in an array. This fast path runs after the existing shape and original scope checks. Each optional reference contributes its cost only when the role is present. The generic encoder and decoder still validate the set of references in the actual envelope. Canonical identity bytes, the limit, and full-frame fallback retain their earlier rules. The prior run's readback and per-family validation remain mandatory. An independent test compares required and optional reference admission immediately below, at and above each generic boundary. The compiled flat check uses array indexing, with no per-record key iterator. Fifteen selected tests and WebGraph Detekt passed, and the imported external fixture test was skipped. The normal fixed AB and BA construction comparisons against main were launched after these gates. Raw JFR, phase audit and file receipts are under `/private/tmp/graphite-macos-real64-11e/current-construction-rss-attribution/`. Candidate build, tests and comparisons are under `/private/tmp/graphite-macos-real64-11e/jvm-flat-expansion-cost/`.

Both fixed native macOS orders compared exact `f68454f` with main `b197eef15`. Each matched 1,536 main files and 2,112 candidate files byte for byte, with normal 4 GiB G1 shutdown receipts and exact artifact hashes. The candidate's independent code review found no violation of the shape, scope, fallback or reentrancy contracts.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 321.258 → 343.416 (+6.90%) | 224.602 → 230.395 (+5.793) | 2,516,451,328 → 2,953,150,464 (+17.35%) |
| BA | 324.270 → 329.710 (+1.68%) | 226.914 → 227.280 (+0.366) | 3,460,562,944 → 3,128,639,488 (−9.59%) |

AB exceeds both resource limits while BA satisfies both. The two main peak RSS observations differ by 944,111,616 bytes with the same binary and pinned inputs, much larger than the 5% resource allowance. This is empirical reference variation, not a confidence bound or a performance waiver. Eliminating the iterator is demonstrated by bytecode, but these cumulative trials do not demonstrate a repeatable build/resource benefit attributable to the candidate. Retain the experiment in its isolated checkout. The integrated candidate remains `d54e8ab` and its verdict remains as recorded in Attempt 200.

## Attempt 202 — write temporary record keys directly into their final buffer (2026-12-05)

The current construction JFR records 174 weighted byte-array samples, 67 data-output-stream samples and 31 byte-array-output-stream samples under the temporary record-key encoder. Those events measure allocation traffic across all stages. The recording's old-object samples are emitted at the end and do not identify which objects were retained at the earlier construction RSS peak.

Candidate `74435cd` writes the zero tag, big-endian family ordinal and existing UTF-8 key bytes into one correctly sized final array. Semantic identity encoding, collision resolution, key equality and on-disk graph bytes are unchanged. The first version used manual shifts and was rejected by Detekt. The final ByteBuffer version passed all 610 Core tests and Detekt. A separate byte check matched all 70 encodings against the old DataOutputStream path, including multibyte ordinals and UTF-8 input. Independent review confirmed exact key representation and ownership.

Both short native macOS 64-graph saved-fact checks used the same pinned v4 manifest and matching 4 GiB G1 JVMs. Both exact candidate and parent completed all 64 inventories in each order. Artifact and input hashes match before and after, and all four heap guards closed normally.

| Order | Process CPU, s | Elapsed, s | Peak process RSS, bytes |
| --- | ---: | ---: | ---: |
| AB | 8.654 → 8.214 | 8.114 → 6.895 | 782,909,440 → 805,158,912 |
| BA | 8.427 → 8.218 | 6.941 → 6.879 | 799,277,056 → 808,255,488 |

Keep the repeatable small validation CPU improvement in isolation. The stage peak RSS increased in both orders. There is no basis to assign the earlier construction RSS excess to this change or run a further whole construction cycle solely for the small phase CPU gain. The integrated candidate remains `d54e8ab`. Raw JFR attribution, exact source, correctness, and phase evidence are under `/private/tmp/graphite-macos-real64-11e/jvm-direct-record-key/` and `/private/tmp/graphite-macos-real64-11e/current-construction-rss-attribution/`.

## Verification 203 — preserve actual native toolchain output across a shared query (2026-12-05)

The exact native product from integrated `d54e8ab` consumed local compiler/linker output. Go produced an arm64 Linux ELF whose Build ID and defined `main.main` symbol matched LLVM observations. Clang and LLD produced a separate dynamically linked arm64 ELF whose declared `DT_NEEDED` library, imported symbol and Build ID matched the toolchain evidence. The macOS universal Mach-O retained both architectures, exact slice extents, and both UUIDs from Lipo and dwarfdump. The matching compiler-produced arm64 dSYM produced one debug correspondence. The x86_64 dSYM supplied for the arm64 executable retained its observed identity and returned `no_exact_match`, with no correspondence.

The iPhoneOS SDK produced an arm64 application and a framework; their binaries were packaged in a controlled IPA. File content identities and framework membership matched the ZIP bytes. The executable's `@rpath` library request and imported marker remained present when the framework was removed. An image-local `@loader_path` run path yielded exactly one package-local candidate with the framework installed and zero without it. A separate `@executable_path` run path was retained as an observation and produced zero candidates under the current resolver's declared partial coverage. The exercise verifies static input facts and rule bounds. The IPA is a local toolchain fixture without a device installation or runtime execution.

A single HTTP facts query selected ELF, Mach-O and IPA graphs together. It returned all five image records in pages of two, two and one, and followed six artifact or entry records. All complete typed results matched the independent single-archive inventories. Both cursors bound all three input snapshots. The archives passed integrity verification and input hashes were checked after use. Retained sources, compiler/tool receipts, archives and full HTTP results are under `/private/tmp/graphite-macos-real64-11e/native-toolchain-handoffs/`.

## Verification 204 — isolate client connection policy on the current native product (2026-12-05)

The two uninstrumented product executables and their saved 64-graph manifests come from Attempt 195. Controller `45741b9f4` differs from that attempt's controller only by enabling four idle connections and removing the explicit close header. The two native macOS orders keep eight Rayon threads, all 73 queries, C4 pressure and separately timed C1. All eight controls passed in each. An independent audit checked every request's exact graph IDs against its manifest, HTTP status, complete body length and SHA-256, and recomputed the nearest-rank percentiles. Both orders matched 9,198 complete responses, including matching the prior request/response multisets on each arm.

| Selected C4 p95 (ms) | Fixed AB | Fixed BA | Pooled AB | Pooled BA |
| --- | ---: | ---: | ---: | ---: |
| Variable length | 0.457 → 0.778 | 0.727 → 1.095 | 0.305 → 0.369 | 0.341 → 0.358 |
| Typed one-hop | 0.535 → 0.853 | 0.661 → 1.076 | 0.389 → 0.406 | 0.379 → 0.415 |
| Case-insensitive zero selection | 0.254 → 0.558 | 0.364 → 0.821 | 0.203 → 0.162 | 0.212 → 0.177 |
| Class-pair zero selection | 0.280 → 0.567 | 0.471 → 0.756 | 0.178 → 0.195 | 0.213 → 0.185 |
| Case-insensitive DISTINCT zero selection | 0.272 → 0.555 | 0.440 → 0.834 | 0.237 → 0.178 | 0.226 → 0.178 |
| Literal parameter zero selection | 0.274 → 0.546 | 0.410 → 0.740 | 0.216 → 0.168 | 0.246 → 0.168 |
| With aggregate | 43.461 → 26.601 | 42.805 → 27.502 | 41.598 → 26.587 | 44.033 → 26.736 |
| Group count | 42.724 → 26.006 | 41.779 → 26.553 | 42.736 → 26.353 | 44.871 → 26.648 |

The first six rows were selected by repeated absolute p95 cost in the fixed workload before measurement. The pooled diagnostic has 17 repeated p50 increases and 10 repeated p95 increases, compared with 50 and 46 in the fixed workload. The largest p95 increase repeated in both pooled orders by the same ranking is `shape-skip`, 0.785 → 0.853 and 0.780 → 0.833 ms. Connection policy affects the short-query result materially. The diagnostic supports keeping executor changes limited to a demonstrated product cost. It does not establish a noise bound or replace the fixed acceptance verdict. No product or controller change was retained from this verification. Raw requests, responses, resource receipts and comparisons are under `/private/tmp/graphite-macos-real64-11e/d54e8-native-connection-attribution/`.

## Verification 205 — apply the approved latency rule to the fixed real64 samples (2026-12-05)

The repeated positive deltas in Attempt 195 were incorrectly treated as a latency verdict. The project records the approved 100 ms or 5% case tolerance, whichever is larger, with two-base/two-candidate intervals and the isolated-tail and collision checks for cheap cases. The [review on #238](https://github.com/johnsonlee/graphite/pull/238#issuecomment-7336931458) also directed use of the gate's own functions. This review reuses the original fixed-connection AB and BA samples for main `b197eef15` and native candidate `8f95403`. It uses no pooled samples and does not rerun or select a pair.

The adapter feeds independently checked per-case complete-body quantiles and first-use samples to unchanged verdict functions from `9273333a7502f0ab7d77052375561c53e5128b1a`. Both pairs have 73 C4 cases with 20 pressure samples per arm and 40 complete C1 samples for each isolated case. All 73 qualify for the isolated tail on both orders, and all pass their separate C4 collision bound. All 73 C4 p50 and all 73 protocol p95 verdicts pass, with zero indeterminate or failing. The 50 repeated positive p50 deltas and 46 repeated positive pressure p95 deltas remain valid observations. First-use has 69 PASS and four INDETERMINATE cases, zero failures, and the first-use elapsed interval passes. The first-use stage wall is 381.701 → 244.493 ms and 404.470 → 212.867 ms.

Registry-ready wall is 2,605.391 → 2,708.768 ms and 2,638.665 → 2,726.882 ms, within its recorded 5% wall allowance. The strict pressure-stage elapsed check passes, 1,028.196 → 704.636 ms and 1,090.378 → 767.349 ms. All independent 5% CPU and peak RSS comparisons remain as recorded in Attempt 195. The historical 10% resource defaults were not used. This closes the fixed real64 warm latency finding for these exact binaries and phases. The construction RSS and delivered revision's hosted checks remain separate requirements. Exact module, adapter, input hashes and case verdicts are under `/private/tmp/graphite-macos-real64-11e/attempt195-approved-latency-verdict/`.

## Verification 206 — repeat the exact main writer on the native host (2026-12-05)

Two consecutive native macOS arm64 forks used the same `b197eef15` writer, JDK, trusted driver, Darwin observer, four pinned fixture JARs and 4 GiB G1 settings as Attempt 200. Each completed the usable-save and mapped-readback boundary for 64 real graphs. The input and artifact hashes match. Independent corpus verification matched 1,536 files from each arm to the same retained main corpus. All heap startup and normal-shutdown receipts passed. Sampled host process activity is retained alongside the full measured windows.

| Metric | First main fork | Second main fork | Change |
| --- | ---: | ---: | ---: |
| JMH elapsed (s) | 227.074 | 230.505 | +3.430 |
| Fork CPU (s) | 318.555 | 327.443 | +8.888 (+2.79%) |
| Fork peak RSS (bytes) | 3,105,800,192 | 3,376,283,648 | +270,483,456 (+8.71%) |

The observed same-writer RSS spread exceeds both 5% and the 30,678,221-byte excess in Attempt 200. One controlled pair quantifies this observation without estimating a general bound or assigning any earlier difference to the writer or host. Attempt 200 retains its measured overage and the construction gate remains open. The result supports requiring attributable evidence before changing the writer again. Raw resource and corpus receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-construction-main-self-control/`.

## Verification 207 — complete whole-input JVM correctness on the integrated writer (2026-12-05)

The exact JVM product `d54e8ab` passed the trusted whole-JAR build, save and mapped readback of Tika, Hive and Kotlin compiler under 4 GiB G1 on native macOS arm64. The three named JMH cases completed production fact saves. Each checked the saved catalogue seal and extraction input binding, validated nonempty declaration inventories and compared the mapped graph to the source along the existing node, relationship, CallSite, branch-definition and method checks. The harness retained catalogue digests for all three outputs. Trusted benchmark classes matched and all seven input/artifact hashes were unchanged.

The first post-run audit assumed exactly four JVM guard receipts and returned an assertion error after JMH completed. The corrected audit examined all six guard receipts, each showing the same 4 GiB heap and normal shutdown, together with all three exact benchmark and correctness records. It reused the completed artifacts without rerunning. These are correctness and heap checks only. Raw logs, the failed audit and corrected receipt are under `/private/tmp/graphite-macos-real64-11e/d54e8-native-whole-jar-correctness/`.

## Attempt 208 — reuse flat producer role slots (2026-12-05)

The exact parent `d54e8ab` allocation profile attributed about 239 MB of sampled `LinkedHashMap.Entry` weight to producer row capture. In isolated candidate `b96042c`, flat-family capture reuses role slots, preserves first-seen field order and clears occupied slots on every exit. The shared shape and scope checks remain on the existing path. The compiled capture does not allocate map entries per row. Fifteen focused tests passed, one external fixture was skipped, and WebGraph Detekt passed. Tests cover reentrancy, clearing an optional field after valid and rejected rows, and canonical/compact parity. The first local test invocation failed in its test-filter init script before any tests ran, and the corrected invocation passed. Independent review identified eager slot allocation for very wide or reentrant definitions as an additional cost before this approach could be considered for delivery.

Both fixed native macOS orders completed all 64 builds, saves, and mapped readback in matching 4 GiB G1 forks. In each order, all 2,112 files per arm match the prior exact parent corpus. The input and benchmark artifact hashes match the pre-run seals. The trusted harness classes and heap shutdown receipts were checked.

| Order | Process CPU (s) | JMH elapsed (s) | Peak process RSS (bytes) |
| --- | ---: | ---: | ---: |
| AB | 330.708 → 341.159 (+10.451, +3.16%) | 227.675 → 231.448 (+3.774) | 2,911,191,040 → 2,799,730,688 (−111,460,352, −3.83%) |
| BA | 323.314 → 333.828 (+10.514, +3.25%) | 229.493 → 228.713 (−0.780) | 3,072,655,360 → 3,141,730,304 (+69,074,944, +2.25%) |

The first order's RSS reduction reverses in the other order, while both orders add about 10.5 CPU seconds. Leave the experiment isolated. The exact integrated source remains `d54e8ab`, and its independent 5% construction RSS gate remains open. The pinned source, compiler output, tests, host observations, complete resource data and corpus receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-flat-role-slots/`.

## Verification 209 — align the construction RSS window with JVM heap growth (2026-12-05)

Reprocessed the exact `d54e8ab` real64 flight recording used in Attempt 201. The final lifetime RSS rise occurred during the tenth product-load window, for `fixture-android-09`. Using the recording's absolute event timestamps, G1 collection 127 reduced used heap from 937.70 to 393.27 MiB while committed heap grew from 1,260 to 2,396 MiB. Within that same window, collection 128 reduced used heap from 1,745.27 to 489.27 MiB. The ensuing remark shrank committed heap to 1,160 MiB. This is a transient heap expansion, with a much smaller measured post-collection live heap.

The largest weighted sample attributed to the fact reference-expansion iterator occurred after both collections 127 and 128 and after commitment had shrunk again. It cannot explain the earlier growth in this recording. Before collection 127, prominent samples came from ordinary ZIP filesystem indexing, classfile parsing and method conversion, including code shared with main. Sample weights describe allocation traffic and do not identify what caused G1 to select its new heap size or rule out a smaller retention effect. Reuse this evidence to distinguish early archive and graph loading from later fact emission. The extracted events and full sampled stacks are under `/private/tmp/graphite-macos-real64-11e/exact-construction-peak-gc/`.

## Attempt 210 — close class archive readers at graph materialization (2026-12-05)

The ordinary JAR and directory-with-JAR paths kept the `ParsedClassLocation` ZipFS open after loading. The graph owns a different archive handle, so closing it released only that latter handle. An independent native descriptor probe on the exact parent `d54e8ab` saw two handles on the input while the graph was open and one after graph close, and could still read the expected resource. The leak's success-path condition also exists in main `b197eef15`.

Candidate `b848344` closes the loader-owned class readers after normal and observed graph materialization while graph resources retain their own lifetime. Standalone JAR, standalone ZIP and directory-member JAR probes each see one graph-owned handle with the graph open and zero after close. Each reads the expected resource. The independent source review checked the shared loader entry points and confirmed folding and producer extension callbacks complete before class archive closure. SootUp ran 835 tests with zero skips or failures, and Detekt passed. The exact candidate also passed the three whole-JAR Tika, Hive and Kotlin compiler build/save/readback correctness cases, including the producer-catalogue checks and all six normal-shutdown 4 GiB heap receipts. The candidate is retained in its isolated source as a verified lifecycle fix.

Both native macOS cumulative orders against exact main completed the 64-graph build, usable save and mapped readback with matching 4 GiB G1. The independently verified corpora match all 1,536 base and 2,112 candidate reference files in each order. All input and artifact seals matched. The process passed the heap guard.

| Order | Process CPU (s) | JMH elapsed (s) | Peak process RSS (bytes) |
| --- | ---: | ---: | ---: |
| AB | 324.281 → 336.868 (+12.588, +3.88%) | 227.851 → 231.046 (+3.196) | 2,656,616,448 → 3,010,789,376 (+354,172,928, +13.33%) |
| BA | 333.160 → 323.776 (−9.384, −2.82%) | 227.537 → 228.589 (+1.052) | 2,938,699,776 → 2,786,836,480 (−151,863,296, −5.17%) |

Both CPU comparisons are within 5%. The first RSS observation exceeds its own 5% ceiling by about 221.3 MB. The reverse comparison is within the limit. The measured pair establishes neither RSS recovery nor an attributable resource saving from this fix. The integrated candidate stays `d54e8ab`. Exact source, archive probes, fork resources, output audits and inputs are under `/private/tmp/graphite-macos-real64-11e/jvm-class-archive-lifetime/`.

## Verification 211 — isolate the fact path on the same native JVM product (2026-12-05)

The scratch driver varies only whether exact `d54e8ab` uses the production fact session and publication or its ordinary graph-only entry points. Both modes use the same instrumented artifact, real64 source shards, structural writer and full save/readback checks in fresh 4 GiB G1 forks. In each order, all 1,472 common structural files match byte for byte. The 2,112 files in each normal arm match the earlier current-format reference, and all normalized source, resource, CallSite index and workload provenance rows agree. Only the normal arms carry fact files. The graph-only arm is an attribution control.

| Boundary | AB graph-only → facts | BA graph-only → facts |
| --- | ---: | ---: |
| Product-load CPU (s) | 125.817 → 134.800 (+8.983) | 124.030 → 140.249 (+16.219) |
| Product-load heap allocations (GB) | 120.892 → 123.265 (+2.373) | 120.473 → 123.330 (+2.857) |
| Save CPU (s) | 55.354 → 57.224 (+1.870) | 56.221 → 61.800 (+5.579) |
| Save heap allocations (GB) | 25.544 → 40.700 (+15.156) | 25.543 → 40.970 (+15.428) |
| Whole iteration elapsed (s) | 219.945 → 226.928 (+6.982) | 219.199 → 229.064 (+9.865) |
| Whole iteration CPU (s) | 314.366 → 320.762 (+6.397) | 312.088 → 337.005 (+24.917) |
| Peak process RSS (bytes) | 2,831,990,784 → 3,098,673,152 (+266,682,368) | 2,886,762,496 → 2,876,801,024 (−9,961,472) |

Final fact validation accounts for about 15.478 GB of allocation traffic in each normal fork, and 8.498 and 8.211 CPU seconds. HotSpot's all-thread heap allocation counter approximates cumulative traffic. It does not measure live or resident memory. The normal forks reach their final peaks during a legacy graph write and the distribution read respectively. The graph-only forks peak during product load and graph save. This isolates a repeatable save-validation allocation cost without establishing a repeatable fact-path RSS increase. Exact diagnostic overlay, samples, GC logs and byte audits are under `/private/tmp/graphite-macos-real64-11e/jvm-real64-fact-path-attribution/`.

## Attempt 212 — reuse bounded UTF-8 decode storage for saved fact rows (2026-12-05)

Verification 211 locates the repeated 15.478 GB allocation cost in final fact validation. The earlier JFR sample nominates `FactJson.read`, including temporary character buffers and strings. Isolated candidate `9742101` reuses a bounded UTF-8 decoder buffer for small records in each saved compact-family iterator. Large records use the original bounded path. The common strict JSON parser still checks duplicate fields, malformed UTF-8, Unicode scalar values and trailing content. Record strings own their contents. Each iterator has a private buffer and the existing framing, file closure, validation and binding checks stay in place.

Twenty-one focused tests passed, one fixture-gated test was skipped, and WebGraph Detekt passed. Independent source review found no shared mutable buffer across interleaved iterators. A full semantic replay of the saved corpus computed identical length-framed canonical record digests for 1,596,342 records in 384 family inventories across 64 graphs.

| Saved-fact validation | AB parent → candidate | BA parent → candidate |
| --- | ---: | ---: |
| Approximate heap allocations (GB) | 15.368 → 14.183 (−1.186) | 15.392 → 14.107 (−1.285) |
| Process CPU (s) | 8.572 → 8.272 (−0.300) | 8.424 → 8.505 (+0.080) |
| Elapsed (s) | 7.707 → 6.796 (−0.911) | 6.357 → 6.334 (−0.023) |
| Peak process RSS (bytes) | 820,248,576 → 790,298,624 (−29,949,952) | 820,199,424 → 817,725,440 (−2,473,984) |

All four native measurement forks validated the complete same saved corpus and shut down normally at 4 GiB. The allocation improvement repeats and justifies retaining the candidate. CPU direction is mixed. The scoped RSS measurements do not establish main-relative construction recovery. Exact source and all diagnostic evidence are under `/private/tmp/graphite-macos-real64-11e/jvm-fact-reader-utf8-scratch/`.

The previously fixture-gated Rust-to-JVM case then passed with zero skips. The input archive's published SHA-256 matched, the trusted Rust CLI unpacked the format-4 archive, and the candidate compared its full typed inventory and records against the matching format-3 JVM directory. The two catalogues carry the same semantic specification.

The exact uninstrumented candidate then completed the predeclared native macOS cumulative AB order against main `b197eef15`, with matching 4 GiB G1 forks, full save/readback, allocation instrumentation disabled, both sets of input seals and all heap receipts. All 1,536 main and 2,112 candidate files match the pinned reference bytes independently.

| Cumulative AB | Main → candidate |
| --- | ---: |
| Process CPU (s) | 324.396716 → 340.641899 (+16.245183, +5.0078%) |
| JMH elapsed (s) | 229.551 → 230.090 (+0.539) |
| Peak process RSS (bytes) | 3,076,800,512 → 3,025,977,344 (−50,823,168, −1.65%) |

The RSS result is within the ceiling. CPU exceeds the independent 5% limit by 0.025347 s. A background Photo Analysis process appeared in one host snapshot during the candidate; its effect was not isolated. The predeclared procedure stopped at the first out-of-limit order, preserving its raw observation. Keep the verified saved-fact improvement in isolation, with no cumulative pass. The cumulative report and the explicit parser interoperability test are in the same experiment directory.

## Attempt 213 — compose the verified frame and UTF-8 reader buffers (2026-12-05)

Candidate `cc5adc9` applies the retained frame-reader improvement from Attempt 191 to the UTF-8 reader from Attempt 212. The file handle still belongs to the current batch, read-ahead is discarded before yielding, and each callback receives an independent frame. Each iterator owns both buffers. Fifty-five selected WebGraph tests passed, including the Rust-written v4 to JVM-written v3 fixture with no skips, and Detekt passed.

The same 64 sealed v4 graphs were validated in all four fresh native macOS forks with matching 4 GiB G1.

| Saved-fact validation | AB parent → candidate | BA parent → candidate |
| --- | ---: | ---: |
| Heap allocation estimate (GB) | 14.184 → 13.248 (−0.936) | 14.107 → 13.304 (−0.802) |
| Process CPU (s) | 8.628 → 8.575 (−0.053) | 8.454 → 8.247 (−0.207) |
| Elapsed (s) | 7.897 → 8.281 (+0.384) | 6.271 → 6.447 (+0.176) |
| Peak process RSS (bytes) | 803,651,584 → 806,518,784 (+2,867,200) | 818,823,168 → 817,299,456 (−1,523,712) |

All original observations, driver and manifest hashes, and four normal-shutdown heap receipts are retained. Allocation and CPU improve in both orders while elapsed slightly increases and RSS is mixed. Retain the incremental result for composition without using it as a cumulative acceptance comparison. Raw evidence is under `/private/tmp/graphite-macos-real64-11e/jvm-composed-fact-readback/`.

## Attempt 214 — queue adjacent identical references once (2026-12-05)

The independent real64 reference census in Attempt 151 counted 1,314,546 adjacent exact repeats among 1,740,442 target references. That implementation skipped repeat index probes only after the private queue had already encoded, written and read each target. Candidate `17dd622` remembers the previously enqueued immutable reference within each dataset's resolver and uses complete scope, definition and occurrence equality before constructing a duplicate key. Each reuse still checks the pending channel and interruption. The first reference remains queued and needs exact membership after the index is complete. Fact records and multiplicities are untouched.

The first two lint runs rejected the return count and nesting of the initial implementation. The final private resolver passes Core Detekt and all 611 Core tests without skips. The added test covers forward targets, missing targets, and interruption on the duplicate fast path. A full semantic replay of the changed reader and key consumer matches the previously retained canonical record digests for all 1,596,342 facts in 384 family inventories across the same 64 graphs.

| Saved-fact validation | AB `cc5adc9` → `17dd622` | BA `cc5adc9` → `17dd622` |
| --- | ---: | ---: |
| Approximate JVM heap allocations (GB) | 13.275 → 12.926 (−0.348) | 13.265 → 12.928 (−0.337) |
| Process CPU (s) | 8.302 → 8.055 (−0.247) | 8.434 → 8.256 (−0.178) |
| Elapsed (s) | 6.772 → 6.247 (−0.525) | 6.638 → 6.477 (−0.161) |
| Peak process RSS (bytes) | 796,770,304 → 793,051,136 (−3,719,168) | 795,541,504 → 798,867,456 (+3,325,952) |

Both native macOS orders validated every saved graph at 4 GiB and terminated normally. Input and artifact seals matched. Retain the repeatable validation allocation and CPU reductions and preserve the mixed peak RSS. These are component measurements. Source, original lint logs, complete corpus parity and all scoped receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-distinct-pending-targets/`.

The uninstrumented candidate then completed the predeclared cumulative AB order against main `b197eef15` on native macOS arm64. Both 4 GiB G1 forks built, saved and mapped-read all 64 graphs. Independent checks matched all 1,536 main files and 2,112 candidate files to their corresponding references and verified artifact hashes and JVM shutdown. The local projected #238 tree also merges without conflicts against both current `main` and the current #239 head, producing the exact tested candidate tree in both cases.

| Cumulative AB | Main → candidate |
| --- | ---: |
| Process CPU (s) | 315.289519 → 331.488164 (+16.198645, +5.1377%) |
| JMH elapsed (s) | 228.940 → 232.930 (+3.990) |
| Peak process RSS (bytes) | 3,614,867,456 → 2,860,335,104 (−754,532,352, −20.87%) |

Candidate process CPU exceeds the independent 5% ceiling by 0.434169 s, so the predeclared procedure stops without running the reverse order. The favorable RSS observation comes from one order and has no cumulative recovery standing. The component improvements remain retained in the isolated candidate; the cumulative gate remains open.

The same exact candidate separately completed Tika, Hive and Kotlin compiler whole-JAR construction, publication and mapped readback in correctness-only mode. All three producer-catalogue checks and all six 4 GiB normal-shutdown receipts passed. The full corpus and resource gate are distinct from these correctness checks.

## Attempt 215 — compose direct occurrence-key encoding (2026-12-05)

Candidate `fc68fbe` applies Attempt 202's retained occurrence-key encoder to the validated reader and pending-target stack `17dd622`. The source conflict was adjacent to the previous resolver extraction. The resolved diff preserves that resolver and changes only key encoding. An independent byte oracle matched all 70 old/new key vectors, including UTF-8 and multibyte ordinals. The first invocation of the oracle assumed the ambient source encoding and did not compile its Unicode vectors. The corrected invocation selected UTF-8 explicitly and reused the completed scoped measurements. Full Core and selected WebGraph suites passed 611 and 55 tests respectively without skips, both Detekt checks passed, and the complete semantic replay matched all 1,596,342 records across 64 graphs.

| Saved-fact validation | AB `17dd622` → `fc68fbe` | BA `17dd622` → `fc68fbe` |
| --- | ---: | ---: |
| Approximate heap allocation (GB) | 12.956 → 12.315 (−0.641) | 12.910 → 12.275 (−0.636) |
| Process CPU (s) | 8.521 → 8.054 (−0.468) | 8.263 → 8.244 (−0.019) |
| Elapsed (s) | 7.761 → 6.073 (−1.689) | 6.088 → 6.029 (−0.059) |
| Peak process RSS (bytes) | 807,747,584 → 802,684,928 (−5,062,656) | 829,685,760 → 820,903,936 (−8,781,824) |

All four matching macOS 4 GiB forks validated the same full sealed corpus and shut down normally. Allocation decreases recur, and neither order has an adverse resource reading in this scope. Retain the composition for cumulative validation. No acceptance conclusion follows from this component comparison. Raw receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-composed-record-key/`.

## Attempt 216 — validate common ASCII identifiers in one pass (2026-12-05)

The retained native construction profile puts 60 sampled execution stacks in identifier or text checks under row-shape validation, 29 during final validation and 31 in the producer paths. Candidate `19def08` recognizes valid printable nonblank ASCII in one pass when its byte length is within the bound. The existing Unicode and error paths handle all other inputs and preserve the original error precedence. The focused tests cover spaces, controls, an absent or oversize name, the exact multibyte limit and malformed surrogates. Core and selected WebGraph passed 612 and 55 tests without skips, including the Rust-written v4 footprint and JVM v3 equivalent. Both Detekt gates passed. An independent full-corpus replay matched the canonical output of all 1,596,342 facts across the 64 graph scopes.

| Saved-fact validation | AB `fc68fbe` → `19def08` | BA `fc68fbe` → `19def08` |
| --- | ---: | ---: |
| Approximate heap allocation (GB) | 12.272 → 12.274 | 12.310 → 12.272 |
| Process CPU (s) | 8.314 → 8.167 (−0.147) | 8.314 → 8.180 (−0.133) |
| Elapsed (s) | 6.046 → 5.922 (−0.124) | 6.210 → 5.902 (−0.308) |
| Peak process RSS (bytes) | 821,657,600 → 822,460,416 (+802,816) | 821,526,528 → 826,032,128 (+4,505,600) |

Both native macOS pairs complete the verified 64-graph saved-fact workload under matching 4 GiB G1. All input and artifact seals and normal JVM shutdown receipts match. CPU and elapsed improve in both orders. The small phase RSS increases remain recorded. Retain the measured CPU benefit for cumulative validation. Exact code and raw evidence are under `/private/tmp/graphite-macos-real64-11e/jvm-ascii-fact-identifier/`.

The same exact JVM revision passed separate whole-JAR construction, publication and mapped readback for Tika, Hive and the Kotlin compiler, with six normal-shutdown receipts at 4 GiB. The local delivery patch produces the tested tree `2fa4f3a062d015938414196c73f59289361dbe4d` from the published #238 head. Local merge-tree checks against both the pinned main and prerequisite #239 heads returned the same tree without conflicts.

The uninstrumented cumulative AB comparison against main `b197eef15` completed natively on macOS arm64 with matching 4 GiB G1 forks. Both sides built, saved and mapped-read all 64 real graphs. Their 1,536 main files and 2,112 candidate files matched the corresponding sealed reference corpora byte for byte.

| Cumulative AB | Main → candidate |
| --- | ---: |
| Process CPU (s) | 330.102878 → 329.423613 (−0.679265, −0.2058%) |
| JMH elapsed (s) | 230.112458 → 227.505514 (−2.606944) |
| Peak process RSS (bytes) | 2,992,013,312 → 2,713,862,144 (−278,151,168, −9.2965%) |

The AB order meets both resource ceilings independently and qualifies the frozen candidate for the reverse order under the predeclared protocol. Cumulative acceptance also requires the audited BA comparison. The raw receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-ascii-fact-identifier/cumulative-AB/`.

The reverse order ran the same exact revisions, inputs, build/save/mapped-readback boundary and 4 GiB G1. All 1,536 main files and 2,112 candidate files matched their sealed references again. All matching heap and shutdown receipts and the final input, harness and product artifact seals passed.

| Cumulative BA | Main → candidate |
| --- | ---: |
| Process CPU (s) | 328.664041 → 343.497717 (+14.833676, +4.5133%) |
| JMH elapsed (s) | 227.530445 → 232.112007 (+4.581562) |
| Peak process RSS (bytes) | 2,834,726,912 → 2,820,161,536 (−14,565,376, −0.5138%) |

Both orders meet the independent +5% CPU and RSS limits. The result closes the defined real64 construction resource gate for `19def08` and this workload. The elapsed effect is mixed. The candidate's native backend, CLI, frontend, Cargo, schema and IR sources match the verified `8f95403` query revision, and the candidate construction output matches the sealed candidate corpus bytes in both orders. Raw reverse-order receipts are under `/private/tmp/graphite-macos-real64-11e/jvm-ascii-fact-identifier/cumulative-BA/`. Hosted verification and the named maintainer review decisions remain open.

The host sampler observed brief Contacts and Suggestions activity during the reverse-order candidate. Both complete arms remain in the record. This comparison does not attribute the change in elapsed time or CPU to those background processes. The raw observations are preserved alongside the input and artifact seals.

## Verification 217 — qualify the resource-accepted JVM revision (2026-12-05)

The exact local delivery candidate `19def08` completed the seven-module JVM test, Detekt and Kover tasks on native macOS under the 4 GiB ceiling. The frozen source tree remained clean. The test XML records 3,982 passes, eleven skips and zero failures. The native Darwin locking test ran and passed. Six module reports have full local line coverage. WebGraph has 11,494 covered lines and 57 missed lines; both the paths and line numbers of the misses match those from Verification 199. The differential coverage audit found no uncovered line in a changed JVM production file relative to the published #238 head.

The local cumulative branch now points at the exact audited `19def08` tree. Test XML, local Kover reports and the qualification audit are under `/private/tmp/graphite-macos-real64-11e/jvm-ascii-fact-identifier/exact-local-qualification/`. The hosted and cross-platform gates remain to be run on the delivered revision.

## Verification 218 — required-data HTTP parity and native real64 (2026-12-05)

Exact `a9a95df` fixes two public discrepancies on the same two-node graph. A mapped JVM type query classifies an unsupported physical tag as unsupported when the selected occurrence needs it. An unrelated type query still succeeds. A Rust direct node GET can validate the requested extent using a structurally valid persisted index even if another record's unknown physical tag prevented a whole-file rebuild. Its temporary table does not authorize shared inventory paths, and the selected frame and required references still receive the normal checks. Before-and-after HTTP runs cover valid, absent, corrupted and unsupported cases on both engines. The final binaries agree on 200 for the unaffected node, 404 for absence, 500/422 for the two required-data failures, and no partial rows. The 500/422 mapping remains subject to the maintainer's compatibility review.

The exact seven-module JVM run passed 3,985 tests with eleven skips, all Detekt tasks and local Kover. WebGraph reports 11,502 covered and the same 57 platform misses. Rust native correctness passed 505 Cypher, 214 Explore and 386 Storage tests, with one ignored fixture and no failures. Storage and Explore passed all-target Clippy.

Both original native macOS real64 orders against main `b197eef15` passed all eight protocol controls. Independent auditing verified 9,198 fully consumed responses per order, exact 64-graph scope, typed result multiplicity and per-case nearest-rank quantiles. An earlier invocation omitted the product-identity sidecar and was rejected despite matching all query responses. Its logs are preserved. The formal run used the same binary with the identity computed by the committed-tree contract.

| Stage | AB CPU (s) | BA CPU (s) | AB peak RSS change | BA peak RSS change |
| --- | ---: | ---: | ---: | ---: |
| Load | 3.707 → 3.738 (+0.84%) | 3.645 → 3.674 (+0.81%) | +3.74% | +3.84% |
| First use | 1.271 → 1.138 (−10.49%) | 1.258 → 1.078 (−14.31%) | +2.92% | +2.36% |
| Pressure | 7.671 → 1.798 (−76.56%) | 7.671 → 1.779 (−76.81%) | +1.43% | +1.59% |

All 73 concurrent p50, 73 p95 and 73 collision verdicts pass. First-use stage elapsed passes, at 403.181 → 241.389 ms and 400.487 → 227.898 ms. Registry and pressure elapsed pass as well. Individual first use has 69 passes and four failures. The first batch starts all four failing queries together with the same absent-string predicate and different projections. Their responses took 59.409–62.373 ms on main and 165.644–176.943 ms on the candidate across the two orders. The matching case verdicts were indeterminate on `8f95403`.

A separate parent-relative diagnostic ran both orders on the same frozen candidate corpus. Against `8f95403`, the four first-use times changed from 172.845–172.885 to 159.104–159.151 ms in AB and from 164.218–164.270 to 186.580–186.629 ms in BA. This reversal does not establish a latency cost attributable to the HTTP parity change. The structural correctness fix is retained. Cumulative first-use case acceptance remains open. Raw HTTP responses, tests, corrected native comparisons and parent-relative diagnostics are under `/private/tmp/graphite-macos-real64-11e/jvm-ascii-fact-identifier/http-mapping/`.

## Attempt 217 — amortize deadline reads on proven node references (2026-12-06)

The required query pressure workload is explicit `--workload complex`. On native macOS arm64, main `b0229d259` and PR #238 `4cfa3cab7` used the same sealed corpus of 64 real graphs, four workers, 20 complete pressure requests per case and both run orders. All 480 pressure responses agreed. In AB, pressure CPU was 348.750 → 438.045 s (+25.60%), elapsed was 90.879 → 117.151 s (+26.272 s), and query-process lifetime peak RSS fell 5.95%. In BA, CPU was 352.513 → 432.720 s (+22.75%), elapsed was 93.170 → 113.612 s (+20.442 s), and lifetime peak RSS fell 5.37%. All six p50 and p95 values worsened in both orders. The samples do not meet pressure acceptance.

Separately sampled mixed-workload runs found 38 leaf samples in the monotonic clock for main and 1,794 for the PR, with 1,199 of the latter under checked node references. This is stack attribution rather than a CPU percentage. The isolated change applies the existing 1,024-fixed-step traversal cadence to ordinary deadline-only reference checks. A cancellation signal is still checked on every fixed step. Unproved data, recovery, budgeted and inherited tokens retain exact checkpoints, as does query publication. 507 Cypher library tests and Clippy passed, including the regression for a signalled cancellation and a replaced deadline on a proven node.

The isolated patched tree (parent `4cfa3cab7`, patch and executable hashes retained with the evidence) completed another AB pilot. All 240 pressure responses agreed. CPU was 343.208 → 418.875 s (+75.667 s, +22.05%) and elapsed was 89.375 → 110.262 s (+20.887 s). Peak process RSS was 21,888,385,024 → 20,857,946,112 bytes (−4.71%). Two-hop p50/p95 were 2,963.559/3,019.384 → 3,728.746/3,854.182 ms. Optional-sink p50/p95 were 5,466.405/6,336.844 → 7,011.019/7,921.271 ms. All six remain slower. Keep this isolated for composition. The main-relative comparison is not an isolated causal estimate of the change and formal measured acceptance remains open.

Raw samples, independent pilot comparison, patch, profiles and executable seals are under `/private/tmp/graphite-macos-real64-11e/pr238-complex.doTaY2/`.

## Attempt 218 — reuse bounded polling at the other checked traversal reads (2026-12-06)

The original mixed-pressure stack sample also attributes monotonic-clock calls to checked candidate headers, required record offsets and adjacency slice access. This isolated change extends Attempt 217's fixed-work cadence to those accessors. It still checks their physical bounds and preserves exact checks on failure or recovery. Query completion still checks the full deadline. 507 Cypher library tests and all-target Clippy passed, including cancellation within the warm cadence.

A native BA pilot against exact `b0229d259` used the same 64 sealed persisted graphs and four workers. All 240 pressure responses matched, 20 per case per arm. CPU was 350.036 → 396.376 s (+46.340 s, +13.24%) and elapsed was 91.705 → 103.426 s (+11.721 s). Kernel query-lifetime RSS was 20,303,364,096 → 20,349,190,144 bytes (+0.23%). The CPU limit remains unmet.

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,413.604 → 1,635.026 | 1,485.609 → 1,672.059 |
| Global target support | 1,717.586 → 1,894.690 | 1,791.932 → 1,948.321 |
| Two-hop dataflow | 2,983.055 → 3,528.862 | 3,084.147 → 3,571.693 |
| Dataflow degree histogram | 3,643.825 → 4,064.341 | 3,888.993 → 4,319.306 |
| Dataflow optional sinks | 5,789.382 → 6,702.483 | 6,221.643 → 7,278.304 |
| Dependency co-use | 2,179.616 → 2,253.310 | 2,393.691 → 2,323.875 |

Keep the change isolated for further attribution. The separately measured AB and BA candidates do not establish a parent-relative speedup, and none of these pilots is formal acceptance. The exact patch, binary hash, samples and profile files are under `/private/tmp/graphite-macos-real64-11e/pr238-complex.doTaY2/`.

## Attempt 219 — share the fixed-read deadline counter inside the request (2026-12-06)

The Attempt 218 pressure sample no longer showed clock reads among the leading leaf costs. It recorded 272 leaf samples in thread-local lookup. Replace the per-thread state on the fixed-read path with a relaxed per-request counter. This counter does not charge work. Explicit cancellation, inherited or metered tokens, cold recovery, terminal data errors and final result publication retain their respective control checks.

On native macOS arm64, an AB pilot matched `b0229d259` against the isolated change on `a792f791e` using the same sealed real64 data, four workers and 20 samples per case and arm. All 240 complete pressure responses matched. All 507 Cypher library tests and Clippy passed. First-use CPU was 16.915 → 18.741 s (+1.826 s, +10.79%). Pressure CPU was 351.130 → 385.400 s (+34.270 s, +9.76%), pressure elapsed was 92.380 → 101.591 s (+9.211 s) and query-process lifetime peak RSS was 20,649,066,496 → 20,578,811,904 bytes (−0.34%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,426.626 → 1,590.457 | 1,517.402 → 1,682.217 |
| Global target support | 1,707.066 → 1,843.000 | 1,781.738 → 1,902.334 |
| Two-hop dataflow | 2,984.912 → 3,392.594 | 3,046.700 → 3,480.729 |
| Dataflow degree histogram | 3,600.970 → 3,993.689 | 4,195.987 → 4,393.425 |
| Dataflow optional sinks | 5,929.001 → 6,514.536 | 6,322.325 → 7,033.670 |
| Dependency co-use | 2,142.519 → 2,187.876 | 2,386.490 → 2,383.520 |

Keep this candidate local. Its baseline-relative pressure CPU gap is smaller than Attempt 218's BA gap. A distinct run order and baseline pair limit attribution to this increment. The candidate still exceeds the CPU limit and worsens every p50 and five p95 values. Raw evidence and the frozen binary are in `request-poll-ab/` and `request-poll-graphite` beside the Attempt 218 artifacts.

## Attempt 220 — reuse endpoint validation within a matcher adjacency loop (2026-12-06)

The pressure profile showed `reference_kind` in general relationship matching. This attempt on `ce6b4417c` reused the first successful origin check for the rest of that immutable adjacency loop and passed the validated target kind into fixed-hop label matching. The first qualifying edge still checked the origin before its destination, and every destination still underwent validation. Metered and inherited tokens retained the original origin checks. All 507 Cypher library tests passed, including the malformed-intermediate test with a deadline. Clippy passed.

Against `b0229d259`, the native BA pilot used the same sealed real64 data and four workers. All 240 complete pressure responses matched. First-use CPU was 16.842 → 19.669 s (+2.827 s, +16.79%). Pressure CPU was 341.913 → 388.687 s (+46.774 s, +13.68%), pressure elapsed was 88.865 → 100.744 s (+11.879 s) and query-process lifetime peak RSS was 21,733,605,376 → 19,767,443,456 bytes (−9.05%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,399.949 → 1,618.721 | 1,445.002 → 1,704.598 |
| Global target support | 1,654.602 → 1,831.427 | 1,748.962 → 1,936.274 |
| Two-hop dataflow | 2,960.946 → 3,404.535 | 2,995.877 → 3,613.069 |
| Dataflow degree histogram | 3,528.305 → 4,080.561 | 3,809.228 → 4,276.391 |
| Dataflow optional sinks | 5,621.244 → 6,489.089 | 6,115.355 → 6,933.617 |
| Dependency co-use | 2,051.203 → 2,165.014 | 2,134.683 → 2,347.028 |

Revert the experiment code. This pair leaves a larger baseline-relative CPU gap than the previous candidate, and every p50 and p95 remains slower. The run order differs from Attempt 219, so the comparison has no isolated parent-relative verdict. Preserve the patch and data in `matcher-endpoint.patch` and `matcher-endpoint-ba/` beside the previous artifacts.

## Attempt 221 — reuse validated dense owner slots for checked traversal reads (2026-12-06)

The post-clock profile still showed checked endpoint lookups and offset resolution. This attempt on `a6d351d32` used the retained physical kind only for the exact dense owner slot in the captured generation and only when the required framing or semantic proof had completed. Alias slots, missing records and unproved owners still used the ordinary checked path. All 507 Cypher library tests and 391 storage library tests passed. The storage suite also lists one ignored isolated subprocess test, which printed a separate passing result when invoked by its parent. Clippy passed for both packages.

Against `b0229d259`, the native AB pilot used the same sealed real64 data and four workers. All 240 complete pressure responses matched. First-use CPU was 17.852 → 18.287 s (+0.435 s, +2.44%). Pressure CPU was 347.746 → 388.696 s (+40.950 s, +11.78%), pressure elapsed was 90.652 → 102.595 s (+11.943 s), and query-process lifetime peak RSS was 20,315,979,776 → 20,712,390,656 bytes (+1.95%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,413.738 → 1,567.508 | 1,466.301 → 1,748.066 |
| Global target support | 1,692.925 → 1,830.409 | 1,771.174 → 2,061.882 |
| Two-hop dataflow | 2,968.195 → 3,415.020 | 3,017.448 → 3,680.806 |
| Dataflow degree histogram | 3,605.834 → 4,141.276 | 3,795.836 → 4,497.538 |
| Dataflow optional sinks | 5,706.521 → 6,419.489 | 6,348.185 → 7,155.600 |
| Dependency co-use | 2,113.665 → 2,258.156 | 2,280.964 → 2,332.402 |

Preserve the experiment patch and data in `dense-proof.patch` and `dense-proof-ab/`. The first-use comparison improved, with an absolute candidate reduction of 0.454 s across separate AB pairs. The paired baseline varied by 0.937 s between those pairs, so this does not isolate a repeatable first-use benefit. Under pressure, the absolute and baseline-relative CPU gaps increased and every p50 and p95 still regressed. Revert the production change from the cumulative candidate pending direct evidence of a benefit. The lowest observed pressure CPU gap remains +9.76% from Attempt 219, outside the +5% gate, with five p95 regressions. Full 100-sample acceptance runs remain unstarted.

### Case-specific attribution before Attempt 222

The native AB diagnostic compared exact main `b0229d259` with the frozen Attempt 219 executable (`ce6b4417c`). A temporary controller built from main kept the same six `complex` queries, complete response oracle, sealed 64-graph scope and four clients. It changed scheduling only by running 20 requests for one case before starting the next case. Process CPU brackets included all server threads. `/usr/bin/sample` captured separate seven-second stacks for two-hop, degree histogram and optional sinks. All 240 complete pressure responses matched. Diagnostic stack sampling and homogeneous scheduling make these numbers unsuitable for acceptance.

| Case | Main CPU (s) | Candidate CPU (s) | Increase (s) |
| --- | ---: | ---: | ---: |
| Optional sinks | 111.708 | 123.628 | 11.920 |
| Degree histogram | 68.411 | 78.699 | 10.288 |
| Two-hop dataflow | 58.475 | 67.670 | 9.195 |
| Caller dependency roll-up | 27.551 | 30.994 | 3.443 |
| Global target support | 34.075 | 37.159 | 3.084 |
| Dependency co-use | 46.348 | 48.868 | 2.520 |

The first three cases account for about 78% of the diagnostic pressure CPU gap. For two-hop, all 426 sampled stacks containing `checked_endpoint_kind` also contained `Matcher::edge_ok`; its aggregation consumer had fewer sampled stacks than main (1,814 → 1,624). For optional sinks, 391 sampled stacks included `check_value_nodes`; `CompactGroups::count` computes `a.graphId` through the generic evaluator. The bound variable check and the identity property getter both verify the same reference. The three traces have only 6, 8 and 3 clock leaf occurrences in candidate, respectively. The stack counts overlap and indicate execution location, not independent durations. Exact harness, stack parser and reports are in `case-attribution-v2.patch`, `analyze-complex-stacks.py` and `case-attribution-ab-v2/` under the Attempt 221 artifact directory.

## Attempt 222 — reuse registered dense outgoing endpoint proof in fixed-hop matches (2026-12-06)

This experiment on `9d3bcaa6d` carries the existing complete dense registration result on the owner that pins that graph. Only fixed outgoing loops from present origins use it. The retained proof covers forward adjacency ranges, destinations and the frame of every present owner. Other adjacency reads use their original checks. Every edge still ticks and every eligible edge still checks signalled cancellation. Child and work-budget tokens preserve the checked path. All 507 Cypher tests passed, including raised coverage for a misbound generation and an invalid inverse row. All-target Cypher Clippy passed.

The exact trusted controller (SHA-256 `7bbe80b3…`) ran the native mixed `complex` BA pilot against `b0229d259`, with the same sealed real64 data, four clients and 20 complete samples per case and arm. All 240 pressure responses matched. First-use CPU was 17.026 → 18.481 s (+1.455 s, +8.55%). Pressure CPU was 344.523 → 371.931 s (+27.408 s, +7.96%), elapsed was 89.463 → 96.690 s (+7.227 s), and query-process lifetime peak RSS was 21,747,941,376 → 21,670,871,040 bytes (−0.35%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,392.592 → 1,584.099 | 1,457.193 → 1,631.935 |
| Global target support | 1,672.142 → 1,814.568 | 1,748.648 → 1,865.622 |
| Two-hop dataflow | 2,963.637 → 3,152.127 | 3,001.150 → 3,173.146 |
| Dataflow degree histogram | 3,569.161 → 3,846.839 | 3,825.244 → 4,158.139 |
| Dataflow optional sinks | 5,574.575 → 6,100.158 | 6,231.860 → 6,727.627 |
| Dependency co-use | 2,129.218 → 2,187.388 | 2,321.154 → 2,266.265 |

Keep the scoped change for composition. Against the previous candidate from a separate AB pilot, raw candidate CPU fell 13.468 s and two-hop and optional sinks p95 fell 307.583 and 306.043 ms respectively. Baselines and run order differ, so report these as cross-run observations alongside the matched BA gaps. Acceptance remains open. Raw evidence and the exact source patch are in `registered-edge-proof-ba/` and `registered-edge-proof.patch` beside the earlier runs.

## Attempt 223 — resolve a bound graph identity with one reference check (2026-12-06)

Optional sinks and degree histogram profiles showed the evaluator checking a native bound node before the graph identity getter checked it again. The isolated code on `57f56eef0` let the ordinary native cross-graph evaluator use a single fallible check for a direct variable or parameter's `graphId`. Single-source, mutable property-graph and metered contexts retained their path. All 508 Cypher library tests and Clippy passed. The added case verifies values, missing records and invalid sources.

The native AB mixed pilot against `b0229d259` used the same sealed real64 data, four clients and 20 requests per case and arm, with all 240 pressure responses matching. First-use CPU was 17.099 → 18.541 s (+1.441 s, +8.43%). Pressure CPU was 342.454 → 380.223 s (+37.769 s, +11.03%), elapsed was 89.137 → 99.306 s (+10.169 s), and query-process lifetime peak RSS was 21,558,312,960 → 21,577,580,544 bytes (+0.09%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,381.252 → 1,573.369 | 1,474.062 → 1,638.035 |
| Global target support | 1,658.171 → 1,830.888 | 1,736.698 → 1,990.217 |
| Two-hop dataflow | 2,971.188 → 3,364.144 | 3,037.346 → 3,462.067 |
| Dataflow degree histogram | 3,541.674 → 3,890.299 | 3,851.221 → 4,182.694 |
| Dataflow optional sinks | 5,568.441 → 6,306.339 | 5,994.766 → 6,701.490 |
| Dependency co-use | 2,094.755 → 2,201.296 | 2,259.956 → 2,378.735 |

Revert the production change. The separate run did not verify a gain: the matched pressure CPU gap grew and the optional-sinks p95 gap grew even though its raw candidate p95 moved down 26.137 ms. Both p50 and p95 still regress across all six. Raw evidence and the exact patch are in `bound-graph-id-ab/` and `bound-graph-id.patch` beside the previous artifacts.

### Case-specific attribution after outgoing proof reuse

The BA diagnostic replayed all six homogeneous real64 case blocks with separate stacks for each case on main `b0229d259` and retained `57f56eef0`. All 240 responses matched. Sampling or host variation inflated the observed phase timings compared with the trusted mixed pilots. Use this run for stack placement only. In candidate two-hop, there were zero endpoint-kind stacks in edge matching after the registered proof change, down from 426 stacks in the earlier case sample. Remaining two-hop accesses included 172 candidate-kind and 115 checked-neighbor stacks. In candidate caller roll-up, target support and co-use, checked endpoint appeared in 738, 725 and 559 stacks, respectively, with partition rows and the evaluator as ancestors. Optional and degree still included 266 and 203 endpoint-kind stacks. Co-use clock activity remained comparable with baseline (230 → 224 sampled stacks), mostly under the existing compact UNWIND loop. Full stacks are in `case-attribution-all-ba/` and the extraction is in `case-attribution-all-stack-summary.txt`.

## Attempt 224 — reuse complete dense framing for ordinary point reads (2026-12-06)

On `0f6c8a3ca`, mark the existing complete dense framing scan only after its final checkpoint. A present owner in that captured layout then supplies its proved kind directly. Ordinary deadline accessors use this for candidate and bound node kinds and for the positive framing part of selected column offsets. Aliases, absent slots, unproved graphs, metered and inherited controls and value validation stay on their checked paths. This reuses the framing scan even when a later independent CSR check declines. Tests exercise incomplete publication, positive and missing owners and generation remapping. The first parallel suite hit an existing timestamp-based adjacency fixture collision. The full serial retry passed 507 Cypher and 391 Storage tests plus the isolated storage subprocess. Both all-target Clippy checks passed.

The trusted native AB mixed pilot against `b0229d259` used the same sealed real64 data, four clients and 20 requests per case and arm. All 240 pressure responses matched. First-use CPU was 17.132 → 17.846 s (+0.714 s, +4.17%). Pressure CPU was 343.931 → 364.848 s (+20.917 s, +6.08%), elapsed was 89.462 → 94.638 s (+5.175 s), and query-process lifetime peak RSS was 20,760,821,760 → 21,707,390,976 bytes (+4.56%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,397.669 → 1,518.129 | 1,460.391 → 1,585.692 |
| Global target support | 1,678.280 → 1,765.882 | 1,718.342 → 1,825.997 |
| Two-hop dataflow | 2,975.349 → 3,159.565 | 2,997.040 → 3,202.381 |
| Dataflow degree histogram | 3,582.445 → 3,849.286 | 3,719.420 → 4,056.026 |
| Dataflow optional sinks | 5,570.439 → 6,003.320 | 5,880.362 → 6,357.619 |
| Dependency co-use | 2,081.119 → 2,102.941 | 2,199.494 → 2,411.897 |

Keep the candidate. Its baseline-relative pressure CPU gap is 6.491 s smaller than Attempt 222's separate BA pair. The first-use CPU cap is met in this pilot. Pressure still needs another 3.721 s reduction and all six p95 values are above their matched main observations. Exact patch and report are in `registered-point-proof.patch` and `registered-point-proof-ab/`.

## Attempt 225 — count a proved optional forward row without intermediate bindings (2026-12-06)

The real64 oracle has 5,051,914 optional seeds, of which 2,077,094 are sinks, and 2,974,820 qualifying physical edges. The incremental candidate on `2e6883fb5` uses the existing compact optional plan and exact registered forward proof to count one qualifying CSR row per seed. It retains physical edge multiplicity, per-edge cancellation, the existing group update, zero degrees, and source provenance. Only cross-graph seeds with canonical provenance use the shortcut. All declines retain the matcher path. The existing compact correctness test now uses an actual dense registration and verifies the branch with duplicate edges, a nonmatching label, sinks and a noncanonical seed. All 507 Cypher tests and all-target Clippy passed.

The trusted native BA mixed pilot against `b0229d259` used the same sealed real64 data, four clients and 20 requests per case and arm. All 240 pressure responses matched. First-use CPU was 17.039 → 17.487 s (+0.449 s, +2.63%). Pressure CPU was 340.329 → 346.113 s (+5.785 s, +1.70%), elapsed was 88.494 → 89.521 s (+1.027 s) and query-process lifetime peak RSS was 22,946,807,808 → 21,218,787,328 bytes (−7.53%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,396.452 → 1,642.010 | 1,452.758 → 1,913.667 |
| Global target support | 1,653.642 → 1,869.307 | 1,708.449 → 2,370.706 |
| Two-hop dataflow | 2,963.881 → 3,297.287 | 2,987.524 → 3,418.007 |
| Dataflow degree histogram | 3,508.763 → 3,805.794 | 3,815.820 → 4,187.770 |
| Dataflow optional sinks | 5,464.869 → 4,261.702 | 5,841.144 → 5,328.961 |
| Dependency co-use | 2,081.546 → 2,226.847 | 2,170.900 → 2,447.654 |

Keep the candidate. The optional case improves by 1,203.167 ms at p50 and 512.182 ms at p95 in the matched pair. Both CPU shifts and query lifetime peak RSS meet the resource limits in this pilot. The other five p50 and p95 comparisons still regress. Faster completion of one case can alter overlap within the closed-loop mixed stage, so retain the complete sample set and continue comparing each case to its matching baseline. Exact patch and report are in `optional-forward-fold.patch` and `optional-forward-fold-ba/`.

## Attempt 226 — feed the existing dataflow aggregates from proved forward rows (2026-12-06)

The real64 oracle contains 4,489,362 two-hop paths and 2,974,820 positive-degree source rows per request. The candidate on `79b5e4ab0` visits the exact native CallSite postings and their forward CSR rows only when every participating source has a same-generation dense proof and the existing DegreeGroups or TwoHopGroups plan has already admitted the shape. It counts each physical edge, maintains the matcher trail's equality rule for a repeated self-loop, and retains the existing finish, graph identity, provenance and per-node/edge control semantics. Missing proof, other lifecycles and metered requests keep the original matcher. A persisted fixture compares duplicate edges, two distinct self-loop kinds, the same external graph ID on two sources and a zero-degree start with the matcher. All 508 Cypher tests and all-target Clippy passed.

The trusted native AB mixed pilot against `b0229d259` used 64 sealed real graphs, four clients and 20 requests per case and arm. All 240 pressure responses matched. First-use CPU was 17.320 → 12.629 s (−4.691 s, −27.08%). Pressure CPU was 344.699 → 245.256 s (−99.443 s, −28.85%), elapsed was 89.710 → 64.685 s (−25.024 s) and query-process lifetime peak RSS was 21,461,188,608 → 20,442,546,176 bytes (−4.75%). System counters showed no swapouts or pageouts during the observed portion of the run. The three relationship cases now improve their pressure p50 and p95 in this pair.

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,407.195 → 1,559.862 | 1,449.434 → 1,639.701 |
| Global target support | 1,674.927 → 1,865.546 | 1,715.697 → 1,958.110 |
| Two-hop dataflow | 2,964.475 → 356.829 | 3,027.848 → 391.906 |
| Dataflow degree histogram | 3,601.236 → 2,053.594 | 3,733.037 → 2,511.303 |
| Dataflow optional sinks | 5,597.441 → 4,219.997 | 5,775.984 → 4,773.413 |
| Dependency co-use | 2,114.492 → 2,233.204 | 2,302.088 → 2,485.427 |

Keep the change. Caller roll-up, target support and co-use still miss both matched percentile gates. Exact patch and report are in `matched-dataflow-fold.patch` and `matched-dataflow-fold-ab/`.

## Attempt 227 — admit complete framing once per raw column grouping scan (2026-12-06)

The retained query traces placed checked offset work within the raw single- and pair-column grouping loops. This experiment on `8b718c380` reads the whole-domain framing evidence once before each loop. Only exact registered postings can use direct offsets. The loop keeps periodic deadline checks, tests signalled cancellation at each read and runs the original selected string checks. Missing or unproved records and inherited or metered controls use the ordinary offset path. The existing partition fixture exercises the proved scan and budget and cancellation fallbacks. All 508 Cypher and 391 Storage library tests passed, including the separately executed storage subprocess. Both all-target Clippy checks passed.

The trusted native BA mixed pilot against `b0229d259` used 64 sealed real graphs, four clients and 20 requests per case and arm. All 240 pressure responses matched. First-use CPU was 17.101 → 12.206 s (−4.894 s, −28.62%). Pressure CPU was 347.159 → 239.078 s (−108.081 s, −31.13%), elapsed was 90.512 → 63.041 s (−27.471 s) and query-process lifetime peak RSS was 22,130,294,784 → 20,626,604,032 bytes (−6.79%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,409.094 → 1,536.431 | 1,521.141 → 1,632.601 |
| Global target support | 1,671.552 → 1,798.809 | 1,766.949 → 1,994.174 |
| Two-hop dataflow | 2,950.556 → 347.555 | 2,980.032 → 353.808 |
| Dataflow degree histogram | 3,628.984 → 2,029.882 | 3,903.713 → 2,194.012 |
| Dataflow optional sinks | 5,840.322 → 4,127.611 | 6,006.118 → 4,487.481 |
| Dependency co-use | 2,125.323 → 2,185.763 | 2,192.480 → 2,280.781 |

Keep the change. Candidate CPU and the p50 values of all three affected cases fell compared with the prior candidate from a separate AB panel. Both matched percentile gates remain open for those three cases. Exact patch and report are in `column-forward-proof.patch` and `column-forward-proof-ba/`.

## Attempt 228 — reuse the CallSite frame instead of decoding its scalar layout twice (2026-12-06)

The candidate profile showed the old full CallSite scalar parser under the new required node-reference check. This change on `a8552feec` only read raw scalar offsets after the existing reference check had established the entire CallSite frame. Other node kinds retained their getters, and the selected string ID still underwent bounds validation. Tests compared the raw and checked scalar readers across legacy versions and counts, and directly exercised a bad selected string on a bound CallSite. All 508 Cypher and 391 Storage tests passed, including the isolated storage subprocess. Both Clippy checks passed.

The trusted native AB mixed pilot against `b0229d259` used the same sealed 64 graphs, four clients and 20 requests per case and arm. All 240 pressure responses matched. First-use CPU was 17.236 → 12.243 s (−4.993 s, −28.97%). Pressure CPU was 340.399 → 240.646 s (−99.753 s, −29.30%), elapsed was 87.857 → 63.290 s (−24.567 s), and query-process lifetime peak RSS was 21,308,555,264 → 20,284,604,416 bytes (−4.81%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,398.211 → 1,539.578 | 1,425.258 → 1,647.827 |
| Global target support | 1,658.591 → 1,807.329 | 1,714.661 → 1,912.815 |
| Two-hop dataflow | 2,957.995 → 352.978 | 2,978.003 → 358.641 |
| Dataflow degree histogram | 3,513.474 → 2,051.277 | 3,761.803 → 2,291.800 |
| Dataflow optional sinks | 5,442.810 → 4,257.750 | 5,710.456 → 4,577.559 |
| Dependency co-use | 2,086.725 → 2,175.682 | 2,163.460 → 2,296.243 |

Revert the production change. The candidate's target support p95 fell by 81.359 ms across separate BA and AB samples, but its matched deficit still exceeds 198 ms, with the overall paired pressure CPU improvement weakening and both other pending p95 deficits widening. This pair does not establish an isolated gain. Exact patch and results are in `scalar-frame-reuse.patch` and `scalar-frame-reuse-ab/`.

### Mixed request-phase attribution for the remaining column aggregates

The diagnostic-only AB run instrumented both exact execution paths, main `b0229d259` and retained `a8552feec`. It used the trusted mixed `complex` controller with the same 64 graphs and four workers. Every one of the 240 pressure responses matched. The 120 matched request execution intervals total 347.471/239.757 s of owner-thread CPU, within 0.079/0.076 s of the whole server pressure CPU. The added timing probes are confined to private binaries.

| Case | Execute CPU median (ms) | Partition row CPU median (ms) | Pair scan CPU median (ms) |
| --- | ---: | ---: | ---: |
| Caller dependency roll-up | 1,396.041 → 1,510.145 | 308.927 → 325.106 | 158.545 → 169.786 |
| Global target support | 1,618.622 → 1,774.057 | 312.674 → 326.879 | 161.930 → 171.390 |
| Dependency co-use | 2,082.591 → 2,159.846 | 313.186 → 322.056 | 160.861 → 167.199 |

For the requests at the 95th percentile of execute wall time, dispatch and setup remained below 0.02 ms and response building remained below 0.33 ms in all three cases. The pair phase is included in partition row time. The residual is predominantly in execution after producing the weighted rows, where direct projections still check the same bound node during expression resolution and again in each native property getter. Raw logs are in `request-phase-ab/` and the computed per-request phase summary is `request-phase-summary.txt`.

## Attempt 229 — hand the checked node kind to its bound property read (2026-12-06)

The candidate on `e5a4d9df8` evaluates a direct bound property using the same reference proof as reading the bound node itself. Its native property getter receives that proved kind and still performs selected-field and downstream value checks. Other contexts, including the mutable property graph and metered or inherited cancellation, use ordinary access and validation. The focused checks cover a missing property beside a damaged unselected value and a bound CallSite whose selected string is invalid. All 508 Cypher tests and all-target Clippy passed.

The trusted native mixed BA pilot against `b0229d259` used the sealed real64 data, four clients and 20 requests per case and arm. All 240 pressure responses matched. First-use CPU was 17.359 → 12.105 s (−5.253 s, −30.26%). Pressure CPU was 341.523 → 232.818 s (−108.705 s, −31.83%), elapsed was 88.660 → 61.209 s (−27.450 s) and query-process lifetime peak RSS was 21,919,039,488 → 20,833,730,560 bytes (−4.95%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,391.439 → 1,468.208 | 1,455.990 → 1,513.673 |
| Global target support | 1,655.914 → 1,737.765 | 1,730.978 → 1,797.658 |
| Two-hop dataflow | 2,971.702 → 356.636 | 2,985.120 → 372.462 |
| Dataflow degree histogram | 3,518.387 → 1,998.235 | 3,759.684 → 2,063.664 |
| Dataflow optional sinks | 5,532.537 → 4,102.180 | 5,723.822 → 4,264.800 |
| Dependency co-use | 2,103.487 → 2,146.256 | 2,188.231 → 2,213.910 |

Keep the change. The three remaining p95 deficits are 57.683, 66.680 and 25.680 ms. Both p50 and p95 of those cases still exceed their matched baseline. Exact patch and report are in `bound-frame-property.patch` and `bound-frame-property-ba/`.

## Attempt 230 — retain the checked CallSite class-pair counts for a graph generation (2026-12-06)

The request-phase probe measured roughly 170 ms in the same CallSite caller-class and callee-class scan for all three remaining queries. On `28959acaa`, the existing registration owner can retain one ordered class-pair table after the exact native column scan completes all framing, string and cancellation checks. The slot belongs to the exact loaded graph and is capped at 32,768 pairs. A cold request still scans and validates the records. A warm request reuses the ordered weights and representative nodes while all downstream query processing continues. An oversized table, absence of proof and inherited or metered controls keep the original scan. Simultaneous cold requests can build independently, with only a complete success offered to the slot. The persisted test compares cold, warm and ordinary output for distinct reversed pairs and checks that a late invalid selected string cannot publish a table. All 508 Cypher tests and all-target Clippy passed.

The trusted native mixed `complex` pilots compared the same frozen product with `b0229d259` in both orders, using the sealed 64-graph data set. All 480 complete pressure responses matched. Each arm ran four workers and 20 requests per case.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load-ready CPU, s | 3.626 → 3.495 (−3.60%) | 3.651 → 3.472 (−4.90%) |
| Load-only peak process RSS | +3.04% | +3.69% |
| First-use CPU, s | 17.189 → 12.035 (−29.98%) | 17.249 → 12.118 (−29.75%) |
| Pressure CPU, s | 346.596 → 228.120 (−34.18%) | 344.243 → 228.404 (−33.65%) |
| Query-process lifetime peak RSS | +0.38% | −0.11% |

| Pressure case | AB p50 / p95 (ms) | BA p50 / p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,401.831 → 1,343.849 / 1,442.628 → 1,381.970 | 1,387.726 → 1,333.004 / 1,450.906 → 1,391.528 |
| Global target support | 1,682.665 → 1,601.901 / 1,758.640 → 1,682.087 | 1,676.225 → 1,591.881 / 1,760.989 → 1,638.295 |
| Two-hop dataflow | 2,976.300 → 341.563 / 2,991.151 → 352.261 | 2,961.601 → 343.887 / 2,987.501 → 354.939 |
| Dataflow degree histogram | 3,628.762 → 2,068.189 / 3,721.527 → 2,221.964 | 3,544.107 → 2,065.745 / 3,697.614 → 2,138.251 |
| Dataflow optional sinks | 5,631.349 → 4,196.349 / 5,883.553 → 4,433.798 | 5,588.441 → 4,200.667 / 5,975.991 → 4,351.883 |
| Dependency co-use | 2,142.350 → 2,062.530 / 2,285.807 → 2,154.793 | 2,144.632 → 2,043.255 / 2,241.485 → 2,173.904 |

Keep the change. Both pilots meet the percentile and resource gates. The trusted controller proceeds to the two 100-request-per-case mixed runs using the same binary SHA-256 `43e89299df50b36df30bc46bde120c20dd76fe866d1d3894e0b62f1b116b141d`. The pilot reports and production patch are in `retained-class-pairs-ab/`, `retained-class-pairs-ba/` and `retained-class-pairs.patch` under the unchanged artifact directory.

### Sustained mixed acceptance for Attempt 230

The AB measure run used the same saved corpus, binaries, four workers and 100 pressure requests per case and arm. All 1,200 complete pressure responses matched. Loading CPU and peak RSS were −2.07% and +3.39%. First-use CPU was 17.676 → 11.778 s (−33.37%). Pressure CPU was 1,824.449 → 1,277.007 s (−30.01%), and query-process lifetime peak RSS was 21,743,861,760 → 22,122,889,216 bytes (+1.74%). The AB latency gate did not pass, despite both shorter pilots passing.

| Pressure case | AB p50 (ms) | AB p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,434.889 → 1,567.426 | 1,756.170 → 1,978.631 |
| Global target support | 1,711.444 → 2,561.151 | 1,833.208 → 3,058.309 |
| Two-hop dataflow | 2,988.540 → 340.953 | 3,031.982 → 359.507 |
| Dataflow degree histogram | 4,171.537 → 2,859.471 | 5,640.749 → 3,304.115 |
| Dataflow optional sinks | 7,278.958 → 6,280.511 | 9,601.206 → 6,944.189 |
| Dependency co-use | 2,154.396 → 2,306.373 | 2,769.941 → 2,545.908 |

The candidate's global-support median over successive ten-request cohorts rose from about 1,565 ms to over 2,600 ms, while AB baseline global support stayed between about 1,679 and 1,747 ms. Two-hop remained stable in both arms. Optional and degree also became slower late in both arms. The candidate's actual target-support p95 request overlapped more optional work than the baseline p95 request, while some equally overlapping early candidate calls retained early latency. Overlap by itself does not establish the cause of the late change. Preserve the raw run in `acceptance-complex-ab/` and the system observation log `formal-complex-host-memory.log`.

The BA measure repeated the candidate's late drift before starting its fresh main process. All 1,200 complete pressure responses matched. Loading CPU and peak RSS were −4.74% and +4.04%. First-use CPU was 17.617 → 11.976 s (−32.02%). Pressure CPU was 1,822.695 → 1,260.287 s (−30.86%), and query-process lifetime peak RSS was 22,483,222,528 → 22,808,936,448 bytes (+1.45%).

| Pressure case | BA p50 (ms) | BA p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,439.684 → 1,507.931 | 1,694.041 → 1,868.624 |
| Global target support | 1,708.263 → 2,248.434 | 1,804.926 → 2,934.440 |
| Two-hop dataflow | 3,002.432 → 343.163 | 3,066.065 → 366.637 |
| Dataflow degree histogram | 4,262.002 → 2,611.938 | 4,820.632 → 3,298.571 |
| Dataflow optional sinks | 7,474.344 → 5,646.573 | 8,270.745 → 6,809.587 |
| Dependency co-use | 2,167.693 → 2,236.522 | 2,464.923 → 2,607.023 |

The native 100-sample acceptance remains open in both orders. Do not use the 20-sample panels as evidence of sustained latency recovery. Retain the validated resource gains. BA raw evidence is in `acceptance-complex-ba/`, and machine-readable gate decisions for both are in `acceptance-complex-gates.txt`.

### Attributing the sustained latency increase

An isolated instrumented build of the exact Attempt 230 production source used the same `complex` catalog, four workers and 64 real graphs. The diagnostic driver sampled 40 mixed pressure requests per case, all of which passed the typed result checks. Request-thread execution accounted for 492.990 s of the server's 493.171 s pressure CPU. The trace kept the first and last ten completed requests of each case, before ranking any results. For target support, the execution median grew from 1,590.4 to 2,473.6 ms, and first `WITH` wall time grew from 676.7 to 1,494.2 ms. `WITH` CPU grew from 671.5 to 846.2 ms, while final `RETURN` wall time changed from 610.3 to 622.3 ms. The difference between wall and owner CPU grew within the `WITH` stage. The data localizes the observed delay while leaving OS scheduling and other stall mechanisms unresolved. Co-use's first `WITH` remained similar (504.8 → 536.7 ms wall), while its compact `UNWIND` grew from 1,337.7 to 1,544.2 ms wall. Raw timings and the exact diagnostic binaries and patches are under `sustained-late-phase/` and `late-phase-*.patch` beside the acceptance artifacts.

## Attempt 231 — build the first class-pair WITH results from the checked counts (2026-12-06)

The candidate on `12086aa82` uses the existing partition planner and verified class-pair counts to produce the initial `WITH` output for count and distinct-collect shapes. It groups by actual dictionary text and preserves encounter order, column names and provenance. Duplicate external graph IDs, immediate ordering and paging, other projection shapes and unproved or metered access stay on the existing evaluator. Reusing each source's output layout and per-request shared text values avoids intermediate weighted node rows and duplicate string allocations. Existing later aggregation, ordering, limits and typed publication run as before. The persisted cross-graph test compares both shapes with the old path, including nonempty co-use lists and a following ORDER BY fallback. All 508 Cypher tests and all-target Clippy passed.

The trusted native AB mixed pilot against `b0229d259` used the sealed real64 corpus and four clients. All 240 pressure responses matched. Load-ready CPU and peak process RSS changed by −2.75% and +2.88%. First-use CPU was 17.576 → 10.145 s (−42.28%). Pressure CPU was 342.255 → 184.825 s (−46.00%) and query-process lifetime RSS was 22,082,420,736 → 21,313,798,144 bytes (−3.48%).

| Pressure case | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,396.106 → 666.457 | 1,457.228 → 686.138 |
| Global target support | 1,675.394 → 912.939 | 1,718.153 → 936.066 |
| Two-hop dataflow | 2,959.520 → 383.357 | 2,988.671 → 394.220 |
| Dataflow degree histogram | 3,569.629 → 1,984.285 | 3,824.818 → 2,098.277 |
| Dataflow optional sinks | 5,528.612 → 4,031.452 | 5,861.395 → 4,268.881 |
| Dependency co-use | 2,081.044 → 1,423.676 | 2,162.232 → 1,456.150 |

Keep the change. The pilot meets every gate, and the prior candidate showed why short repeats cannot establish sustained acceptance. Run both 100-request-per-case orders with the same binary SHA-256 `ec7816d31325cccdfdf7126c6dc8d821fe04621d210385ac55da2d5054299227` and unchanged gates. The exact patch and pilot are in `direct-class-with.patch` and `direct-class-with-ab/` beside the previous runs.
### Sustained mixed acceptance for Attempt 231

The native Apple Silicon A/B and B/A runs compared main
`b0229d25929250ece2868c75487c6f1a41b629ea` with the production changes at
`b7498d4116c483a7c56d598f5b993b80163940b6`. Both used the same sealed persisted
corpus of 16 graphs each from Tika, Hive, the Kotlin compiler and Android
(manifest SHA-256 `fa4fb2c1f0f1e70b5139ef73d2f7f0b3cdb6c58763bd7d06b83c6f5a0608982e`)
and the same trusted main controller
(SHA-256 `7bbe80b3194d2dd22a13c3d52aa115d81d22afee603acc8a040e2a540cd6edb2`).

`graphite-benchmark local-query --workload complex --mode measure` ran each
order serially, using a fresh server process per arm and four closed-loop clients.
Every request targeted all 64 graph IDs and consumed the complete HTTP response
before the next request. Each arm ran six cases, one first-use and two warm-up
requests per case, followed by 100 pressure requests per case. All 2,400 pressure
responses and all 72 first-use and warm-up responses matched the baseline's
complete typed results. An independent audit replayed the saved responses and
recomputed both nearest-rank percentiles from the raw timings. No request failed.

CPU is user plus system. Load CPU spans process start through verified registry
readiness. First-use CPU spans readiness through the completed first use of all
six queries. Pressure CPU spans the fixed mixed stage. Load peak RSS is measured
in a separate load-only process. Query peak RSS covers the complete query process
including loading, first use, warm-up and pressure. Filesystem caches and host
background activity were uncontrolled. The two observed orders are reported
separately. Pressure elapsed time includes client validation and records the
completion of the fixed request set.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load-ready CPU (s) | 3.601 → 3.561 (-0.040, -1.11%) | 3.620 → 3.483 (-0.138, -3.80%) |
| Load-only peak RSS (MiB) | 1,144.80 → 1,180.41 (+35.61, +3.11%) | 1,144.25 → 1,183.72 (+39.47, +3.45%) |
| First-use CPU (s) | 17.424 → 10.127 (-7.297, -41.88%) | 17.120 → 9.753 (-7.367, -43.03%) |
| Pressure CPU (s) | 1,805.879 → 997.656 (-808.222, -44.76%) | 1,809.448 → 991.416 (-818.032, -45.21%) |
| Query-process peak RSS (MiB) | 21,138.50 → 21,120.56 (-17.94, -0.08%) | 20,228.72 → 22,249.89 (+2,021.17, +9.99%) |
| Pressure elapsed (s) | 489.580 → 281.226 (-208.354, -42.56%) | 483.739 → 271.521 (-212.218, -43.87%) |
| Load-ready elapsed (s) | 2.725 → 3.146 (+0.421, +15.44%) | 2.730 → 2.306 (-0.425, -15.56%) |

| Pressure case | AB p50 (ms) | AB p95 (ms) | BA p50 (ms) | BA p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Caller dependency roll-up | 1,438.721 → 681.640 (-757.081) | 1,747.445 → 715.351 (-1,032.094) | 1,452.715 → 679.307 (-773.409) | 1,659.124 → 705.534 (-953.591) |
| Global target support | 1,700.632 → 975.536 (-725.097) | 1,818.009 → 1,066.410 (-751.599) | 1,700.311 → 983.126 (-717.185) | 1,828.246 → 1,060.275 (-767.970) |
| Two-hop dataflow | 2,986.953 → 369.521 (-2,617.432) | 3,069.674 → 391.008 (-2,678.665) | 2,986.320 → 363.190 (-2,623.131) | 3,038.443 → 387.541 (-2,650.902) |
| Dataflow degree histogram | 4,091.282 → 2,546.357 (-1,544.925) | 4,887.951 → 2,882.962 (-2,004.989) | 4,030.521 → 2,396.214 (-1,634.306) | 4,579.968 → 2,644.687 (-1,935.281) |
| Dataflow optional sinks | 6,954.685 → 5,171.887 (-1,782.798) | 8,477.531 → 5,948.876 (-2,528.654) | 6,833.673 → 4,941.364 (-1,892.309) | 8,048.009 → 5,357.290 (-2,690.719) |
| Dependency co-use | 2,154.407 → 1,608.215 (-546.192) | 2,474.468 → 2,001.259 (-473.210) | 2,143.941 → 1,582.710 (-561.232) | 2,437.051 → 1,814.732 (-622.318) |

Retain the latency and CPU gains as intermediate evidence. Both orders pass
correctness and stability for this workload, both per-case latency gates, and
the CPU limits. Load-only peak RSS stays below its +5% limit. Query-process peak
RSS in BA exceeds the +5% limit by 4.99 percentage points. AB stays within the
limit. Candidate RSS at the end of first use is within 100 MB of main in either
order. At pressure start, after 12 warm-up requests, the difference is +1.53 GB
in AB and +3.18 GB in BA. By pressure end it is +0.24 GB and +2.35 GB. These
instantaneous snapshots localize the onset, while RSS category and allocation
ownership need separate attribution. Overall acceptance remains open.

Both pressure stages complete sooner. Load-ready elapsed time moves in opposite
directions in the two orders. This run reused sealed graphs and validated
loading and querying. Construction/save is outside this measurement boundary.
The prior experiments and failed sustained runs remain in the record.
Raw evidence is in `direct-class-with-measure-ab/` and
`direct-class-with-measure-ba/` beside the attribution results. The independent
threshold and response audit outputs are in `independent-final-gates.txt` and
`complex-response-audit.txt`.

## Attempt 232 — retain only the provenance value in each optional degree group (2026-12-06)

Attempt 231 exceeded its BA query RSS limit by 1,058,784,871 bytes. The
instantaneous RSS gap was visible after warm-up. The saved request intervals
show two optional-sinks requests, degree histogram and dependency co-use
running together for 150.52 s in the BA candidate and 39.36 s in main. Overlap
establishes the concurrent mix, while the exact kernel high-water measurement
does not timestamp the peak. A separate, invasive native VM diagnostic on
the exact candidate showed the mapped-file resident category near 3.4 GiB
throughout the sampled rise. The jemalloc anonymous region identified by
Darwin VM tag 101 (displayed as CoreMedia Capture Data) grew from 4.9 GiB at
initial observation to 16.5 GiB after 38 completed pressure requests. The
observer disrupted progress. Its stopped run remains diagnostic evidence for
memory category only, in `query-rss-attribution-samples/` and
`query-rss-attribution-ba/`.

Each optional-sinks request groups 5,051,914 origins. The seed row map stays
allocated after deleting every binding except provenance, and the compact
groups hold it until the projected rows are built. On `49731eff9`, move only
the optional provenance value into the group. Release the seed map at
insertion and reuse the existing sorted-provenance insertion rules when
seeds repeat. Preserve absence, the original retained binding, encounter order,
deferred counts and the checked traversal. The 508 Cypher tests and all-target
Clippy passed, including native duplicate edges, repeated seeds, sinks and
ordered and noncanonical provenance.

The trusted uninstrumented BA pilot with the same 64 graphs and four clients
matched all 240 pressure bodies. Load CPU and load-only peak RSS were −1.04%
and +4.14%. First-use CPU was 17.241 → 9.950 s (−7.291 s, −42.29%). Pressure
CPU was 344.446 → 183.273 s (−161.173 s, −46.79%). Query-process peak RSS was
21,798,748,160 → 21,041,381,376 bytes (−757,366,784, −3.47%).

| Pressure case | BA p50 (ms) | BA p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,409.852 → 667.104 | 1,444.042 → 686.617 |
| Global target support | 1,681.043 → 910.535 | 1,726.032 → 961.515 |
| Two-hop dataflow | 2,961.555 → 365.450 | 3,068.384 → 379.559 |
| Dataflow degree histogram | 3,603.467 → 1,934.172 | 3,839.562 → 2,228.017 |
| Dataflow optional sinks | 5,541.678 → 4,008.478 | 5,976.394 → 4,385.436 |
| Dependency co-use | 2,091.327 → 1,352.463 | 2,329.395 → 1,418.761 |

Retain for the formal repeated pressure comparison. The short pair meets each
gate. Sustained RSS requires both uninstrumented 100-request-per-case orders.
Use BA first, the order with the measured regression, then run AB against the
same main and frozen candidate binary SHA-256
`816bf6026d7db9d07d66a87646f48ae88cc9856758517006fe6795bb77e8fb4d`.
The pilot, artifact, and exact patch are in
`optional-provenance-value-pilot-ba/`, `optional-provenance-value-graphite` and
`optional-provenance-value.patch`.

### Sustained BA for Attempt 232

Exact `3613a193d52774e64e217972d2c4be861e865533` versus main
`b0229d25929250ece2868c75487c6f1a41b629ea` used the same sealed corpus,
trusted controller, four clients, and 100 pressure samples per case and
arm. All 1,200 pressure responses and 36 first-use and warm-up responses
matched in the independent replay. Load-ready CPU and load-only peak RSS
were −0.93% and +3.43%. Load-ready elapsed moved from 2.730 to 2.310 s.
First-use CPU was 17.473 → 10.085 s (−7.388 s, −42.28%). Pressure CPU was
1,836.817 → 955.343 s (−881.475 s, −47.99%). Pressure elapsed was
501.840 → 254.602 s (−247.238 s). Query-process peak RSS was
21,667,692,544 → 22,872,915,968 bytes (+1,205,223,424, +5.56%).

| Pressure case | BA p50 (ms) | BA p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 1,468.165 → 676.940 | 1,877.856 → 693.444 |
| Global target support | 1,715.712 → 956.083 | 1,832.980 → 1,014.433 |
| Two-hop dataflow | 3,003.146 → 362.174 | 3,188.379 → 380.697 |
| Dataflow degree histogram | 4,209.665 → 2,189.266 | 5,013.465 → 2,554.751 |
| Dataflow optional sinks | 7,377.330 → 4,446.096 | 8,340.315 → 5,056.031 |
| Dependency co-use | 2,137.648 → 1,420.675 | 2,494.454 → 1,615.215 |

Retain the change. The exact BA candidate peak fell by 457,785,344 bytes
from Attempt 231's BA candidate, an observation across separate runs. This
matched BA still exceeds the 5% bound by 121,838,797 bytes (116.19 MiB).
The next arm had just reached load and warm-up when the failure was confirmed.
Stop this now-ineligible candidate's AB run and carry the retained change
into the next candidate. Preserve the complete BA and interrupted AB
artifacts under `optional-provenance-value-measure-{ba,ab}/`. The BA typed
audit and verdict are in `optional-provenance-value-response-audit.txt`
and `optional-provenance-value-measure-ba-gates.txt`.

## Attempt 233 — project registered positive degrees without a group map (2026-12-06)

The degree histogram overlaps the two large optional-sinks requests. Its
registered postings already enumerate each physical CallSite once but the
proved arm kept a group map and a provenance row per positive-degree origin
before making its projected rows. The real64 corpus produces 2,974,820
positive degrees. Emit the same first WITH rows in posting order, reuse
one provenance list per physical source, and continue through the same
histogram, ordering and result publication. Unproved traversal keeps the
existing aggregation. The persisted test covers duplicate edges, physical
source identity, exact degree and full response parity. All 508 Cypher
tests and all-target Clippy passed.

The same native real64 `complex` BA pilot isolated the change against
Attempt 232, `3613a193d52774e64e217972d2c4be861e865533`. All 240 pressure
responses matched with four clients and 20 samples per case and arm.
Load CPU and peak RSS changed by −0.74% and −0.22%. First-use CPU moved
from 9.928 to 8.946 s (−0.981 s, −9.89%), pressure CPU from 178.445 to
163.126 s (−15.319 s, −8.58%) and query-process peak RSS from
22,252,666,880 to 22,110,208,000 bytes (−142,458,880, −0.64%).

| Pressure case | BA p50 (ms) | BA p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 664.245 → 667.725 | 669.279 → 683.977 |
| Global target support | 905.381 → 897.702 | 931.501 → 932.539 |
| Two-hop dataflow | 360.410 → 368.566 | 368.409 → 380.717 |
| Dataflow degree histogram | 1,877.411 → 979.218 | 2,051.720 → 1,116.163 |
| Dataflow optional sinks | 3,863.201 → 3,946.251 | 4,093.576 → 4,146.541 |
| Dependency co-use | 1,321.589 → 1,353.592 | 1,355.580 → 1,479.399 |

Keep the verified degree latency and CPU improvement. The 142 MB short-run
RSS reduction is smaller than the observed variance between sustained arms.
The other latency changes in this incremental comparison are mixed. Final
recovery still uses main and two complete sustained orders. Exact artifacts
are in `degree-proven-rows-pilot-ba/`, `degree-proven-rows.patch` and the
candidate binary SHA-256
`5d11ed8549dfdcb52572f4a05128922427f237c9604d643ad6e116293ff06e0d`.

## Attempt 234 — feed checked CallSite postings straight into OPTIONAL WITH rows (2026-12-06)

The isolated degree change removed one group map and left a much larger
allocation path in optional-sinks. An unseeded bare CallSite match produces
5,051,914 physical origins on the real64 corpus. The compact OPTIONAL path
receives that complete seed row vector, creates a per-origin table and then
produces a second row vector. The verified posting path already visits
each physical origin exactly once. Reuse the proved degree projector for
this exact OPTIONAL and WITH shape and include zero-degree origins. The
immutable registration proof covers postings and outgoing edges. Existing
declined cases, weighted or inherited execution, row semantics and
downstream aggregation keep their established paths. The persisted parity
test verifies admission, duplicate physical edges, duplicate external graph
IDs, row order, four sinks and provenance. All 508 Cypher tests and
all-target Clippy passed.

The uninstrumented native `complex` BA pilot isolated the change against
`c27a07352d39c4b2b66f36189ac5102dd24054cf`. Both arms ran four clients
on the same sealed 64 graphs and all 240 pressure responses matched.
Load-ready CPU and load-only peak RSS changed by +0.79% and +0.63%.
First-use CPU was 8.792 → 6.683 s (−2.109 s, −23.99%). Pressure CPU was
162.018 → 115.990 s (−46.027 s, −28.41%). Query-process peak RSS was
21,832,073,216 → 13,837,680,640 bytes (−7,994,392,576, −36.62%).

| Pressure case | BA p50 (ms) | BA p95 (ms) |
| --- | ---: | ---: |
| Caller dependency roll-up | 663.879 → 658.080 | 673.899 → 665.282 |
| Global target support | 893.294 → 896.324 | 957.915 → 925.237 |
| Two-hop dataflow | 362.155 → 354.409 | 370.539 → 362.668 |
| Dataflow degree histogram | 975.679 → 947.171 | 1,073.339 → 1,050.295 |
| Dataflow optional sinks | 3,909.632 → 1,653.599 | 4,070.185 → 1,803.958 |
| Dependency co-use | 1,354.178 → 1,292.885 | 1,457.597 → 1,344.739 |

Keep the change. The optional-sinks p95 and process RSS reductions establish
an incremental benefit. The three-millisecond increase in target support
p50 belongs to this short comparison against the retained optimization.
Run both sustained orders against main with the exact candidate binary
SHA-256 `680b7ad81903fb50a46bc47990fcaf9e15251d3cf56e4a068dbed6cc4a897c41`.
The exact patch, binary and pilot evidence are in
`optional-proven-seed-scan.patch`, `optional-proven-seed-scan-graphite`
and `optional-proven-seed-scan-pilot-ba/`.

### Sustained mixed acceptance for Attempt 234

The native Apple Silicon runs executed order B/A first, then A/B. Both compared main
`b0229d25929250ece2868c75487c6f1a41b629ea` with the production changes at
`f422872257ee794a3bde27e084b8b9d121ee5812`. Both used the same sealed persisted
corpus of 16 graphs each from Tika, Hive, the Kotlin compiler and Android
(manifest SHA-256 `fa4fb2c1f0f1e70b5139ef73d2f7f0b3cdb6c58763bd7d06b83c6f5a0608982e`)
and the same trusted main controller
(SHA-256 `7bbe80b3194d2dd22a13c3d52aa115d81d22afee603acc8a040e2a540cd6edb2`).

`graphite-benchmark local-query --workload complex --mode measure` ran each
order serially, using a fresh server process per arm and four closed-loop clients.
Every request targeted all 64 graph IDs and consumed the complete HTTP response
before the next request. Each arm ran six cases, one first-use and two warm-up
requests per case, followed by 100 pressure requests per case. All 2,400 pressure
responses and all 72 first-use and warm-up responses matched the baseline's
complete typed results. An independent audit replayed the saved responses and
recomputed both nearest-rank percentiles from the raw timings. No request failed.

CPU is user plus system. Load CPU spans process start through verified registry
readiness. First-use CPU spans readiness through the completed first use of all
six queries. Pressure CPU spans the fixed mixed stage. Load peak RSS is measured
in a separate load-only process. Query peak RSS covers the complete query process
including loading, first use, warm-up and pressure. Filesystem caches and host
background activity were uncontrolled. The two observed orders are reported
separately. Pressure elapsed time includes client validation and records the
completion of the fixed request set.

| Metric | AB, main → candidate | BA, main → candidate |
| --- | ---: | ---: |
| Load-ready CPU (s) | 3.622 → 3.587 (-0.035, -0.97%) | 3.625 → 3.458 (-0.167, -4.60%) |
| Load-only peak RSS (MiB) | 1,142.75 → 1,174.44 (+31.69, +2.77%) | 1,140.52 → 1,184.91 (+44.39, +3.89%) |
| First-use CPU (s) | 17.866 → 6.738 (-11.128, -62.29%) | 17.283 → 6.748 (-10.534, -60.95%) |
| Pressure CPU (s) | 1,810.353 → 585.576 (-1,224.777, -67.65%) | 1,809.264 → 583.519 (-1,225.745, -67.75%) |
| Query-process peak RSS (MiB) | 21,587.38 → 15,542.69 (-6,044.69, -28.00%) | 20,857.67 → 15,745.72 (-5,111.95, -24.51%) |
| Pressure elapsed (s) | 491.579 → 148.765 (-342.814, -69.74%) | 490.645 → 147.932 (-342.713, -69.85%) |
| Load-ready elapsed (s) | 2.739 → 3.155 (+0.416, +15.17%) | 2.727 → 2.203 (-0.524, -19.20%) |

| Pressure case | AB p50 (ms) | AB p95 (ms) | BA p50 (ms) | BA p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Caller dependency roll-up | 1,425.736 → 662.644 (-763.092) | 1,678.354 → 676.242 (-1,002.113) | 1,433.218 → 661.640 (-771.578) | 1,724.644 → 680.546 (-1,044.098) |
| Global target support | 1,675.369 → 907.778 (-767.591) | 1,774.169 → 937.761 (-836.408) | 1,703.012 → 906.396 (-796.616) | 1,774.922 → 925.909 (-849.013) |
| Two-hop dataflow | 3,044.028 → 356.556 (-2,687.472) | 3,094.875 → 362.046 (-2,732.829) | 2,988.438 → 355.444 (-2,632.993) | 3,030.285 → 361.353 (-2,668.932) |
| Dataflow degree histogram | 4,208.865 → 945.677 (-3,263.188) | 4,876.735 → 968.917 (-3,907.817) | 4,161.718 → 939.055 (-3,222.663) | 4,741.262 → 994.664 (-3,746.598) |
| Dataflow optional sinks | 7,070.072 → 1,695.377 (-5,374.695) | 8,594.905 → 1,766.129 (-6,828.776) | 7,136.803 → 1,674.696 (-5,462.107) | 8,128.999 → 1,811.844 (-6,317.155) |
| Dependency co-use | 2,107.554 → 1,334.707 (-772.847) | 2,362.118 → 1,410.860 (-951.257) | 2,117.612 → 1,317.450 (-800.163) | 2,341.645 → 1,382.118 (-959.526) |

Keep the change. Both orders pass correctness and stability for the declared
workload, all six per-case p50 and p95 gates, and the independent CPU and
peak RSS limits. The archived Attempt 231 and 232 runs retain the RSS
regressions. This sealed-graph measurement
covers loading and querying. Construction and save are outside its timing
boundary.

Raw evidence is in `optional-proven-seed-scan-measure-ba/` and
`optional-proven-seed-scan-measure-ab/`. The independent threshold report and
raw response audit are in `optional-proven-seed-scan-measure-gates.txt` and
`optional-proven-seed-scan-response-audit.txt`.
