# Universal schema acceptance record

English | [简体中文](universal-schema-acceptance.zh.md)

This record distinguishes the frozen candidate from later fixes. It does not establish completion of the [logical model](universal-schema-logical-model.md).

## Frozen candidate: 7842236d

Product commit: `7842236dff307e0d4205922e4e8991cd2c50d8e7`.

| Check | Observed result | Boundary |
| --- | --- | --- |
| Rust workspace | 1,172 passed, zero failed, one explicitly ignored capacity test | Tests requiring optional external JVM fixtures are not proved by an early successful return; actual fixture consumption is separate. |
| Rust formatting and all-target Clippy | Passed | Frozen source only. |
| Production server capacity correctness smoke | Ignored test explicitly run and passed against the frozen binary and a JVM-produced graph | Repeated registrations exercise admission/recovery; this is not representative performance evidence. |
| Seven JVM modules, ordinary and special test tasks | 3,657 passed, zero skipped/failures/errors; all seven Detekt checks passed | Does not include real64 or whole-corpus acceptance. |
| JVM coverage gate | **Failed** | The required 100% threshold remains unchanged. Missing covered lines: core 38, IR 5, query 1, SootUp 6, webgraph 24. Cypher and Explore reached 100%. |
| Web / Swift / native CLI | 74 / 90 / 6 passed | Swift includes a real Signal bundle. A `/tmp` versus `/private/tmp` assertion failed on both baseline and candidate; the complete candidate suite passed without path aliases. Original failures are retained. |
| Frontend producer/consumer handoff | 120 production CLI commands passed | Web and Apple baseline/candidate producers and readers preserve public query responses; candidate fact rows and coverage agree between archive and directory. |
| Generic JVM/Rust interchange | Native producer fixture, JVM consumer/writer, native re-reader, and real SootUp extension consumer passed | Includes exact snapshot dependencies and independent declaration inventories. Other declared-type fixture checks remain separately tracked. |

Local evidence locations:

- Rust workspace, Clippy and capacity logs: `/private/tmp/graphite-7842236d-{rust-workspace,clippy,capacity}.log`.
- JVM: `/private/tmp/graphite-7842236d-jvm.Lb0d2DVW/{tests,coverage,missed-lines,fixture-seals}.json`. The fixture seal manifest SHA-256 is `dcb828a8aad792fe5d1fe1cc7cf8fa56e87ae8b9fb33e73b596d2e3c42be87ed`.
- Frontends: `/private/tmp/graphite-schema-frontends-7842236d.mv4EuWKP/evidence.json`, SHA-256 `471c6cdae1e5afca5512978380319dc26d5ff12cbf4c97364e16a113a8349adb`.

## Functional findings that prevent completion

Independent inspection of the frozen source found the following requirements still unmet. Passing component checks above does not waive them.

1. A generic `NodeRef` cannot be followed to its legacy CallSite in the frozen HTTP/MCP fact API. RecordRef-only following does not satisfy the routine framework-extension example.
2. Dataset-wide run lists do not associate individual observations, batches or claims with their supporting executions or independent bases. Coverage has no general executable relation between a broad complete domain and a narrower partial exception.
3. Built-in projections have generated mappings, but published projection identities, revisions, dependencies and required operations still need a discoverable contract and explicit support checks.
4. Loading and resaving a historical factless graph loses its existing `graph.folds.json`. Both a fresh destination and same-directory save reproduce the loss. New builds must still avoid inheriting stale reports.
5. Legacy resource, branch-definition, declared-type and completeness projections have preservation tests; their remaining handwritten structural bindings must be reconciled with D1's generated-specialization requirement.

Fixes after the frozen commit require their own evidence. The ongoing NodeRef and provenance work must not be reported as already validated by this candidate. Required coverage checks, the complete 73-query real64 comparison, whole-JAR correctness/OOM checks, matched multi-graph resource/performance acceptance and the trusted production-fact benchmark adapter remain outstanding. No performance recovery or overall completion is claimed here.
