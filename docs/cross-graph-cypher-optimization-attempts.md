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
