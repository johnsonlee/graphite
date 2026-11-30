# Universal schema acceptance record

English | [简体中文](universal-schema-acceptance.zh.md)

This record distinguishes the frozen candidate from later fixes. It does not establish completion of the [logical model](universal-schema-logical-model.md).

## Current acceptance status

**Acceptance is incomplete. The immediate blocker is valid-query availability under the integrity budget, before latency/resource acceptance.** The latest hosted `09836165` run still failed its first four all-kind requests across 64 graphs: two complete HTTP 429 responses reported the unchanged 100,000,000-checkpoint cap, and two connections closed with no complete response. The matching hosted baseline `b372b054` answered all four successfully with zero rows. Candidate warmup/pressure/isolated/capacity did not run. These are not successful empty answers or usable performance samples. The earlier `a65`→`294f301f` local failure remains in the history below.

| Requirement | Latest evidence and remaining work |
| --- | --- |
| Checked legacy-query semantics and compatibility | The P5 correction passed the sealed JVM and Rust tests, coverage/lint gates and an actual JVM producer → Rust CLI handoff. Details and retained failures are below. This did not establish real64 availability. |
| Remove redundant validation work | Attempts 071/072 passed scoped correctness checks but still failed hosted real64 first-use availability. Attempt 073 adds a separately proven canonical inventory path; its exact source passed 262 storage/436 Cypher tests and interoperability checks. It is provisionally adopted for measurement; availability and performance recovery remain unproven. |
| Downstream CI | Published `b295f401` passed JVM, Rust, TCK, Apple and JavaScript workflows. Original Rust fixture/differential and JVM test/coverage evidence are audited below. The matched real64 benchmark failed on `b295f401`; the next candidate has not inherited a pass. Earlier compilation and availability failures remain in the revision-specific history; ordinary CI success does not establish availability or performance acceptance. |
| Native resource and per-case latency constraints | The last fully completed pair, `a65`→`26b87f7a`, passed correctness/capacity and five of six resource limits, but first-use CPU rose 0.18 s (12.245%) and per-case latency regressions remain. The failed `294f301f` candidate windows do not supersede those unresolved results with a pass. |
| JVM build/save constraints | The `691c7734` suite's temporary-filesystem failure is retained; an unchanged-artifact supplement completed the three missing whole-JAR correctness cases. Its completed real64 CPU and RSS measurements both exceeded their independent 5% limits. Construction recovery remains unproven. |

Implementation remains in [#238](https://github.com/johnsonlee/graphite/pull/238), with [#239](https://github.com/johnsonlee/graphite/pull/239) as the sole prerequisite. #237 and #240 are closed and consolidated into #239. The following entries are a chronological evidence record: their findings and successes apply to the named snapshots, not automatically to the current candidate.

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

The [initial hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46263379228) subsequently passed its compatibility and OOM gates. Its preparation record identifies trusted harness `a65c8cb6`, which uses the old writer, so this does not close production-fact build/save acceptance. The report and raw evidence are retained under `/private/tmp/graphite-pr238-initial-benchmark-{report,evidence}/`. Independently checking the retained complete-response receipts and body hashes covered, per product, 146 warmup, 1,460 pressure and 2,760 isolated responses. Native cgroup OOM counters did not increase. Timings remain report-only; no phase-resource or performance acceptance follows from this run.

## Further requirement audit

`8cb7fb83` closes a remaining D1 structural duplication: JVM and Rust Cypher relationship property lookup and inline matching now consume generated bindings from the shared edge catalogue. Existing scalar properties, unsupported-property behavior and whole-edge comparison rendering remain distinct. The JVM Cypher check/coverage and Detekt gates passed; all 474 Rust Cypher tests passed in a serial rerun, and the saved-graph CLI regression passed. The initial parallel run hit an existing temporary-directory collision and is retained in `/private/tmp/graphite-relbinding-rust.log`; the successful rerun is `/private/tmp/graphite-relbinding-rust-retry.log`. The integrated checkout independently passed generation consistency and Rust 1.100.1 all-target Cypher Clippy (`/private/tmp/graphite-8cb7fb83-clippy-retry.log`). These are correctness checks, not performance evidence.

The same audit identified unresolved requirements: JVM nested-input parent/member attribution and digest domains; Apple compiler-unit/record attribution; and a bounded interpretation of historical method-body completeness in the coverage interface. A real AAR containing `classes.jar` also built successfully but produced zero declarations, so CLI input routing alone did not prove AAR support. These findings require implementation and production-path evidence before completion; earlier green checks do not cover them.

`9e2f1035` and `4d13628b` subsequently implement the bounded GCP1 coverage rule. Actual JVM-written evidence distinguishes five return-type overloads through HTTP/MCP; clients can read its cited component, options and scope. Missing evidence stays unknown, and invalid references, corruption, timeout and interrupted scans cannot publish complete results. Rust Explore 164 and Storage 211 tests passed, as did all 517 JVM webgraph tests, Kover and Detekt. The scoped module check excluded the unchanged large-corpus task; whole-corpus acceptance remains separate. The integrated checkout passed Rust 1.100.1 Clippy. The shared 420-byte decompressed GCP1 payload has SHA-256 `d31a25946083a99d4a523695ce03e37c62b1341d67c51908b32e400f355ab74f`. Logs: `/private/tmp/graphite-recorded-body-webgraph-focused.log` and `/private/tmp/graphite-d4-integrated-clippy.log`.

`b06e90ce` subsequently preserves Apple compiler-unit dependencies and record-owned observations. Actual saved facts retain three units with two target triples referencing one shared native record; declaration and call references agree with that record. A second compiler test retains distinct records for different conditional compilations of the same file/module. All 94 Swift tests passed on macOS, including the real Signal bundle and Objective-C missing-owner coverage. The same-input old/new graph retains 18 existing physical components byte for byte, and explicit v2 output remains unchanged. Evidence is under `/private/tmp/graphite-apple-units.pYJMIO8P/`; the full test log is `/Users/johnsonlee/.codex/benchmarks/apple-validation/schema-compiler-units.rB78yE0v/full.log`. Linux execution of this new increment remains pending.

`029203cc` and `bcb91114` implement JVM content domains, member attribution and AAR bytecode loading. Actual saved graphs distinguish different members sharing content, and reversing classpath order changes both the selected class origin and its single observed call. Independent review reproduced and then verified fixes for duplicate body emission, ambiguous duplicate ZIP names and temporary-resource leaks. The final candidate passed 584 core, 824 SootUp and 62 query tests with no failures or skips; their respective coverage totals are 4,258/4,258, 6,303/6,303 and 436/436. Detekt and shadow-JAR construction passed. A separately executed AAR build was reopened by the previously frozen native reader, preserving typed origins, content and declarations, and left no archive temporary directories. Original failed multiplicity and empty-AAR runs remain under `/private/tmp/graphite-jvm-d3.Rm8lu45u/`; final evidence is `f34a7fe6-evidence/` and `f34a7fe6.log` there. These changes still require cumulative hosted and representative workload acceptance.

`f48c3873` fixes missing APK platform declarations by reading the actual winning platform class source and checking its internal class name. An independent comparison of saved facts preserves all 82 DEX classes and 270 methods, including their origins and multiplicities; exactly two platform classes and four methods are added with classfile format and platform provenance. The existing call query is unchanged. Coverage describes this selected resolution view, not the entire SDK. SootUp's 824 tests and query's 62 tests passed without skips, with line coverage of 6,320/6,320 and 436/436; Detekt and production shadow-JAR construction passed. Evidence from the identical source commit `f92e65a4` is retained in `/private/tmp/graphite-platform-headers.zvW2ue1v/`. Cumulative hosted validation of this increment remains pending.

## Hosted verification at 854ac069

The cumulative [JVM workflow](https://github.com/johnsonlee/graphite/actions/runs/46267792296), [Apple workflow](https://github.com/johnsonlee/graphite/actions/runs/46267792393), [Web workflow](https://github.com/johnsonlee/graphite/actions/runs/46267792416) and [Cypher TCK](https://github.com/johnsonlee/graphite/actions/runs/46267792422) passed. This supplies hosted Apple Linux and Xcode handoff evidence for the compiler-unit increment and verifies the Web producer-version checker fix. The [Rust Linux interchange workflow](https://github.com/johnsonlee/graphite/actions/runs/46267792423) and [paired benchmark](https://github.com/johnsonlee/graphite/actions/runs/46267792275) are still running at this checkpoint. These runs do not include the subsequent APK platform fix, and they do not establish formal performance acceptance.

The Rust workflow subsequently passed fixture interchange and index-equivalence checks, but failed two of 1,039 server comparisons: the OpenAPI and Swagger documents include the new native-only `/api/facts` route. Fix `8886f839` checks that entire path item against its published contract, confirms it is absent from the JVM document, and retains strict comparison of every shared path. Both aliases must agree within each server. Actual HTTP checks exercise native inventory and missing-graph errors, while the coverage check includes the dynamically added route. JSON booleans cannot compare equal to numbers. Ten focused tests and all 1,042 actual dual-server comparisons passed; independent mutations of unknown paths, boolean fields and shared descriptions were rejected. Evidence from identical source commit `95795052` is under `/private/tmp/graphite-openapi-parity.D2mQ7cHI/`. The existing internal `single` provenance exception remains explicitly reported, not fixed by this change. Hosted verification of the repair is pending.

## Cumulative follow-up at 4ff908af

The [854ac069 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46267792275) completed with correctness/OOM checks passing. Its raw evidence was sealed and checked against GitHub artifact hashes. Both arms used the same 64 inputs; all 73 query/response hashes agreed, 8,898 request receipts matched their complete body lengths and hashes, and 14 JVM receipts stayed within 4 GiB and shut down normally. The trusted harness still used the old writer. This is not production-fact or performance acceptance. Evidence: `/private/tmp/graphite-854ac069-ci.NDRoKVDL/verification.json`.

At `4ff908af`, JVM, Web and TCK passed. Its paired benchmark also passed correctness/OOM checks under the same old-writer harness; timings remain report-only. The report and raw evidence were sealed against GitHub hashes under `/private/tmp/graphite-ci-4ff908af.QbOVywOt/archives/`. Apple Linux initially failed to resolve the publishing plugin; the original failure was retained, and retrying only failed jobs passed Linux and the dependent Xcode handoff. Rust passed all 1,042 HTTP comparisons, then its old MCP smoke rejected the newly advertised `facts` tool. Fix `8f706396` keeps the exact tool order, checks its complete input schema, and exercises typed legacy inventory and missing-graph errors through stdio, HTTP MCP and REST. The full local CI step passed: 1,042 HTTP comparisons, 39 MCP checks, metrics and packed-manifest fingerprint assertions. Evidence from source commit `1223799c` is under `/private/tmp/graphite-mcp-smoke.uyI9ER2A/`. This smoke does not claim to cover unavailable generic inventories; that behavior has separate route tests.

The existing worker-accounting race that failed #237 is independent of schema. [Prerequisite #240](https://github.com/johnsonlee/graphite/pull/240) brings the earlier #216 fix to main. Commit `0528d1ef` aligns this implementation with the same task-owned accounting and deterministic cancellation tests, avoiding duplicate accounting when the branches are combined. All 519 webgraph tests passed without skips, including eight worker tests; Detekt passed and line coverage was 9,645/9,645. An initial fixture setup reused generated output directories and failed two tests; that failure was retained before a complete rerun with fresh outputs. Evidence from identical source commit `aee54293`: `/private/tmp/graphite-worker-align.1iSYLIvO/final/`. Cumulative hosted verification of these two increments remains pending.

The dedicated Linux/arm64 environment passed production writer handoff for baseline `a65c8cb6` and candidate `4ff908af`, plus real fork accounting checks and controller tests. Its toolchain and outputs are retained in the stopped `graphite-schema-acceptance` VM. These checks used unmerged harness `33a55039` and ran no representative performance workload. They prepare the environment; formal acceptance still requires the reviewed trusted target and matched multi-graph measurements. Records: `/private/tmp/graphite-schema-acceptance-preparation/`, `/private/tmp/graphite-linux-writer-handoff.XMA5RWjk/` and `/private/tmp/graphite-linux-controller-handoff.yqyUnCzi/`.

## Completed CI and consolidated prerequisite

All applicable CI passed at product commit `6311b0d0`. The JVM job verified seven modules at 33,194/33,194 covered lines; the raw coverage archive was independently checked. Rust executed all 1,042 HTTP comparisons and 39 stdio/HTTP MCP checks successfully. The paired benchmark passed seven frontend and eight native-real64 checks without OOM. Its base and trusted harness were still `a65c8cb6`; `performanceAcceptance` was false. Evidence: `/private/tmp/graphite-6311-jvm-coverage.a8V76e4P/`, `/private/tmp/graphite-6311-rust-job.log` and `/private/tmp/graphite-ci-6311b0d0.ZgCdDNsP/archives/`.

The refreshed prerequisite heads `5a3fa902` and `4d68fb8c` also passed all applicable CI. Their reports and raw archives were checked against GitHub hashes, lengths, ZIP CRCs and prepared source trees. Each passed seven frontend and eight native-real64 checks without OOM. The former used trusted harness `a65c8cb6`; the latter used `5a3fa902`. Neither supplied phase-resource acceptance. Evidence: `/private/tmp/graphite-237-5a3fa902-final/` and `/private/tmp/graphite-239-4d68fb8c-final/`.

The worker fix, production-writer adapter and phase instrumentation are consolidated into #239, targeting main. #237 and #240 remain historical references rather than separate prerequisites. Product #238 incorporates that consolidated branch and the latest main; integration checks must cover the resolved test configuration and stronger saved-fact assertions. This reduces the review dependency to one prerequisite PR and one product PR. It does not waive independent review of the trusted harness or the outstanding matched multi-graph performance/resource acceptance.

## Fact response cancellation boundary

Further inspection found that delegated projection, evidence, coverage and qualification operations returned before the common final cancellation check. Cancellation during response construction could therefore publish a successful result. All fact operations now pass through one final checkpoint after constructing the response and before returning it to the request job.

A deterministic regression exercises seven operation paths over two selected graphs and injects cancellation at the response publication checkpoint. Restoring the original checkpoint placement makes the projection case fail by publishing the cancelled response; restoring the fix passes all 22 fact tests and all 165 Explore library tests. Package library Clippy and formatting checks pass. The initial test's work-count assumption varied with caches and indexing; those failed attempts are retained separately. Final evidence is `/private/tmp/graphite-facts-final-cancellation-{mutation,final,lib,clippy}.log`.

This proves the common publication boundary, not real64 transport cancellation or performance acceptance. The ongoing paired run uses frozen product `dd9b10f4`, before this fix. A separate real64 HTTP timeout/disconnect and capacity-recovery probe is prepared but has not run; its results must not be inferred from these unit tests.

## Completed local pair and real64 cancellation

The Linux/arm64 pair `a65-dd9-b372-20261130-a` completed with exit zero, seven frontend checks and eight native checks passing. Its identities remain baseline `a65c8cb6`, candidate `dd9b10f4` and harness `b372b054`. Both arms built fresh real64 graphs and completed whole-JAR correctness under 4 GiB. All 73 query texts and complete response hashes matched; the capacity/recovery and OOM checks passed. This does not establish performance acceptance.

| Phase | CPU seconds, base → candidate | Peak process RSS bytes, base → candidate |
| --- | --- | --- |
| Real64 build/save | 293.890036 → 364.410523 | 4,312,576,000 → 4,488,159,232 |
| Registry-ready loading | 24.07 → 24.11 | 3,958,075,392 → 14,371,168,256 |
| First-use oracle window | 1.51 → 1.55 | 5,136,424,960 → 14,421,762,048 |
| Four-worker pressure | 8.30 → 8.29 | 5,199,253,504 → 14,450,245,632 |

Build CPU exceeds the 5% allowance by an observed increase of 70.520487 seconds (24.0%); native RSS exceeds its allowance in every phase. Thirty of 73 pressure p50 values and 33 p95 values increased. For example, relationship-histogram p95 rose from 89.661 to 108.174 ms (+18.514 ms). These are one fixed A→B observation, with host background load recorded and no disk-cold claim. Neither correctness PASS nor improvements elsewhere waive the remaining resource/latency requirements. The completed report and native raw evidence archive is `/private/tmp/graphite-a65-dd9-phase-observations/completed-evidence.tar.gz`, SHA-256 `e43ba27c1215c63fa47e52079fecc3f17e85aaa82038c002ae1dc71086c118cf`.

After that run ended, the release binary from `8bb27a95` passed a separate correctness-only probe on its 64 saved candidate graphs. An accepted all-graph fact request timed out with HTTP 504 and `execution_complete:false`. Another accepted request held shared capacity (a concurrent request received HTTP 429); TCP reset before a readable response caused the cancelled outcome counter to increase and capacity to return. After each interruption, recovery returned all 64 exact persisted ResolutionContext records. Metrics establish accepted permit-owned work, not how many records had been scanned before interruption. The binary SHA-256 is `6e5c0cc32f19e39b6cbe4b4d3b4738048ddd684847b5ded92863b34eddcd18cd`; raw evidence is `facts-cancellation-8bb.tar.gz` alongside the paired archive, SHA-256 `c7103ea06dc7776f7eb4ce4c10994581d45208d1646e1421645c3f389c6c602d`.

Current-head Rust CI also exposed a nondeterministic storage cancellation test: randomized key-index probes changed its cross-run checkpoint count, so it sometimes never issued cancellation. `c79f2a54` targets the final payload-validation boundary instead and preserves rollback, binding and retry assertions. All seven federation tests and targeted Clippy passed; the original CI failure remains in `/private/tmp/graphite-8bb27a95-rust-failed.log`. This test repair still requires hosted validation.

## Native memory recovery and remaining resource checks

Two subsequent changes retain snapshot integrity while releasing temporary reader memory. `f212a640` streams fingerprints through a temporarily opened descriptor whose identity matches the captured generation; `f78f924f` gives decoders their own mappings so dropping a decoder releases its pages. The original generation remains pinned, with fallback after path replacement or unlink. Ownership, replacement, truncation and cancellation checks passed. See attempts 058–059 in [the experiment history](cross-graph-cypher-optimization-attempts.md) for the complete measurements and limitations.

The matched explicit-target a65/f78 real64 run passed all correctness/OOM checks and independently verified 9,218 complete responses, including all 73 query/response pairs and actual 64-graph scope. Loading, first-use and pressure RSS increases were each below 0.5%. However, first-use CPU was 1.32 → 1.81 seconds (+0.49 seconds); pressure p50 increased in 50 cases and p95 in 39. Memory recovery does not establish CPU or latency acceptance. A same-binary control also showed latency variation, without waiving the candidate's limits.

Candidate `7e46c069` separately buffers the JVM's private key-validation slot table with bounded memory. Core tests, full line coverage and selected production publication tests passed. Its paired real64 construction and whole-JAR correctness run subsequently passed all seven checks under 4 GiB. Real64 CPU was 300.665040 → 366.647771 seconds (+65.982731 seconds, +21.9456%), while peak process RSS was 4,713,189,376 → 4,607,090,688 bytes (-106,098,688 bytes). CPU still exceeds its independent 5% limit. The cache's incremental benefit is unproven; a separate earlier run cannot isolate it. The construction CPU regression remains open. Evidence is `/private/tmp/graphite-a65-7e46-frontend/`. These checks retain the accepted `a65c8cb6` baseline and the independent operation/resource boundaries.

At that exact commit, the [JVM workflow](https://github.com/johnsonlee/graphite/actions/runs/46366247355) and [Rust workflow](https://github.com/johnsonlee/graphite/actions/runs/46366247339) passed. All seven JVM modules reached 33,310/33,310 covered lines. The artifact contains coverage, not JUnit suite totals; earlier test counts are not substituted. Rust passed all 1,042 HTTP comparisons and 39 MCP checks, including actual execution of final-validation cancellation/rollback, zero-limit cross-graph counting, scoped reference following and dependency-bound pagination. This closes the hosted-validation gap for `c79f2a54`. Logs, artifact identities and exact test lines are recorded in `/private/tmp/graphite-7e-ci-evidence-summary.json`; the coverage ZIP SHA-256 is `f1cb05ee22ec0e2b25923e39aee89d081bb5cf1fade36c5e3f91bf79f0e731dc`. These correctness results do not close the remaining resource and latency requirements.

The [hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46366247328) subsequently passed all seven frontend and eight native checks. Its product base and trusted harness are `b372b054`, with candidate `7e46c069`; this is distinct from the accepted pre-regression performance baseline. Independent archive inspection verified all 8,898 complete-body receipts, 73 exact query/response pairs, actual 64-graph request scope and unchanged OOM counters. Both frontend arms completed fresh production build/save/readback and whole-JAR correctness with seven 4 GiB/G1 receipts each. Evidence is `/private/tmp/graphite-7e-benchmark-ci/`; the raw ZIP SHA-256 is `7b5fa6fafee75cb8e2ebb95f254761bb10507fe283098200dd88077c154675c3`. Hosted timings remain report-only.

## Bounded fact JSON encoding: completed correctness, contended resource observation

Candidate `35660326e542f5459e208d9cae74a853c62448b5` changes only the fact JSON writing/encoding buffer strategy. Gson configuration, strict Unicode handling, the 4 MiB byte limit, JSON parsing, reference checks and final publication validation remain unchanged. All 528 webgraph tests passed without failures or skips, with 9,735/9,735 covered lines and Detekt passing. Independent byte expectations, the previous writer, Unicode/surrogate handling and exact size boundaries are covered. This is correctness evidence, not an allocation or performance gain.

The paired run `a65-35660326-frontend-20261130-a` used accepted baseline `a65c8cb6`, trusted harness `b372b054`, the original baseline JMH jar and four sealed inputs. All seven frontend correctness/heap/coverage/OOM checks passed. Both arms freshly built and read back real64, completed whole Tika/Hive/Kotlin correctness checks and produced 15 normal-shutdown receipts under 4 GiB G1. Whole-JAR durations are not performance evidence.

| Real64 construction through usable save/readback | Baseline → candidate | Absolute change | Relative change |
| --- | ---: | ---: | ---: |
| Total CPU seconds | 505.192482 → 531.980286 | +26.787804 | +5.3025% |
| Peak process RSS bytes | 4,039,364,608 → 4,354,433,024 | +315,068,416 | +7.7999% |
| JMH elapsed milliseconds | 377,289.044820 → 404,057.321782 | +26,768.276962 | +7.0949% |

Both resource receipts have `executionValid:true`, but this pair is not formal performance/resource acceptance. An external host PR229 benchmark process (PID 87584, started at 16:23:02 KST) had a lifetime overlapping the run; the retained snapshot recorded 95.5% CPU, 10,682,272 KiB RSS and host memory-compression pressure. This does not establish uniform contention each second, attribute the entire baseline increase, or implicate earlier runs. Neither workload was stopped. The observed CPU and RSS ratios each exceed 5%, and contention prevents attributing a benefit to Attempt327. Its incremental benefit remains unproven; no recovery or relaxed allowance is claimed. Future measurement preflight must check the whole host as well as the guest. Native query acceptance remains separate.

Post-run verification matched all consumed artifact hashes and the committed source/product identities, and confirmed that the candidate jar contains and calls the new writer. Evidence is `/private/tmp/graphite-a65-35660326-frontend/`, including the host snapshot and limitations. The completed archive SHA-256 is `b06682cf4d4bd6c81a532c23fc5561433e5c6b369b99ad8044b93663419f8cd3`; the graph-manifest archive SHA-256 is `b067d9629fca3f1d4470ea88a6fa9ab8f5d693bf822f3b14e84b6783c4a97d8a`. The complete run, including saved graphs, is now preserved at `/private/tmp/graphite-frontend327-preserved/run/`. All 3,579 file lengths, SHA-256 values, modes and mtimes matched independent source/destination inventories, with zero current native/frontend input references, before removing only the guest copy. Relocation/capacity receipts are in `/private/tmp/graphite-frontend327-preserved/`. See Attempt327 in the [optimization record](webgraph-optimization-attempts.md) for the hypothesis, local verification and retained decision.


Current-candidate hosted correctness was also inspected independently. The [JVM run](https://github.com/johnsonlee/graphite/actions/runs/46373394849) and [Rust run](https://github.com/johnsonlee/graphite/actions/runs/46373394698) checked out merge commit `7e65ad96`, whose Git tree exactly matches `35660326`. All seven JVM modules executed their tests and covered 33,331/33,331 lines; successful CI logs do not supply individual JUnit counts. The Rust release workspace reported 1,229 passed, zero failed and one ignored production-capacity test requiring a separate server/graph setup. Schema contracts, projections, qualification, system derivation, federation and six native-input tests passed, as did real JVM/Rust interchange, 1,042 HTTP comparisons and 39 MCP checks across three graphs. This evidence does not replace the separately required production-capacity or multi-graph performance checks. The evidence and hashes are retained in `/private/tmp/graphite-356-ci-evidence-summary.json`; coverage artifact SHA-256 is `321e130bf33efa8b17eb0f85355f8430c26eb8127b455c4b633e671a6e5fe08d`.

The [356 hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46373394780) subsequently passed all three jobs, including the final regression gate: seven frontend and eight native checks. Base and trusted harness were `b372b054`; head was `35660326`. Independent inspection verified all 8,898 complete responses against their length/hash receipts, all 73 exact base/head query-response pairs and actual 64-graph request scopes. Both arms completed fresh real64 and whole Tika/Hive/Kotlin readback, with seven JVM receipts each under 4 GiB and unchanged zero OOM counts. Hosted build CPU is unavailable on both arms because dedicated cgroup creation was not permitted; it is not zero or a resource pass. All timings remain report-only. Evidence is `/private/tmp/graphite-356-benchmark-ci/verification.json`; raw archive SHA-256 is `02a2524d5d7d42ff03da610ed69186d81e369dab73a98e89c14525e9e10f46bb`.

## Follow-up: system impact target type

A static audit found that the profile-aware `system_impact` boundary accepted any reference present in the decoded view as its handler. A readable SystemView or ServiceRevision could therefore produce a successful impact result. The boundary now requires the exact static-route Handler definition before invoking the generic resolver; existing reference checks still enforce existence. It does not require that the handler have an observed provider in the target service. New HTTP/MCP cases reject the two readable wrong types and preserve a known handler with no provider in the selected service, including unresolved coverage instead of a false exact zero. The [current Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46379239260) subsequently passed. Its logs explicitly show both new HTTP/MCP tests and the two existing system API tests executing successfully. The workflow also passed 1,042 HTTP comparisons and 39 MCP checks across three graphs. This closes this correctness gap, not the outstanding resource/latency requirements. Raw log: `/private/tmp/graphite-cde-rust-ci.log`, SHA-256 `53ac919625de97955dc7669ab3853e178b6b715c0ff9bd117f29a9c14605c507`.

## Current native resource and latency result

The original-protocol a65→`cde07c1b` 64-graph pair passed all eight correctness/coverage/OOM checks, with 9,218 independently verified complete responses and 73 exact query-response pairs. All 3,535 pre/post seals matched. Loading CPU was 23.31→24.21 s (+0.90 s), first-use CPU 1.33→1.79 s (+0.46 s), and C4 pressure CPU 8.56→8.27 s (-0.29 s). First-use CPU exceeds its 5% limit; the other CPU windows and all three RSS windows satisfy their independent limits. C4 p50 increased in 37 cases and p95 in 32; the largest C4 p95 increase was 3.558823→22.867182 ms (+19.308359 ms) for broad-all-64/global-wide-four-properties. All samples and independently recomputed percentiles remain in `/private/tmp/graphite-a65-cde07c1b-explicit-native/`. This is a failed performance acceptance result, not an additional correctness gap or a reason to relax limits. The [optimization record](cross-graph-cypher-optimization-attempts.md) retains the complete boundaries, background-load observations, page-state diagnosis and resource measurements. Construction acceptance remains separate.

The [current hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46379239349) also passed all three jobs: seven frontend and eight native checks. Independent inspection verified 8,818 complete-body receipts (68 cases qualified for the original isolated phase), 73 exact query-response pairs and actual 64-graph request scope. Both arms completed fresh real64 and whole Tika/Hive/Kotlin readback with seven 4 GiB JVM receipts each and unchanged zero OOM counters. Base/trusted harness was `b372b054`, head `cde07c1b`. Hosted build CPU remains unavailable due cgroup permissions; timings are report-only. Evidence: `/private/tmp/graphite-cde-benchmark-ci/verification.json`; raw artifact SHA-256 `11906db9513010d82f5b9a4224e337b76b8e94774e1dae64dfc4b71c40a676a5`. This does not override the local resource/latency failure above.

## Attempt 061 native paired result

The `b372b054` driver paired accepted baseline `a65c8cb6` with candidate `b28e38e8`. Every query used all 64 graphs. Each arm ran the original 73 cases once at first use, twice for warmup, 20 times under four-way concurrency and 40 times in isolation. All eight correctness, scope and OOM checks passed. Independent verification matched 9,218 complete responses to their receipts, confirmed exact first-use responses for all 73 cases, reproduced all 584 per-case percentile values, and checked all six resource windows against raw CPU ticks and RSS readings. All 3,537 input seals passed before and after execution.

| Phase | CPU seconds, a65 → b28 (change) | Peak process RSS bytes, a65 → b28 (change) |
| --- | --- | --- |
| Load to registry readiness | 25.83 → 24.01 (−1.82, −7.05%) | 3,956,731,904 → 3,970,523,136 (+13,791,232, +0.35%) |
| First use | 1.31 → 1.75 (+0.44, +33.59%) | 5,140,205,568 → 5,141,127,168 (+921,600, +0.018%) |
| Four concurrent queries | 8.42 → 8.48 (+0.06, +0.71%) | 5,192,810,496 → 5,197,557,760 (+4,747,264, +0.091%) |

First-use CPU exceeded its independent 5% limit. User CPU rose from 1.23 to 1.64 s, and system CPU rose from 0.08 to 0.11 s. Registry readiness took 24,740.845 → 22,897.491 ms. Startup through consumption of all first-use bodies took 25,250.602 → 23,576.791 ms. Under concurrency, p50 was slower in 41 of 73 cases and p95 in 38. The largest p50 increase was `shape-traverse-filtered`, 15.968 → 23.286 ms (+7.318 ms). The largest p95 increase was `targeted/global-wide-class-pair`, 17.027 → 25.327 ms (+8.300 ms). In isolation, p50 was slower in 41 cases and p95 in 39.

**Decision.** Cumulative native performance acceptance failed. Attempt 061 remains under investigation. Its first-use user CPU excess over a65 was +0.41 s, the same as in the separate `cde07c1b` pair. The two runs used separate baseline observations and do not establish an incremental benefit. Build/save remains a separate acceptance boundary. Raw responses, per-case samples and host activity are retained in `/private/tmp/graphite-a65-b28e38e8-explicit-native/`. Archive SHA-256 is `519c1425fda31641bb1660cd653e7d430cb9e3053479cb3a02a6ff566b4702d0`.

### Crossed graph directories

A second run exchanged the two original 64-graph manifests. Their paths and hashes traded places, while each binary retained its original SHA-256, source tree and product identity. Combining the two runs gives one first-use CPU observation per cell.

| Binary | Original BASE64 directories | Original HEAD64 directories |
| --- | ---: | ---: |
| `a65c8cb6` | 1.31 s | 1.46 s |
| `b28e38e8` | 1.30 s | 1.75 s |

Both binaries used more CPU on HEAD64. Physical file placement, supplemental fact files, run timing and fixed arm order limit causal attribution. The crossed run verified all 3,537 input seals before and after execution, all 9,218 response receipts and 73 exact query pairs. Each binary’s 73 first-use response hashes also matched its original run. The original performance acceptance failure stands. Evidence is in `/private/tmp/graphite-a65-b28-crossed-inputs/`. Raw archive SHA-256 is `dda4439ab9e0bdfe97bc3ed649c837dcc091f3f9a26f6d0baf10a1d9c0439f9a`.

### Same binary with byte-identical graph files

The sealed `b28e38e8` binary read the original HEAD64 directories first, then 64 private directories. Each private directory hardlinked 23 legacy files from BASE64 and nine fact files from HEAD64. All 2,048 files matched their HEAD64 counterparts in length and SHA-256. First-use CPU went from 1.63 to 1.41 s (0.22 s less user CPU, system CPU unchanged), load CPU from 22.88 to 24.00 s, and pressure CPU from 8.49 to 8.31 s. This single fixed-order pair cannot isolate the effect of file placement from run order or cache state. Attempt 061 still has no verified performance gain, and cumulative performance acceptance remains open.

All 5,587 input seals passed before and after execution. All 9,218 complete-response receipts passed, and both arms matched the 73 formal query results across all 64 graphs. Creating the hardlinks increased the link count by one and changed `ctime` on 2,048 original files. The preparation archive SHA-256 is `d41a2a4237558a8dda0b185b5cd79c379a1af573b31ef4dad7b2633703167b6b`. The completed evidence archive SHA-256 is `0989f10c7cb1a44fe2ed7505dd815e8ff08e4f324a537b6b3a756fa173dc9343`.

### b28 hosted correctness and fixture execution gap

The [JVM workflow](https://github.com/johnsonlee/graphite/actions/runs/46389386813) and [Rust workflow](https://github.com/johnsonlee/graphite/actions/runs/46389386843) passed for `b28e38e8`. The actual merge checkout has the same tree as that candidate. Seven JVM modules executed tests and Detekt, with 33,331/33,331 covered lines; whole Tika/Hive/Kotlin correctness checks also executed. Rust logs confirm 1,042 HTTP comparisons, 39 MCP checks, both Handler regressions and real JVM/Rust portable-facts interchange. Evidence: `/private/tmp/graphite-b28-ci-evidence-summary.json`.

The new ordered-certificate tests appeared only in the ordinary unit-test stage, where their missing-fixture branch returns early. They were absent from the later persisted-fixture commands. This hosted pass therefore does not replace the earlier local fixture-backed proof. A follow-up workflow change runs the complete ordered-validation test module after checking the real graph file exists. Actionlint passed; execution of this new CI command remains pending. The existing CI graph has 48,846 nodes, but its CallSite count was not printed, so the tests' >1,024 CallSite precondition remains to be verified there. The b28 hosted benchmark has since completed; native and construction performance acceptance remains unresolved.

### Original 64-graph pair for `0434df9b`

The frozen release CLI and a65 ran the trusted b372 protocol once on the original BASE64 and HEAD64 manifests. Each of the 73 queries addressed all 64 graphs. All 73 response pairs matched exactly, all 9,218 complete-body receipts passed length and SHA-256 checks, and capacity and OOM checks passed. Independent verification reproduced 584 per-case quantiles and six CPU/RSS windows. The driver verified all 3,539 input seals before and after execution.

| Stage | CPU seconds, a65 → 0434 | Peak process RSS bytes, a65 → 0434 |
| --- | --- | --- |
| Load to registry readiness | 24.87 → 26.21 | 3,958,415,360 → 3,967,209,472 (+0.222%) |
| First use | 1.75 → 1.72 | 5,134,155,776 → 5,143,830,528 (+0.188%) |
| Pressure | 8.55 → 8.22 | 5,183,717,376 → 5,184,061,440 (+0.007%) |

**Cumulative native performance acceptance failed.** Loading CPU increased by 1.34 s (+5.388%), above the 5% limit. User CPU fell from 19.11 to 18.70 s while system CPU rose from 5.76 to 7.51 s. Registry readiness took 23,670.97 → 26,314.76 ms, and startup through complete first-use bodies took 24,386.89 → 26,980.19 ms. This comparison cannot attribute the loading difference to the proof change or establish an incremental gain over b28. The run recorded host background activity and used uncontrolled filesystem cache state.

Under four-way pressure, 40 cases were faster and 33 slower at p50, and 39 were faster and 34 slower at p95. Relationship histogram p95 went from 98.02 to 108.65 ms (+10.63 ms), and wide wrapped case-insensitive distinct from 50.39 to 57.06 ms (+6.67 ms). In isolated repeats, 43 cases were faster and 30 slower at p50, and 47 were faster and 26 slower at p95. The `shape-with-aggregate` p95 went from 45.39 to 69.36 ms (+23.97 ms). Construction and save were outside this pair. The complete evidence archive SHA-256 is `fc8f9bbb5ca8f75a37b431d2b1b4fb5e68c14b16e214e9a97bb378884f5e9f28`.

### Completed b28 hosted benchmark audit

The [b28 benchmark](https://github.com/johnsonlee/graphite/actions/runs/46389386782) passed all three jobs. Independent inspection verified 8,898 complete-body receipts (69 cases qualified for isolated repeats), 73 exact paired query results and actual 64-graph scope. Seven frontend and eight native checks passed; each arm had seven actual 4 GiB JVM shutdown receipts and completed whole Tika/Hive/Kotlin correctness checks. Source trees, product identities and all seven trusted overlays matched preparation. Base and harness were `b372b054`, distinct from the accepted a65 performance baseline. Build CPU is unavailable due cgroup permissions, and hosted timing is report-only. Evidence: `/private/tmp/graphite-b28-benchmark-ci/verification.json`; raw archive SHA-256 `bda73282cf2a1947f6b0a3971eeb1d1e1a2fe85692430cb96ea62d277a9bdfe5`. This does not validate the later 0434 CI or close local performance acceptance.

### First-use proof work on the same 64 graphs

In one instrumented four-concurrent-request execution of the 73 first-use queries on HEAD64, the ordered and scalar proof methods together performed 17,240,027 full record-framing checks on `b28e38e8` and 11,906,284 on `0434df9b` (5,333,743 fewer). Ordered full checks went from 12,188,113 to 7,100,826 and independent scalar checks from 5,051,914 to 4,805,458. Ordered prefix reads increased from 7,597,277 to 13,245,773. Full checks decreased on 41 graphs, were unchanged on 20 and increased on three. On 44 graphs the ordered proof published the scalar certificate first. All 60 scalar scans on the candidate counted toward its total, including the 40 whose result another proof had already published.

Both binaries returned all 73 expected responses, verified against the formal oracle (146 complete bodies). All 3,539 original input seals passed before and after execution. All proof events mapped to the 64 graphs with no overflow or incomplete attempt. Retain Attempt 062 for the verified reduction in full checks in these two methods during this execution. Instrumentation can affect scheduling. Incremental CPU and latency benefits remain unproven, and cumulative performance acceptance remains open. Raw evidence archive SHA-256 is `66fdbadeb6311873b2914ae701c3c3b76086e9f5c3635f9f0e9b4400083b4b8b`.

### Original 64-graph pair for `c0a17eaa`

The uninstrumented candidate and a65 ran the trusted b372 protocol once on the original HEAD64 and BASE64 graph directories respectively. All 73 query pairs matched exactly across the actual 64-graph scope. All 9,218 complete-response receipts passed length and SHA-256 checks, all 3,541 input seals passed before and after execution, and capacity and OOM checks passed. Independent verification reproduced 584 per-case percentiles and all six CPU/RSS measurements.

| Stage | CPU seconds, a65 → candidate (change) | Peak process RSS bytes, a65 → candidate (change) |
| --- | --- | --- |
| Load to registry readiness | 24.83 → 25.44 (+0.61 s, +2.46%) | 3,968,176,128 → 3,974,778,880 (+6,602,752 B, +0.166%) |
| First use | 1.75 → 1.69 (−0.06 s, −3.43%) | 5,143,482,368 → 5,153,882,112 (+10,399,744 B, +0.202%) |
| Pressure | 8.43 → 8.68 (+0.25 s, +2.97%) | 5,197,242,368 → 5,198,680,064 (+1,437,696 B, +0.028%) |

**All six native resource measurements met their individual 5% limits. Query latency acceptance failed.** Registry readiness took 24,377.51 → 25,028.02 ms, and startup through complete first-use bodies took 25,089.51 → 25,675.17 ms. Under four-way pressure, 29 cases were faster and 44 slower at p50, and 25 were faster and 48 slower at p95. Group-count p95 went from 89.88 to 110.03 ms (+20.15 ms), relationship histogram from 102.00 to 114.30 ms (+12.30 ms), and WITH aggregation from 101.14 to 108.50 ms (+7.36 ms). In isolated repeats across the same 64 graphs, 24 cases were faster and 49 slower at p50, and 35 were faster and 38 slower at p95. Traversal count had the largest isolated p95 increase, 34.99 → 36.44 ms (+1.45 ms).

This cumulative a65 comparison does not isolate Attempt 063's effect. Filesystem cache state was uncontrolled, and the run retained host background activity. Construction and save have a separate measurement boundary. Complete evidence archive SHA-256 is `3ddf5f44e1f7e12f3b0b003b832dd29af70730cec29476cd20f6767b55c7dac6`.

### Production build/save pair for `c0a17eaa` (Attempt328)

The trusted b372 frontend protocol ran once against accepted `a65c8cb6`, using the original baseline JMH jar and four sealed inputs. Both arms used guest JDK 17.0.21.1+2 and 4 GiB G1. All seven correctness/heap/coverage/OOM checks passed: fresh real64 production construction through usable save and mapped readback, plus whole Tika/Hive/Kotlin correctness checks. Each arm produced 15 valid 4 GiB shutdown receipts. Whole-JAR timings are not performance evidence.

| Real64 construction through usable save/readback | a65 | Candidate | Change |
| --- | --- | --- | --- |
| CPU seconds | 302.441468 | 366.517070 | +64.075602 s (+21.19%): fails 5% limit |
| Peak process RSS bytes | 4,023,689,216 | 3,745,009,664 | −278,679,552 B (−6.93%): within limit |
| Single-shot wall milliseconds | 237,189.889 | 280,997.543 | +43,807.654 ms (+18.47%); one sample per arm |

Both phase resource receipts are valid and cover setup through completed usable save and mapped verification. CPU includes the dedicated fork and descendants; RSS is the fork process peak. Lower RSS does not offset the CPU failure. This cumulative a65 comparison does not isolate Attempt328's benefit from the preceding candidate; no incremental gain or overall recovery is claimed. It supplies no query p50/p95 evidence.

Preflight checked the whole host and guest, and the run retained 74 process snapshots from before launch through termination, with a maximum 10.63 s interval. No competing benchmark/compiler was observed; ordinary host mediaanalysisd/coreaudiod/autopilot activity remained. Sampling does not prove continuous exclusivity, and filesystem cache state was uncontrolled. The task's completed idle Gradle daemon was verified and terminated before preflight; the unrelated long-running idle Graphite service was left untouched. No run was restarted or selected from retries.

Post-run checks verified the frozen clean source and all 28 consumed artifacts. Guest-built candidate jar SHA-256 is `90a33059d17b947707222507522b1bb7b54f594cb8797c33490f64695edcf4dd`; the host-built preparation artifact was not measured. Unit termination was confirmed with no remaining Java/frontend processes. Compact evidence and independent audit are in `/private/tmp/graphite-frontend328-run/`; compact archive SHA-256 is `6f19f39899468244701bfb36e302a8342d1fe55d989e1603e1a4a491f7069a63`. The complete run, including saved graphs, was relocated to `/private/tmp/graphite-frontend328-preserved/run/` to recover guest capacity. Independent source/destination inventories matched all 3,579 file lengths, SHA-256 values, modes and mtimes before the guest copy was removed; current native/frontend input references were checked to be outside it. Relocation and capacity receipts are in `/private/tmp/graphite-frontend328-preserved/`.

### Hosted verification at `c0a17eaa`

The [Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46400193534) and [JVM CI](https://github.com/johnsonlee/graphite/actions/runs/46400193595) passed for this revision. All 15 ordered-index tests ran with the persisted fixture. JVM coverage included all 9,750 webgraph lines.

The [completed benchmark](https://github.com/johnsonlee/graphite/actions/runs/46400193530) compared trusted b372 with c0. Independent artifact verification checked 8,898 complete response bodies and receipts, all 73 paired typed results and query identities, actual 64-graph scope, 568 per-case nearest-rank percentiles and six resource windows. All seven frontend and eight native checks passed, including three whole-JAR correctness cases and seven 4 GiB normal-shutdown receipts per arm; OOM counters were unchanged. Source trees, canonical product identities and seven trusted overlays matched the recorded revisions.

The evidence artifact SHA-256 is `2318eec0c350c4beb33fca822ac89f258d12c44a9fc38defc7f6fb1728f13cf7`; independent receipts are in `/private/tmp/graphite-c0-benchmark-ci/`. Hosted construction CPU is unavailable because cgroup access was denied. Hosted timings remain report-only and do not replace the a65 resource/latency acceptance above. At inspection, c0 had 13 successful checks, two skipped checks and GitHub CLEAN/MERGEABLE status; this does not establish final performance acceptance or cover later candidates.

### Original 64-graph native pair for `691c7734`

The frozen release CLI and a65 used the original HEAD64 and BASE64 directories and trusted b372 driver. All 73 paired query results matched across their actual 64-graph scope. All 9,218 complete-body receipts, 3,543 pre/post input seals, capacity and OOM checks passed. Independent verification reproduced 584 per-case percentiles and all six CPU/RSS measurements.

| Stage | CPU seconds, a65 → candidate | Peak process RSS bytes, a65 → candidate |
| --- | --- | --- |
| Registry readiness | 24.40 → 22.44 (−1.96 s, −8.03%) | 3,970,670,592 → 3,979,632,640 (+8,962,048 B, +0.226%) |
| First use | 1.50 → 1.56 (+0.06 s, +4.00%) | 5,146,394,624 → 5,148,614,656 (+2,220,032 B, +0.043%) |
| Pressure | 8.29 → 8.26 (−0.03 s, −0.36%) | 5,189,738,496 → 5,194,092,544 (+4,354,048 B, +0.084%) |

**All six resource measurements met their independent limits. Query latency acceptance failed.** Registry readiness took 23,409.19 → 21,673.23 ms, and startup through complete first-use bodies took 24,103.68 → 22,373.61 ms. Under four-way pressure, 34 cases were faster and 39 slower at each of p50 and p95. In isolated repeats, 17 were faster and 56 slower at p50, and 20 were faster and 53 slower at p95. The relationship histogram pressure p95 was 102.696 → 101.403 ms and group count was 101.128 → 101.150 ms. Isolated group-count p95 rose from 50.871 to 54.302 ms.

Two cases illustrate the remaining tails. For the broad four-property query, four-way p95 was 2.948 → 48.551 ms (+45.603 ms). One baseline request and two candidate requests exceeded 40 ms out of 20 repeats per arm. The second-slowest repeat determines p95 here. The maximum was 46.850 → 48.602 ms and isolated p95 was 0.757 → 0.756 ms. For WITH aggregation, four-way p95 was 86.682 → 98.052 ms (+11.370 ms) and isolated p95 was 65.628 → 65.638 ms. Response bodies were identical across all repeats in both arms for each case (42,038 and 45,026 bytes respectively). Other queries were in flight during the slow responses. Client receipts do not separate dispatch waits, engine work and serialization. The host recorded background activity and filesystem cache state was uncontrolled. This cumulative comparison cannot establish an incremental latency gain from Attempt 064. Complete evidence archive SHA-256 is `1ff44b6ffc4bf3b46568ac71c4ce0b3798ae43d096a6039b6d874590fe7b5fc2`.

### Hosted verification at `691c7734`

The [Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46405656630) and [JVM CI](https://github.com/johnsonlee/graphite/actions/runs/46405656706) passed. Their merge checkout `733f7105d907d8cd3f77f90868f65aeb47c954be` has the same tree as the candidate, `68b4aae4135a1ccff910df7077ca17c3c41d49db`. The persisted-fixture stage executed all 29 partition tests, including the new representative-order test and reverse-direction coverage, and all 15 ordered-validation tests. JVM coverage included all 9,753 webgraph lines. Successful hosted runs do not publish module test XML; no module test count is inferred from a separate local run.

The [completed benchmark](https://github.com/johnsonlee/graphite/actions/runs/46405656531) compared trusted b372 with 691. Independent verification checked 8,978 complete response bodies and receipts: 4,449 baseline and 4,529 candidate, including 2,760 and 2,840 isolated-repeat receipts respectively. All 73 paired typed results and query identities matched across the actual 64-graph request scope. The audit independently reproduced 572 per-case nearest-rank percentiles and six CPU/RSS resource windows. All seven frontend and eight native checks passed; each arm completed three whole-JAR correctness cases and seven 4 GiB normal-shutdown receipts, with unchanged OOM counters. Product trees, canonical identities and all seven trusted b372 overlays matched preparation.

Evidence is in `/private/tmp/graphite-691-benchmark-ci/verification.json` and `quantile-verification.json`; the evidence artifact SHA-256 is `bf8eb5dea1cf39593a9a4360885e931e23b503833911a8b78b844abae608af43`. Hosted build CPU remains unavailable because cgroup access was denied. Hosted timings are report-only, whole-JAR runs establish correctness only, and b372 is not the accepted a65 performance baseline. This success does not close the a65 query-latency or construction acceptance failures recorded above, nor establish acceptance for later candidates. At inspection, 691 had 13 successful checks, two skipped checks and GitHub CLEAN/MERGEABLE status.

For the later Attempt 065, workflow change `ed04353d` explicitly selects `scan::dense_prefix_tests` and `call_site_validity_tests` in the persisted-fixture stage. Actual hosted execution of these new commands is still pending; the 691 results above do not cover them.

### Construction correctness completion for `691c7734` (Attempt329)

The original matched a65/691 frontend run completed baseline real64 and all three whole-JAR cases, then candidate real64. Candidate Tika failed during save with `No space left on device`; Hive and Kotlin did not start. The whole-JAR helper creates temporary files on the guest root filesystem, which had only 389 MiB free after failure. Preflight had checked the data volume but omitted this required temporary filesystem. This preparation failure does not establish a product defect. The original suite remains failed, with candidate CPU/RSS unavailable at suite level. Its source and all 28 consumed artifact seals still matched.

A separate correctness-only completion reused the exact sealed 691 jar, guest JDK 17.0.21.1+2 and original heap guard with 4 GiB G1. It ran only Tika, Hive and Kotlin, using a fresh private temporary directory on the data volume after preserving and relocating the completed 327 run. All three cases completed production save/readback and their original golden counts, property/relationship/index queries, branch-definition and synthetic-identity checks. Six actual 4 GiB JVM shutdown receipts were valid; OOM counters did not increase. Pre/post source and all 28 artifact checks passed, and the original failed suite hash was unchanged. Neither baseline nor real64 was repeated, and no single-graph duration is performance evidence.

Both original real64 phase receipts separately report `executionValid:true`, `finished`, and no issues, covering setup through completed usable save and mapped verification. Independent audit reproduced CPU from the cgroup counters. These are retained matched-phase observations, not a replacement successful suite:

| Original real64 phase resource | a65 | 691 | Change |
| --- | --- | --- | --- |
| CPU seconds | 310.541382 | 355.790643 | +45.249261 s (+14.57%): exceeds 5% |
| Peak process RSS bytes | 3,996,315,648 | 4,373,872,640 | +377,556,992 B (+9.45%): exceeds 5% |

Both independent resource limits fail; supplementary correctness does not turn them into a performance pass. Raw phase wall duration was 239,706.877 → 279,710.818 ms (one observation per arm). No incremental benefit over the previous candidate is established by these separate a65 comparisons. Native query acceptance remains separate.

Failure evidence is `/private/tmp/graphite-frontend329-run/` (compact archive SHA-256 `e0d657497baadf9d81eecb08cd78e4d7ae8cc6e52173446dd441e982d87ca44c`); supplemental verification is `/private/tmp/graphite-frontend329-completion/verification.json` (archive SHA-256 `0a171d14dc5dc5f25d2fdb09c7b8e024fa9574e1b1f7a99b82372ed67f3a09d4`). A reused host preflight helper overwrote the original host preflight/disk-summary timestamps with supplemental checks and appended one process snapshot; the note at `/private/tmp/graphite-frontend329-completion/preflight-note.txt` records this limitation. Original guest logs, failed suite, compact archive and prior process snapshots were not changed. Filesystem cache and ordinary background activity remain uncontrolled; neither this receipt correction nor the temporary-filesystem change supports a performance attribution.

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

### Hosted Rust/JVM verification at `d5db8258`

[Rust CI](https://github.com/johnsonlee/graphite/actions/runs/46412757185) and [JVM CI](https://github.com/johnsonlee/graphite/actions/runs/46412756795) completed successfully. Both checked out merge `9727a0558dc7f974d6ceea37bf4f218465b26586`, whose tree `cff595f8f2e1a2b158a7aa660b6bf556224c04ad` exactly matches `d5db8258583f09e123618a132d74a36157f2cbe3`.

The later persisted-fixture stage explicitly supplied `GRAPHITE_INDEX_FIXTURE` and executed all five dense-prefix, two scalar-validity and 15 ordered-validation tests. This closes the pending hosted fixture-execution gap noted above; the early unit-test results alone did not establish that coverage. The Cypher library reported 419 passing tests, and HTTP parity and MCP checks reported 1,042 and 39 passes respectively. JVM coverage was 33,349/33,349 lines across seven modules, including 9,753/9,753 webgraph lines. All seven modules' test/Detekt tasks and three whole-JAR correctness cases completed. No hosted module test count is inferred from a local run, and whole-JAR timings remain correctness-only evidence.

Logs, source verification and hashes are recorded in `/private/tmp/graphite-d5-ci-evidence-summary.json`. At this update, [benchmark run 46412757237](https://github.com/johnsonlee/graphite/actions/runs/46412757237) is still in progress; its success and raw evidence have not been established. Rust/JVM success does not establish benchmark completion or close the separately recorded a65 performance acceptance failures.

### Concurrent ordered-proof observations during first use

A private diagnostic replayed the original 73 first-use queries at concurrency four on a65/BASE64, then on `7c5ac178`/HEAD64. Every request targeted all 64 graphs. At existing cancellation polls, each cold ordered-index validator observed whether another request had already validated the same graph and field. It continued its original scan and counted the remaining record reads.

| Arm and ordered field | Reader | Cold proofs | Lost publications | Observed positive at a poll | Record reads remaining when first observed |
| --- | --- | ---: | ---: | ---: | ---: |
| a65 `callee_class` | Full framing | 126 | 62 | 61 | 34,324 |
| 7c `callee_class` | Full framing | 65 | 30 | 30 | 551,405 |
| 7c `callee_class` | Prefix | 67 | 38 | 11 | 260,333 |

The `caller_class` and `callee_name` proofs each ran 64 times per arm with zero lost publications. On a65, five graphs had remaining reads when the positive proof was observed. On 7c, 24 observations on 23 graphs had **811,738 remaining reads** in total. Another 17 observations came during final membership or cancellation checks, after all reader calls. Of 63 cold scalar scans on 7c, 49 took the existing handoff, skipping 1,204,688 decodes. The actual decoder ran 3,746,571 times. All 64 a65 scalar scans ran to completion, totaling 5,051,914 decodes.

All 146 complete typed responses matched the corresponding formal oracles. All 3,545 input seals and source/binary identities passed before and after. An independent parser reconciled events with per-graph counts without overflow or missing events. The private patches added local counters and a bounded event buffer, with one metrics request after each arm's last body. This fixed-order execution shows an opportunity to reuse a completed ordered proof. The observations can change scheduling and cannot attribute the formal 0.41 s first-use CPU increase or establish a latency gain. Patches, protocol, `independent-audit.json` and raw evidence are in `/private/tmp/graphite-proof-opportunity-7c/`. The raw archive SHA-256 is `1801fe52912f48b89cd353d6a4a7affd9f22f2b6cc95f3af552b21fac6d05057`.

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

### Completed d5 hosted benchmark audit

[Benchmark run 46412757237](https://github.com/johnsonlee/graphite/actions/runs/46412757237) subsequently completed successfully. Independent inspection verified 8,898 complete response bodies and receipts (4,449 per arm), all 73 exact paired typed results and query identities, and actual 64-graph request scope. Each arm selected 69 cases for 40 isolated repeats, producing 2,760 isolated receipts. The audit reproduced 568 per-case nearest-rank percentiles and six CPU/RSS windows from the raw samples and process counters.

All seven frontend and eight native checks passed. Each arm completed fresh real64 construction/save/readback, three whole-JAR correctness cases and seven 4 GiB normal-shutdown receipts; OOM counters were unchanged. Product trees, canonical identities and all seven trusted overlays matched preparation: base and harness `b372b054913f93a752481f2a2806d4464a2d5b0d`, head `d5db8258583f09e123618a132d74a36157f2cbe3`, head tree `cff595f8f2e1a2b158a7aa660b6bf556224c04ad`.

Independent evidence is in `/private/tmp/graphite-d5-benchmark-ci/verification.json` and `quantile-verification.json`; the evidence artifact SHA-256 is `a7aaabf7462147fa8f56b9588bff664373a62d83961f61a09850c321f2445122`. Hosted build CPU remains unavailable because cgroup access was denied, not zero. Timings are report-only, and whole-JAR runs provide correctness evidence only. These d5 results neither cover the later `78c2364a` candidate nor replace the separately required a65 performance acceptance.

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

### Completed 78c hosted benchmark audit

The historical [78c benchmark](https://github.com/johnsonlee/graphite/actions/runs/46418616428) passed. Independent inspection verified 8,898 complete response bodies and receipts, all 73 exact paired typed results and query identities, actual 64-graph scope, 568 nearest-rank percentiles and six CPU/RSS windows. Each arm contributed 4,449 receipts, including 2,760 isolated repeats across 69 cases. All seven frontend and eight native checks passed; each arm completed three whole-JAR correctness cases and seven 4 GiB normal-shutdown receipts, with unchanged OOM counters.

Base and trusted harness were `b372b054913f93a752481f2a2806d4464a2d5b0d`; product head was `78c2364a231713724c71d93f404f2d95f7e4018a`, tree `32887ddcc288481abb63e901a63d72ed4cc25deb`. Canonical product identities and all seven overlays matched preparation. Evidence is in `/private/tmp/graphite-78c-benchmark-ci/verification.json` and `quantile-verification.json`; artifact SHA-256 is `7df90344faf6625746d6b978938d2c05538858fd2b68a0958977810e08eaa24c`.

Hosted build CPU remains unavailable due cgroup permissions. Timings remain report-only, whole-JAR observations establish correctness only, and this b372 comparison does not replace a65 performance acceptance. These results apply to historical 78c, not the subsequently published `9a0ef380` head of #238; no passing CI or acceptance result for that newer head is asserted here.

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

### 9a Linux Apple bootstrap failure and pending repair

The Linux Apple job for `9a0ef380` failed before Java/Swift setup or product compilation on both [attempt 1](https://github.com/johnsonlee/graphite/actions/runs/46424408062/attempts/1) and [attempt 2](https://github.com/johnsonlee/graphite/actions/runs/46424408062/attempts/2). Official Ubuntu HTTP repositories could not be reached; `apt-get update` continued with warnings and installation then reported unavailable packages. Neither attempt establishes Linux Apple correctness. The macOS job passed; the dependent Xcode graph job was skipped. Original logs are retained in `/private/tmp/graphite-9a-apple-ci/failed-job.log` and `failed-job-attempt2.log`.

Commit `65536f49` changes only official Ubuntu repository URLs to HTTPS, preserves suites/components/signature configuration, makes index errors fail the step, and adds three bounded acquisition retries. Shell syntax and offline source-rewrite/error-propagation checks passed (`/private/tmp/graphite-apple-bootstrap-fix/receipt.json`). The container's APT HTTPS trust/network path has not been exercised by this repair; successful hosted execution remains required. Other healthy workflows are retained rather than restarted by a documentation-only push.

### Completed 9a Rust and JVM CI evidence

[Rust run 46424407987](https://github.com/johnsonlee/graphite/actions/runs/46424407987) and [JVM run 46424407785](https://github.com/johnsonlee/graphite/actions/runs/46424407785) passed for `9a0ef380b67d6cd3db4e276fb2443c5e6fd727d6`. Their checkout was merge `58cf68067ba8aaf979118c89772416e834357940`; its tree `60c87e7f64ee1bc90a2a26dc28effd7c5566c142` equals the product head tree. Rust executed 423 Cypher and 231 storage library tests. The later persisted-fixture stage, with `GRAPHITE_INDEX_FIXTURE` set, executed 18 ordered-certificate, two scalar-validity, five dense-prefix and ten bounded-group tests. It also explicitly selected and passed `ordered_handoff_preserves_direct_and_inherited_work_budget_checkpoints`: this verifies the proof-reuse budget behavior separately from the existing bounded-group budget test.

HTTP differential checks passed 1,042 cases, retaining the documented exclusion of 20 rows with the baseline's internal `single` graphId placeholder; MCP passed 39 checks over three graphs. The JVM coverage gate reported 33,349/33,349 lines across seven modules: core 4,305; cypher 6,792; explore 5,504; ir 239; query 436; sootup 6,320; webgraph 9,753. These counts come from the executed coverage gate, not inferred test counts. Exact logs, hashes and source verification are retained in `/private/tmp/graphite-9a-ci-evidence-summary.json`.

This evidence applies to historical 9a, not later commits. At this update benchmark run `46424407811` remained active, and the Linux Apple failure above remained unresolved by hosted execution. Rust/JVM success does not mean all CI or a65 performance acceptance passed. No healthy job was rerun for this audit.

### Work counted for the warmed wrapped DISTINCT query

Private builds of a65 and `26b87f7a` ran the original 73 first-use and 146 warmup requests at concurrency four against BASE64 and HEAD64 respectively. Each then ran one `dense/global-wide-wrapped-case-insensitive-distinct` request across all 64 graphs without competing queries. Counters covered only that fourth exact occurrence (trace 219). The earlier three occurrences supplied response checks.

Both arms counted the same work. The first pass opened one observed CallSite stream on `fixture-android-00`. Its first refill filtered 65,536 candidate IDs and found 15,702 hits. After it handed 262 hits to DISTINCT, the query had 201 unique tuples, including the extra probe row for `LIMIT 200`, and stopped with the stream unexhausted. **15,440 filtered hits remained undelivered.** The trace did not record the raw input position of the 262nd hit, so subtracting 262 from 65,536 cannot quantify avoidable reads. Preparation was unobserved for the other 63 graphs in this pass. The baseline reported an initial requested size of 256 and had no dense-mode marker. The candidate reported 65,536, dense mode, no small-prefix mode and a positive scalar certificate observed after the size decision. Both actually filtered 65,536 candidates.

The second pass used 23 caller-class values to complete provenance for the 201 selected tuples. It swept 64 sources, of which 62 explicitly had an empty stream. The two nonempty streams exhausted 873 inputs from `fixture-android-00` and 12 from `fixture-tika-00`. All 885 were projected and 274 matched a selected tuple. This accounts separately for the bounded first pass and the completed provenance pass.

All 440 complete typed responses matched their respective formal oracles. All 3,553 original input seals and the private source, binary and driver identities passed before and after. Each arm had exactly one completed trace without overflow. An offline decode reproduced the per-source counts. This one warmed observation identifies unconsumed work on both versions. It cannot establish the cause of a C4 latency tail, first-use CPU or a future optimization's timing effect. The patches, per-source counts and raw archive are under `/private/tmp/graphite-distinct-workcount-26b/`. Raw archive SHA-256 is `fcbcbbd880703123d193f38cef2675e601c91ba74a22cd5ca90d61e7ad32d147`.

### Completed 9a hosted benchmark audit

[Run 46424407811](https://github.com/johnsonlee/graphite/actions/runs/46424407811) completed successfully for historical head `9a0ef380b67d6cd3db4e276fb2443c5e6fd727d6`, tree `60c87e7f64ee1bc90a2a26dc28effd7c5566c142`, against base and trusted harness `b372b054913f93a752481f2a2806d4464a2d5b0d`. Independent verification matched canonical identities and all seven overlays, checked 8,858 complete response receipts and 73 exact paired results over actual 64-graph scopes, recomputed 566 nearest-rank percentiles and verified six resource windows. Isolated sampling covered 68 baseline and 69 candidate cases, each with 40 samples; both arms retained 73 first-use, 146 warmup, 1,460 pressure and ten capacity receipts.

All seven frontend and eight native checks passed. Each arm retained seven normal-shutdown 4 GiB heap receipts and three matching whole-JAR correctness results; OOM counters were unchanged. Evidence is in `/private/tmp/graphite-9a-benchmark-ci/verification.json` and `quantile-verification.json`. Raw artifact SHA-256 is `9e7cb3e1b19dd29514cabe3df1efce15cd671cf43e56ae540085a80138823d07`; workflow log SHA-256 is `99b0f0856425bea12d1902dd03d0e68d4f7011f14ed6234d9e9a0f025f7eda84`. Hosted build CPU remains unavailable, not zero. Timings are report-only; whole-JAR observations are correctness only. This historical result neither covers the later `9f61056d` head, whose CI was active at this update, nor establishes a65 performance acceptance or closes the separately documented P5 corruption defect.

### Hosted Apple bootstrap verification for 9f61056d

[Run 46433352996](https://github.com/johnsonlee/graphite/actions/runs/46433352996) completed successfully for `9f61056d162c21d67abe7f5711f14068449400db`, including Linux Apple, macOS Apple and the dependent Xcode graph job. The raw log confirms package acquisition from the official Ubuntu HTTPS endpoints, successful product compilation and the AcmeApp import/query consumer. This exercises the trust/network path that the offline `65536f49` checks could not prove; the earlier two failed attempts remain historical failures. The retained log is `/private/tmp/graphite-9f-ci-evidence/apple.log`, SHA-256 `1cb0887f5e091092fd5ff53c56a0abde11b6a587ef7dfcbea24b30191042cc5d`. This result does not cover the subsequent uncommitted P5 corrections or establish performance acceptance.

### P5 checked-node storage foundation

The checked-node storage foundation passed five focused integrity tests, all 237 storage library tests and all-target Clippy. The focused checks cover legacy aliases/count interpretation, large values and literal fallback, exact-frame corruption/string/reference errors, selected-kind index integrity, and cancellation with retry. This validates storage only; Cypher, HTTP and JVM integration remain unverified. The first Clippy attempt failed on two constant-width chunk iterators and is retained; the final code uses `as_chunks::<8>()`. Root independently matched all eleven final source hashes and six evidence hashes and inspected the test results in `/private/tmp/graphite-p5-storage/receipt.json` and `check.log` (SHA-256 `8d8581e6557a543e593b2c3506af8c390ec14da48ac877e78bf77a5d59d77067`). Thirty fixture seals matched before and after validation. No performance run or acceptance is claimed.

### Published 9f61056d benchmark correctness audit

[Run 46433352989](https://github.com/johnsonlee/graphite/actions/runs/46433352989) and its regression gate completed successfully. A separate audit verified 8,978 complete response bodies against their receipts, all 73 exact base/head query pairs with actual 64-graph scope, 572 nearest-rank quantiles and six resource windows. It also checked seven normal-shutdown 4 GiB heap receipts and three matching whole-JAR correctness records per arm, with unchanged OOM counters. Raw evidence artifact `15389046324` matches the GitHub digest `07f1e005bca939a76be81908c98a47268f7bd5040ded2cc51221e536b65db881`; the audit is retained in `/private/tmp/graphite-9f-benchmark-ci/verification.json`. The audit also independently matched both Git source trees, canonical product identities, seven trusted overlays per arm and the fixture identities. Consumed binary bytes are not included in the archive for an independent rehash. The hosted comparison uses target base `b372b054`, not the accepted pre-regression `a65c8cb6`; timings remain report-only and whole-JAR runs are correctness checks. This evidence covers published `9f61056d`, not the subsequent P5 changes in progress.

### JVM P5 focused integration evidence

The sealed 29-file JVM snapshot in `/private/tmp/graphite-jvm-node-read-review/source-v3.json` passed seven webgraph tests and three real HTTP tests under 4 GiB, with no failures or skips. Production core, Cypher, webgraph and Explore code compiled. The tests cover exact record boundaries, aliases and absent lookups, malformed records and dangling relationships before filtering/count/LIMIT, distinct 500/422 responses, valid scalar value 42, and cancellation/retry. A handcrafted wire test checks iterative deep-value decoding. An actual 2,048-level value survives save → eager reopen → resave → mapped reopen with exact leaf type, sibling order, repeated sublists, empty string and null preserved. Root independently checked both XML reports, all 29 snapshot hashes and the completed log hash `8db3c5e35f75d9af624337a201bc5ae4e6c9b71e576426b6cbfb2e78b5cfd836`; the receipt is `focused-receipt.json` in the same directory. This is focused correctness evidence, not the full module suite or performance acceptance. The subsequently added direct-writer cycle/shared-list test is not covered by this run and remains pending.

### JVM P5 full-v4: failed acceptance retained

The first four-module run completed 2,849 tests: core 586 and Cypher 1,442 passed; webgraph had 12 failures among 549 tests and Explore had two among 272. All eight focused storage cases and three focused HTTP cases passed, but that does not establish compatibility. Full-suite failures expose added admission work consuming the established query budget and rejection of valid repeated-ID occurrence semantics. Two historical malformed-field expectations also require explicit compatibility review rather than a blanket assertion change. Three modules failed Detekt. The fresh coverage reports show core 4,305/4,307 and Cypher 6,800/6,841 covered lines; stale webgraph or missing Explore reports are not coverage evidence. Root independently checked every XML hash and the test/failure totals against `/private/tmp/graphite-jvm-node-read-review/full-v4/audit.json`. The original failed run is retained; subsequent source corrections are unverified until their own gates pass.

### JVM v5.1 focused recovery, full acceptance still pending

The frozen v5.1 run passed 1 core, 42 webgraph and 13 Explore cases. Root independently matched every passing case to its XML and found all 14 v4 failed case names in the successful results. Existing budget, cancellation, duplicate-ID and projection assertions remain intact. Two direct materializer assertions intentionally changed only the exception type from `IndexOutOfBoundsException` to `GraphIntegrityException`; their surrounding raw-projection and ID-predicate behavior still passes. This is an explicit malformed-input error-classification correction, not removal of those checks. The new Cypher contract class failed test compilation on four nullable generic assertions; corrections are prepared but untested. Therefore the run still exited unsuccessfully and does not establish full-suite or coverage acceptance. Evidence is in `/private/tmp/graphite-jvm-node-read-review/focus-v5.1/verified.json` and its preserved XML/logs, bound to manifest SHA-256 `033264380df662bd5e580a447f33e7e62ba4b9003d84a47ddfaed8968b1c2b8c`. Later proof-cache and OpenAPI changes are outside this snapshot.

### JVM v6/v6.1 focused contract closure

Frozen v6 passed core 1, webgraph 44 and Explore 14 cases, including the generated/captured OpenAPI contract. Its only failing case was a new Cypher test assuming LIMIT 0 consumed one legacy work unit over two candidates. The unchanged delegate baseline consumes exactly two; the corrected test asserts that count, empty rows and full diagnostics equality. v6.1 reran the complete seven-case Cypher class successfully. Root independently verified the preserved XML: 13 expected classes and 66 distinct passing cases with no skips, and compared the source manifests to confirm the sole v6→v6.1 change was that test file. This composes focused evidence across the two snapshots; v6 itself remains a failed run. Evidence resides in `/private/tmp/graphite-jvm-node-read-review/focus-v6/verified.json` and `focus-v6.1/verified.json`. Full four-module tests, Detekt and complete coverage remain required.

### JVM full-v6.1: tests passed, lint and coverage gates failed

The complete four-module run passed all 2,862 tests with no failures or skips: core 587, Cypher 1,449, webgraph 552 and Explore 274. Root checked the 291 preserved test XML reports. Core and Cypher reached full line coverage (4,307 and 6,870 lines); webgraph missed four lines and Explore missed two. Detekt still reported one Cypher, two webgraph and six Explore findings. The run therefore exited unsuccessfully. The subsequent corrections remove unused defaults, test real invalid-index and direct-node HTTP error paths, and address lint without suppressions or relaxed gates. Their validation is separate from this result. Evidence: `/private/tmp/graphite-jvm-node-read-review/full-v6.1/verified.json`. This is correctness evidence only; multi-graph performance acceptance remains outstanding.

### JVM full-v7: full tests and coverage recovered

The next frozen run passed all 2,863 tests (core 587, Cypher 1,449, webgraph 553, Explore 274), with no failures or skips. All four modules reached 100% line coverage: 4,307 / 6,871 / 10,121 / 5,534 lines. The unchanged core coverage report was reused; the other three were regenerated. Root independently checked test XML totals, all 294 archived artifact hashes and the three regenerated coverage counters. Three modules passed Detekt; Explore retained one OpenAPI line-length finding, so the original run remains an overall failure. A subsequent expression-preserving line wrap still requires its focused lint/contract checks. Evidence: `/private/tmp/graphite-jvm-node-read-review/full-v7/receipt.json`, source manifest SHA-256 `7325f0b1e45f3ce61c5afafe1efe44be6332932d61a1362bb7548808925b8885`. Rust closure and representative multi-graph performance acceptance are separate outstanding requirements.

### JVM v7.1: remaining local lint and API contract checks passed

The only source change from full-v7 is an expression-preserving line wrap in `OpenApiSpecBuilder.kt`. Explore Detekt and the exact OpenAPI contract test passed; the latter compares request and 429 contracts for six common Cypher operations. This composes the full-v7 test/coverage evidence with the focused v7.1 checks, rather than claiming another full-suite run. The 42-file source manifest is `edf8815e2fc71e88da82795b36e372e05ea5551804fb8a22f5942dff82eaa03a`; the receipt is `/private/tmp/graphite-jvm-node-read-review/closure-v7.1/receipt.json`. JVM local correctness, line coverage and lint gates are now satisfied for this snapshot. Rust correctness, published CI for the eventual commit, and cumulative performance acceptance remain separate requirements.

### Rust P5 local closure after occurrence-fixture repairs

The retained first query run passed 430 tests and failed six; its failures are not erased by the later result. Repairs distinguish deliberately malformed original inventories from valid rebuilt subsets, remove stale sidecars, and retain exact ordering, multiplicity and graph-attribution assertions. The final sealed run passed all 436 Cypher tests, 173 Explore tests, 143 CLI unit tests and 37 exercised CLI integration tests, plus all-target Clippy for storage/Cypher/Explore/CLI. Four affected test modules also passed 31 focused cases. The unchanged storage snapshot retains its 248-test and Clippy evidence. One additional CLI integration test reported success through an early return because `GRAPHITE_SOOTUP_FACT_FIXTURE` was unset; it is not counted as exercised and requires a real producer handoff.

Root verified the final source manifest, archive and log hashes and matched all 78 changed code/test/generator files against the combined Rust/JVM source seals. Rust evidence is `/private/tmp/graphite-p5-query-repair6/receipt.json`, source manifest SHA-256 `8f99b7e75ba629a275f1f7213ead47ae7b5d0009dca33948512f0a7ceb06c5a3`, log SHA-256 `dc62428efb5a5c660d30aa090c2fd00a343b3cd7f3dac5565235e97379c28eb3`. The run checked 30 fixture seals before and after execution. These local gates do not establish whole-product cross-language acceptance, hosted CI for the resulting commit, or representative multi-graph performance recovery.

### Actual JVM producer to Rust CLI handoff

The previously unexercised producer integration now passes with a fresh JVM graph. `ProducerSchemaBuildTest.nativeAndUnfamiliarFamiliesSurviveActualBuildAndBothBuilders` actually ran against the current sealed JVM source, exercising the production SootUp build and extension service loading. The existing Rust integration executable then consumed its 31 sealed files through the real CLI and verified the unfamiliar `VisibleClass`, its context reference, the class descriptor and both overloaded method headers. All 31 fixture and 39 Rust source seals matched before and after; neither a skipped test nor a substituted fixture is counted. Producer evidence is `/private/tmp/graphite-jvm-node-read-review/producer-v7.1/receipt.json`; consumer evidence is `/private/tmp/graphite-p5-jvm-consumer/receipt.json`, log SHA-256 `1d048de6e8746d77d65ff1712d28b434ff7a1239a3854f1155d844dc329ed3f7`. This closes that specific early-return gap, not whole-product or performance acceptance.

### 294f real64: integrity-budget availability failure

The exact `294f301f` release passed 14 HTTP checks against the retained valid/malformed 300-CallSite fixtures: valid responses matched their original typed JSON, while six ordinary Cypher queries rejected the malformed record with `500 cypher_integrity_failed` and strict facts returned `500 facts_integrity_failed`, without partial successful results. Release preparation first stopped on an obsolete assumption that the Cargo cache had one binary fingerprint; the failure was retained, and the completed ELF was uniquely matched by device/inode to its hashed output before sealing. No measurement preceded that correction.

The subsequent matched a65/real64 run failed availability in the candidate's first four concurrent requests. Each selected the same 64 graphs and returned zero rows successfully on a65. Candidate `zero/global-wide-four-properties`, `zero/global-wide-name-pair` and `zero/global-wide-caller-class` returned complete HTTP 429 responses with `cypher_integrity_budget_exceeded` at the unchanged 100,000,000-checkpoint cap. `zero/global-wide-class-pair` closed before a complete response; it is a transport failure, not a fourth observed 429. The protocol stopped without candidate warmup, pressure, isolated or capacity results. All 4,609 baseline responses and four candidate attempts remain retained. Candidate resource windows are marked invalid, so neither query latency nor resource recovery can be established. Cgroup OOM counters stayed zero. The run does not justify raising the cap or weakening required-domain validation.

Evidence: `/private/tmp/graphite-a65-294f301f-explicit-native/failure-audit.json`; raw archive SHA-256 `73a0ec56249170c67055c864b5e5b0a6efb381c3cd40f7f0e1fa6d0467036a83`. The input inventory contains 19,438,099 physical nodes and 5,051,914 CallSites. Source inspection identifies repeated reference-target framing as removable work, but the failed receipts do not attribute checkpoint counts to individual loops or graph positions; no causal performance claim follows from that inspection.

### Downstream CI classification and fixture selection correction

Hosted `294f301f` TCK compilation and both Rust platform checks stopped because the probe's exhaustive `CypherError` match omitted the three new variants. The corrected probe explicitly reports integrity, unsupported-data and integrity-budget failures without inventing standard TCK diagnostics. Its 13 tests and all-target package Clippy pass on frozen `294f301f` plus only that file; root verified the source and eight evidence hashes in `/private/tmp/graphite-294f-tck-fix/receipt.json`. This does not claim execution of the official scenario corpus. The initial offline dependency-cache miss and failed hosted logs remain retained.

The Rust workflow's real-fixture stage now runs the full Cypher library once instead of twelve fragmented selections. This includes the repaired fixture-dependent modules that otherwise return early in the initial fixture-free unit run. Existing storage/CLI/Explore and prior type-fixture checks remain. YAML and shell syntax checks pass; the equivalent full library invocation already exercised all 436 tests locally, but the workflow change itself awaits hosted execution.

### 294f hosted completion and feedback gap

The published `294f301f` JVM, Apple and JavaScript workflows completed successfully. Rust/TCK failed at the previously identified exhaustive error match. The hosted benchmark completed both frontend arms' real64 and Tika/Hive/Kotlin correctness/readback and 4 GiB gates, then failed candidate native execution. Targeted raw-artifact inspection confirmed two complete `cypher_integrity_budget_exceeded` responses at 100,000,000 checks; two other requests closed during the aborted run and later capacity verification did not execute. This is the same availability blocker observed locally, not performance recovery. Evidence: `/private/tmp/graphite-294f-ci/benchmark-failure-summary.json`; raw artifact SHA-256 `3465c3629b56380637ce7e5b1a2162dbb06d2c2adea3311380917fc96d018220`. This targeted failure diagnosis is not a full raw-evidence correctness audit.

At the 30-minute feedback boundary the job was still active, the REST log endpoint returned 404, and the live browser log exposed only four build-preparation lines. Child logs were redirected to files until final artifact upload. The next workflow adds a bounded observer of only the two fixed JMH stdout files, forwarding actual benchmark/corpus markers with arm attribution. It does not change the trusted measurement controller or add probes. Its small polling/IO cost means hosted timings remain report-only. The active old run was preserved throughout.

### 09836165 hosted TCK and observer verification

The Cypher TCK workflow [46464022462](https://github.com/johnsonlee/graphite/actions/runs/46464022462) completed successfully on `09836165`, closing the previous probe-compilation blocker for this revision. This hosted result supplements the local 13-test probe receipt; it does not establish native real64 availability or performance. The new observer smoke step and its complete harness job [142007647030](https://github.com/johnsonlee/graphite/actions/runs/46464022667/job/142007647030) also passed. The complete Rust workflow [46464022574](https://github.com/johnsonlee/graphite/actions/runs/46464022574) subsequently passed, including the real-fixture Cypher library and interoperability stages. The JVM workflow [46464022291](https://github.com/johnsonlee/graphite/actions/runs/46464022291) also passed. The paired benchmark remained in progress at the latest inspection; no success is inferred for that unfinished check. The workflow was preserved rather than restarted for this evidence update.

The live log of benchmark job `142008361488` at 2026-11-30 16:58 UTC exposed the actual base-arm real64, whole-Tika and whole-Hive benchmark markers. This verifies the observer relays real frontend stages in the hosted run, beyond its synthetic workflow smoke. The markers identify stages entered, not successful correctness results or performance acceptance; the candidate native phase had no visible result at that inspection.

### 09836165 hosted availability failure

The completed benchmark [46464022667](https://github.com/johnsonlee/graphite/actions/runs/46464022667) failed. Root independently read all four candidate receipts and bodies: two complete HTTP 429 responses contain `cypher_integrity_budget_exceeded` and `maxIntegrityChecks: 100000000`; the other two have unknown HTTP status, incomplete responses and zero body bytes. Matching baseline requests returned HTTP 200 and zero rows. The baseline is `b372b054`, not the accepted performance baseline `a65`.

The retained artifact audit verifies the lengths and SHA-256 hashes of 4,409 baseline receipts and four candidate attempts. Both frontend arms completed real64 and the three whole-JAR cases under 4 GiB; OOM counters did not increase. All three candidate native resource windows have `executionValid: false`; subsequent candidate phases did not execute. This proves availability remains unresolved after Attempt 071, not the absence of every incremental benefit or a performance verdict for Attempt 072. Evidence: `/private/tmp/graphite-09836165-ci/audit.json`; raw artifact SHA-256 `4f6c5b66f02de027fddd7587ec475dd9284e7902052f2a93548b7a5e162a5e44`.

### Attempt 072 correctness and adoption

The semantic-proof reuse candidate passed [Rust CI 46470860250](https://github.com/johnsonlee/graphite/actions/runs/46470860250) on temporary commit `15f76cc8`: real-fixture storage 256 and Cypher 436, including all 20 checked-node cases; Linux Clippy, interoperability and Kotlin/Rust differential; and Windows Check/no-clobber. Root verified the source files and extracted test lines against the complete logs. The main PR adopts those exact product files and the tested full-storage command, excluding the temporary push trigger. Two earlier test failures remain in Attempt 072's history. Evidence: `/private/tmp/graphite-attempt072-push-15f7/receipt.json`, SHA-256 `cf3a0efe665916c1c2fe5aa34d30b958051275bd340cf665c35a7c5865a6b32b`.

This establishes correctness coverage for the candidate, not real64 availability or resource/latency acceptance. The next benchmark must exercise the new head. The protocol's C4 first-use phase and warmed C1 phase do not establish standalone cold-request availability. The earlier failure and all unresolved performance constraints remain open.

### b295 hosted Rust verification

[Rust run 46476127987](https://github.com/johnsonlee/graphite/actions/runs/46476127987) passed both platforms. Its checked-out PR merge `214c6eb5` has the exact `b295f401` source tree, `083b08c7e16fe21751595bee71a11f5f8135ccd7`. The actual persisted-fixture stage passed all 256 storage and 436 Cypher tests, with no failures, ignored tests or filters. All 20 checked-node cases were matched individually to the original log. Dedicated type/portable-fact interoperability, Linux Clippy, Windows no-clobber publication, 1,042 HTTP differential cases and 39 MCP checks also passed. Root verified the receipt, six evidence hashes, source-tree identity and recorded results. Evidence: `/private/tmp/graphite-b295-ci/rust-receipt.json`, SHA-256 `c1c23d7c58ea595a16fca40ff1fca170845deebaf431e7242041115e1d86ca28`.

This validates the published Attempt 072 Rust dependency closure, not the separate Attempt 073 candidate or real64 availability/performance. JVM CI and the matched benchmark remain pending at this update. A separate fresh-process, single-request diagnostic over the same 64 graphs is prepared to check cold admission without concurrent proof sharing; it has not run and does not replace the representative performance protocol.

### b295 hosted JVM verification

[JVM run 46476127985](https://github.com/johnsonlee/graphite/actions/runs/46476127985) passed on the same PR merge tree as `b295f401`. Original logs show test and Detekt tasks for core, Cypher, Explore, IR, query, SootUp and webgraph. The coverage gate reports 100% line coverage in all seven modules (4,307 / 6,871 / 5,536 / 239 / 436 / 6,320 / 10,121 lines respectively). Hive, Kotlin compiler and Tika each report `CORRECTNESS_PASS` and a passed whole-JAR test with `-Xmx4g` and correctness-only mode. No total JUnit count or single-graph performance result is inferred. Root verified original evidence hashes, checkout identity, module task lines, coverage results and corpus result lines. Evidence: `/private/tmp/graphite-b295-ci/jvm-receipt.json`, SHA-256 `189e75fc86dbaa7c6836236a896d670accc62b7b3e86ce42c06f7ba3ef0aa0f4`. Ordinary hosted CI is now complete; the matched real64 benchmark remains running, and cumulative availability/resource/latency acceptance remains open.

### b295 real64 failure and Attempt 073 adoption

[Benchmark run 46476128022](https://github.com/johnsonlee/graphite/actions/runs/46476128022) failed on `b295f401`. Root independently read all four original candidate receipts and bodies: caller-class returned a complete HTTP 429 `cypher_integrity_budget_exceeded` at 100,000,000 checks; the other three requests have unknown status, incomplete responses and zero body bytes. All four matching `b372b054` baseline requests returned HTTP 200 and zero rows. Both frontend arms completed real64 and all three whole-JAR correctness cases under 4 GiB with unchanged OOM counters. The audit retained and checked 4,409 baseline receipts and four candidate attempts. All three candidate resource windows are invalid and later candidate phases did not execute. This is another availability failure, not an accepted-baseline performance result. Audit: `/private/tmp/graphite-b295-ci/benchmark/audit.json`, SHA-256 `7cdfd08a2997151c740f1c72dfc13b2f948b9fdb184a742e4baed3da9d11fb9f`; raw archive SHA-256 `8071f797cf3b9fadc1351f3aff1381417f1b189197949339081a8c0d0dcbf8a9`.

Attempt 073 is provisionally adopted for the next real64 check. Its exact storage files passed [Rust CI 46478681024](https://github.com/johnsonlee/graphite/actions/runs/46478681024), product `c3ffa390` and validation-only `dce8a4c6`: real-fixture storage 262, Cypher 436, all 26 checked-node cases, dedicated interoperability, Clippy, Windows, HTTP differential 1,042 and MCP 39 checks. Root verified the source bytes and original logs; receipt SHA-256 `51b390f2a96fc826b33a9c9b65cb4895cb5d925e0f0bfcc1e81b86006e8918c4` at `/private/tmp/graphite-attempt073-ci/receipt.json`. The temporary trigger is excluded. New-head hosted CI, real64 C4 availability, independent cold C1 admission and cumulative performance acceptance remain pending. No benefit or recovery is inferred from these correctness checks.

### d598 local real64 C4 availability diagnostic

The exact published `d598ca1d` tree `9f4bf6ea` was built as a separate release CLI (SHA-256 `a2c66852fedcbe66d190ac0c6e5b4d11ab374363e8205c551c1099f0f68e4625`). With the original sealed 64 graphs, four concurrent original requests and the unchanged 100,000,000 integrity-check budget, **all four returned complete HTTP 429 `cypher_integrity_budget_exceeded` responses**. Their 169-byte bodies have SHA-256 `1303abc0086b925c885d537c13e60ba2079e728cbcca74a2e5c4271ee95143ab`. This directly demonstrates that Attempt 073 has not restored this workload's availability.

The subsequent expression-only `RETURN 1 AS ok` recovery request passed. The runner omitted `--metrics`, so its permit observations received HTTP 404: the recorded `permitsReleased: false` values mean the observation was unavailable, not that permits leaked. Source/binary identity and all 3,555 input seals passed before and after execution. Two earlier runner preparation failures (graph-ID ordering comparison and an HTTP-module name collision) were retained; neither issued a query. The four product requests were not rerun to replace their failures.

Raw receipts, response bodies, identities and preparation failures are retained under `/private/tmp/graphite-d598-availability-evidence/`. Host background CPU activity was present; this is correctness/availability evidence only, not performance acceptance. Independent fresh-process cold admission and budget attribution remain pending.

The independent fresh-process cold C1 diagnostic has now completed on the same exact binary and 64 sealed graphs. Its sole original four-property query also returned the complete 169-byte HTTP 429 budget response above. Therefore concurrent proof competition is not necessary to reproduce the failure. This run enabled `--metrics` and verified the endpoint before issuing any query; active queries returned to zero after failure and after the successful expression-only recovery. All 3,555 seals and source/binary identities passed before and after. Evidence: `/private/tmp/graphite-d598-cold-c1-evidence/`. Cold refers to process proof state, not OS cache state; this remains availability evidence only. Budget attribution is the next step.

A private Layer 1 diagnostic based on exact `d598ca1d` plus patch `d68dd8ebab1a4de34514cec6bf10a131804c5d178ceaca620a0c055b2c93b188` attributes the four C4 failures to node-domain admission. For every request, the sum of per-graph counter deltas equals its final 100,000,000 count, with no unaccounted charges or trace overflow. Three stop at the 35th selected source (`fixture-kotlin-compiler-02`), and one at the 36th (`fixture-kotlin-compiler-03`), before query execution or relationship validation. All four responses remain complete 429 errors; metrics, recovery and input/source seals pass. Root independently checked the raw traces, response hashes, patch and four source hashes. Evidence: `/private/tmp/graphite-d598-budget-layer1-evidence/`. This instrumented observation does not identify the dominant loop within node admission and cannot establish performance or replace the uninstrumented availability failures. Finer phase attribution is pending.

The published d598 [hosted benchmark](https://github.com/johnsonlee/graphite/actions/runs/46484637470) also failed. Its caller-class request returned the complete 429 budget response; the other three receipts have no HTTP status and zero bytes. The trusted `b372b054` controller stops the server process group after the first failed worker, closing active sockets; this explains the observed fail-fast sequence but does not establish the three missing response statuses. All four matching baseline requests returned 200 with zero rows. Both frontend arms completed real64 and the three whole-JAR checks under 4 GiB; candidate later query phases did not execute. Raw artifact SHA-256: `fd7beb3cca55261cda1318f0086c718f00bd71baa269d1d3e9b3b368dba0e838`; audit: `/private/tmp/graphite-d598-ci/benchmark/audit.json`. No performance recovery follows from this failed run.
