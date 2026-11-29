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


## Subsequent implementation evidence (working tree)

These results apply to the stated component checks, not to a new frozen whole-product candidate. Findings 1 and 4 were fixed in `512ee00e` and `df30667a`. Qualification storage, shared Rust/Kotlin evaluation, HTTP/MCP evidence and coverage, published projection discovery/execution, and native/Web/Apple/JVM producer attribution now have production-path checks. The new cumulative coverage and performance gates remain open.

- Native CLI: six ELF/Mach-O/IPA/dSYM tests pass after separating raw dSYM slice observations from comparison-derived match status. Both matching and nonmatching results identify the exact compared image inventory. Log: `/private/tmp/graphite-native-debug-derivation.log`.
- Apple: 91 tests ran with zero failures and one environment-dependent Signal test skipped; that Signal test then passed separately against the real bundle. Logs: `/private/tmp/graphite-apple-qualified-{full,signal}.log`.
- Apple cross-reader: Swift-emitted v3 IR passed JVM production import, mapped resave, native archive creation and HTTP qualification queries. Seven families, three facts, eighteen qualification items and seven coverage claims remain. The original extraction run remains at index zero; the appended importer run does not acquire the source facts. Missing matched syntax remains partial. Root independently rehashed the three sealed artifacts and checked the three source evidence responses. Evidence: `/private/tmp/graphite-kover-jvm.mTQUNxps/v3/apple/{sha256,evidence.json}`.

Independent review reproduced two projection defects. Persisted typed plan references now receive authorization/existence checks, including a regression that reopens a previously accepted bad snapshot and rejects its zero-limit query. Common cross-format projections now use explicit per-snapshot binding applicability; a mixed-profile HTTP/MCP test returns the correct rows, while unknown applicability and missing statements cannot silently produce empty results. The shared Rust/Kotlin contracts are committed as `1b050000`. Cumulative Rust integration passed 1,212 tests with zero failures and one explicitly ignored capacity test; this remains diagnostic evidence from the working tree, not frozen whole-product acceptance. Remaining sidecar generation, cumulative JVM coverage, complete real64/whole-JAR correctness and matched multi-graph performance/resource gates are still required.


## Frozen integrated candidate: db7a512a

Commit `db7a512a5e2e2e75a90878ecdd4c3f49b4045544` includes the qualified storage/transport and producer/API paths. The preceding `fcdd8774` replaces the remaining 23 sidecar bindings with generated definitions and specialized layouts; old JVM archive exports retain all 56 definitions and 470 records byte for byte.

The frozen Rust workspace passed 1,213 tests with zero failures; the explicitly ignored production capacity test then passed separately against a newly produced JVM graph. Its four-request completion, recovery and invalid-request checks are correctness evidence only (`performanceEvidence:false`). The first capacity invocation used an incorrect binary path and failed before starting the server; that failure is retained. Formatting, generation consistency and all-target workspace Clippy passed. Logs are `/private/tmp/graphite-db7a512a-{workspace,fmt,generator,clippy,capacity,capacity-verified}.log`.

The independent JVM checkout ran 3,694 tests with zero failures or skips and passed every module's Detekt, shadow-JAR and JMH compilation checks. Initial Kover still missed 39 core, 5 IR and 26 webgraph lines. Test-only commits `ded52272`, `d3eebddb` and `faaae099` subsequently brought these modules to 100%. After the resource fix in `7778ee33` changed production code, a fresh full webgraph run passed all 513 tests without failures or skips, covered all 9,616 lines, and passed Kover, Detekt and JMH packaging checks. The seven-module coverage report is 100%; it reuses evidence for the six unchanged modules. Raw evidence is under `/private/tmp/graphite-db7a512a-jvm.s3CrLnGX/` and `/private/tmp/graphite-7778ee33-webgraph.LEmBPyCv/`. Coverage does not substitute for whole-corpus or performance acceptance.

Audit found the Web SDK's public fact boundary still restricted third-party producers to four built-in families. `f04b091c` separates open wire types from built-in producer types. Strict TypeScript compilation and actual CLI interchange now preserve a third-party family, wide integer, NaN bits, opaque grammar and list-tree values; all 75 Web tests and CLI integration passed.

`7778ee33` fixes a separate P5 preservation defect: saving a legacy graph with unavailable resources previously created an empty resource component, changing unknown availability into present-but-empty. Eager and mapped reopen/resave checks now preserve absence, including same-directory and new-directory saves; a newly created empty graph still publishes its known-empty component. Actual native `StoredComponent` queries confirm `present:false` and `attached:false` survive resaving. The before/after evidence is under `/private/tmp/graphite-db7-audit.tMyGNcC/`.

The real JVM fixture handoff also passed all 685 Rust storage/Cypher consumer tests, with zero failures or ignored tests, after verifying all 442 fixture files against the producer manifest. This checks the JVM-to-Rust boundary rather than substituting Rust-generated fixtures. The log is `/private/tmp/graphite-db7a512a-real-jvm-consumers.log`.

`d0a2d611` fixes another resource preservation loss: rebuilding a saved resource component through the legacy path-keyed query map dropped duplicate paths and non-text entries. Resaving now copies the pinned component and validates its generated layout before publication, preserving the original bytes and absence state. A released snapshot cannot become a successful empty save. Final webgraph verification passed 516 tests without failures or skips and covered all 9,644 lines; Detekt, JMH packaging and generation checks also passed. Native queries confirm exact resource records, occurrence identities, ordering and content for the original, EAGER/MAPPED copies and their archives, while each output retains its own graph label. Evidence is under `/private/tmp/graphite-final-audit.FQgHhTGm/final/` and `after/`.

An independent public-API driver at `7778ee33` completed all three whole JARs under a 4 GiB heap, with normal shutdown receipts. Source and mapped readback matched the existing goldens, and native call queries returned the same counts:

| Whole input | Nodes | Stored edges | Methods | Calls |
| --- | ---: | ---: | ---: | ---: |
| Tika 2.9.2 | 3,900,545 | 4,353,588 | 317,985 | 1,006,172 |
| Hive 4.0.0 | 5,992,153 | 6,376,682 | 452,507 | 1,443,886 |
| Kotlin compiler 2.0.21 | 3,291,664 | 3,785,858 | 264,628 | 922,876 |

Input, product and driver identities, explicit analysis options and raw results are in `/private/tmp/graphite-whole-correctness.W1FtgmnP/`, including `protocol.json`, `whole-results.json` and `evidence.sha256`. These are local production-API correctness checks, not the required trusted JMH gate, Linux host OOM evidence or performance measurements.

`0aecbf9d` fixes a D4 producer defect: Web default/effective argument evaluation previously claimed direct extraction, although changing an imported implementation changes the result without changing caller syntax. Call syntax retains direct evidence; evaluation now names `CallArgumentModel/1` and a shared input manifest/run basis. This describes the whole model run, not each intermediate data-flow step. All 76 Web tests passed in the independent checkout, and actual native archive/HTTP checks distinguish the two bases and reconstruct the input manifest digest. Explicit v2 output is byte-identical to `7778ee33`. Evidence is under `/private/tmp/graphite-web-call-qualification.vNluguRw/`.

`dd1fc758` repairs a D1/D5 cross-engine mismatch: native Cypher rendered a branch comparison operator as `Gt` instead of the shared `GT` name, and relationship strings discarded the comparison. Native output now retains the operator and actual comparand node. A JVM-produced fixture containing all five relationship families, including present and absent branch comparisons, produces byte-identical JVM/native JSON, CSV and text output. All 474 Cypher tests and the new CLI regression passed; the integrated root repeated the CLI check. Evidence is under `/private/tmp/graphite-d1-audit.tLpHouJR/` and `/private/tmp/graphite-edge-comparison-root.log`.

`574031fb` fixes the Apple D2/D3 source/index correspondence defect. V3 keeps indexed calls separate from current `ParsedCallSyntax` records, which carry the SHA-256 of the actual parser input. Position-only associations are explicit derived candidates; they do not establish matching compilation inputs, and compiled explicit-argument coverage remains partial. Existing Cypher behavior and explicit v2 output are preserved. The same real compiler index paired with two source revisions now retains the same indexed observation, different syntax digests/arguments and no false complete coverage through JVM import, native archive export and HTTP evidence queries. All 93 Apple tests passed in an ordinary-path checkout with Swift 6.1.3 and the real Signal bundle. Raw evidence is under `/private/tmp/graphite-d23-audit.3av0pQGU/`; `stable-path` locates the full test log. Linux now requires OpenSSL development headers for source hashing. Candidate `c46c864b` subsequently passed the complete Linux arm64 chain with Swift 6.1.3, system OpenSSL, JDK 17 and a Linux-built Rust release CLI. The Swift suite ran 93 tests: 92 passed and the macOS-only Swift/Objective-C interoperability case was skipped; the stale-index, v2 and real Signal resource cases ran. AcmeShop production indexing, JVM import, directory/archive preservation, verification and HTTP direct/derived/partial-coverage checks passed. The first Gradle attempt used a source archive and failed because the publishing plugin requires Git metadata; its log is retained. Repeating with the exact clean Git checkout succeeded. Evidence is under `/private/tmp/graphite-apple-ci.u8fvS4FR/`. The dedicated VM was stopped afterward. This does not substitute for hosted Linux amd64 execution.

Local real64 preparation completed all 64 graphs, including source identities, mapped checks, fact payload seals and qualification checks. The first native replay used a debug binary and failed the 300-second readiness deadline after loading 61 graphs; no query was sent. This failure is retained separately and cannot establish a regression against the release-built historical baseline. The release build from the same `f1532a7f` source then registered all 64 graphs within the original deadline and completed all 73 catalog cases at concurrency four. Every request targeted all 64 graphs and returned HTTP 200 with the complete response matching the sealed `a65c8cb6` baseline, including values, row order and graph attribution. There were no errors or skipped cases. These newly produced graphs contain 19,438,099 nodes and 64 independently checked producer input/qualification scopes. The integrated checkout independently verified all 398 files in the final evidence manifest. Evidence is under `/private/tmp/graphite-real64-oracle.KXwqducg/`, particularly `full/result.json` and `full/evidence-final.sha256`. This proves the declared local correctness replay, not Linux execution or latency/resource acceptance.

The same real64 graphs also passed an untimed `/api/facts` check. Inventory returned 64 independent scopes with the exact persisted catalogues and snapshot seals. A one-row selection still matched all 64 graphs; two subsequent 32-row pages returned every `ResolutionContext` in request order without duplicates or omissions. All 64 followed `ResolutionInput` records matched independently decoded source frames, including scope, input position and shard digest. Each response retained the correct base binding and generation. Evidence is under `/private/tmp/graphite-final-gate.HeHCoWbW/`. These checks do not establish sustained-load latency, real64 cancellation under load or CPU/RSS acceptance. The old baseline has no generic fact endpoint, so a relative performance-recovery percentage for that endpoint would be meaningless.

The production-fact benchmark adapter is isolated in [draft PR #237](https://github.com/johnsonlee/graphite/pull/237). It requires independent review and landing on the trusted target before formal comparison. No representative multi-graph performance/resource acceptance or overall completion is claimed.

## Hosted verification at 8aada3a8

The [JVM](https://github.com/johnsonlee/graphite/actions/runs/46263379313), [Cypher TCK](https://github.com/johnsonlee/graphite/actions/runs/46263379540) and [Apple](https://github.com/johnsonlee/graphite/actions/runs/46263379182) workflows passed. Apple includes Linux amd64, macOS and the Xcode-to-Linux handoff, supplementing the earlier local Linux arm64 evidence.

The [Web workflow](https://github.com/johnsonlee/graphite/actions/runs/46263379255) failed because its reference producer used package version `2.5.0` while the installed release used `0.0.0-ci.1`. Provenance correctly distinguishes them. Fix `7ef86d6a` stages the reference at the release version and checks both executable versions; it retains exact archive comparison. The local installed-frontend check passed; hosted execution of the fix is still required. The [Rust workflow](https://github.com/johnsonlee/graphite/actions/runs/46263379196) passed its Rust tests but failed while fetching the JVM JNA dependency with HTTP 429. The downstream JVM/Rust interchange gate therefore remains unproved by that run.

Phase-specific CPU/RSS instrumentation is isolated in [draft PR #239](https://github.com/johnsonlee/graphite/pull/239), stacked on #237. Local Linux/macOS controller tests, Clippy, JMH packaging and dedicated/shared/unavailable cgroup checks passed. An independent review found no blocking issue in the final increment; the eight-file incremental evidence manifest was independently rehashed. These checks establish accounting behavior, not graph performance. Both harness changes must reach the independently reviewed trusted target before formal paired acceptance.

## Further requirement audit

`8cb7fb83` closes a remaining D1 structural duplication: JVM and Rust Cypher relationship property lookup and inline matching now consume generated bindings from the shared edge catalogue. Existing scalar properties, unsupported-property behavior and whole-edge comparison rendering remain distinct. The JVM Cypher check/coverage and Detekt gates passed; all 474 Rust Cypher tests passed in a serial rerun, and the saved-graph CLI regression passed. The initial parallel run hit an existing temporary-directory collision and is retained in `/private/tmp/graphite-relbinding-rust.log`; the successful rerun is `/private/tmp/graphite-relbinding-rust-retry.log`. The integrated checkout independently passed generation consistency and Rust 1.100.1 all-target Cypher Clippy (`/private/tmp/graphite-8cb7fb83-clippy-retry.log`). These are correctness checks, not performance evidence.

The same audit identified unresolved requirements: JVM nested-input parent/member attribution and digest domains; Apple compiler-unit/record attribution; and a bounded interpretation of historical method-body completeness in the coverage interface. A real AAR containing `classes.jar` also built successfully but produced zero declarations, so CLI input routing alone did not prove AAR support. These findings require implementation and production-path evidence before completion; earlier green checks do not cover them.
