# PR #229 acceptance matrix

One chain per subproblem of the original checklist: **reproducer → expected behavior →
regression tests committed in this PR → baseline result → candidate result → revisions and
raw evidence**. Where a subproblem is an architectural limitation rather than a defect, the
chain is a use-case acceptance test. What is not solved is stated as not solved.

- **Baseline:** `70f908c` (`main` at the time of review). Base binaries were built from a
  clean worktree of that commit: `cargo build -p graphite-cli` and
  `./gradlew :query:shadowJar :explore:shadowJar`.
- **Candidate:** the evidence files were produced with binaries built from `717b45e` (the product code of `39ae076`; the commit in between changes only the replay harness).
- **Raw evidence:** the `*.txt` files this document names, every one produced by one replay.
  The evidence and the replay harness are not part of the repository's tree: they are records
  of this PR, not product. They stay readable in PR #229's own history, under
  `docs/pr-229-evidence/` at commit `ad68bda` (every path below is relative to that
  directory at that commit):

  ```
  docs/pr-229-evidence/replay/replay.sh \
    70f908c <base graphite> <base graphite.jar> \
    717b45e <candidate graphite> <candidate graphite.jar> \
    frontend/jvm/core/build/libs/core-1.0.0-SNAPSHOT.jar docs/pr-229-evidence
  ```

  `identities.txt` records the full SHA-256 of both binaries, both jars, the input jar and
  the compiled acme fixture, plus the JDK and kernel the replay ran on. The harnesses it
  runs are kept beside it:
  - `fuzz.py`: per-flip offset, bit, outcome and exit code of every query asked; each flip
    is derived from `file:k`, so any one flip replays on its own;
  - `repeated-builds.jsh`;
  - `save-into.jsh`;
  - `heap.py`: the effective heap of every JVM the replay started.

  Every JVM is bounded before it starts. The replay appends `-Xmx4g` (`REPLAY_HEAP`,
  refused above `8g`) to `_JAVA_OPTIONS`, which HotSpot reads after `JAVA_TOOL_OPTIONS`,
  `JDK_JAVA_OPTIONS` and the command line. The last heap option wins, so the bound holds
  over any heap option a JVM inherited or was started with: an inherited `-Xmx9g`, jshell's
  `-R-Xmx3g`, and the CLI's `-Xmx256m` probes. Each JVM also logs the `Heap Max Capacity`
  it actually got (`-Xlog:gc+init`). Those JVMs are `java`, `javac`, `jar`, `jshell` with
  its remote VM, the frontend that `graphite build` starts, and the CLI's frontend-version
  and fold-plan probes. `jvm-heap.txt` lists one line per JVM. The replay fails when any
  JVM ran above 8 GiB or logged nothing.

  Base and candidate always ran the same input, and every graph was built by its own
  revision's frontend. Another checkout reproduces both columns by building `70f908c` and
  the candidate and running the command above. The replay exits 1, keeping each step's log in
  `<out>/replay-logs`, when a setup step, the candidate differential, the candidate
  completeness check or a candidate bit flip fails. A crash (a signal) or an unexpected exit
  code is never counted as a clean rejection, and neither is a JVM above the heap ceiling
  (`test_replay.py`, the harness's own tests, kept with it; they ran in CI while the harness
  was in the tree).
- **Hosted benchmark timings are report-only.** They are not performance acceptance (see
  row 6).

| # | Original problem | Status | Evidence |
| --- | --- | --- | --- |
| 1 | Model fidelity: absent fact vs unrecorded fact | Addressed for JVM-built, JavaScript-built and Apple-built graphs, each within what its frontend can know (`docs/analysis-completeness.md`). Every JVM status, `INCOMPLETE` included (a valid method that exhausts a 512 MB heap in its own body), and every dispatch gap is produced by a real build and answered by both engines | `completeness.txt`; "Every status, end to end" below; JavaScript section below; `apple-completeness-e2e.py` |
| 2 | Storage evolvability | Addressed for the inventory (manifest, producer, format, whole-directory publication) and for the node record: one schema, every codec of both languages generated from it and held to it by golden records; one required-file list. A new field is one schema line plus the model property the compilers then demand | section 2 |
| 3 | Data safety and corruption | Addressed, with an explicit contract: same-size damage is detected only by verification | `truncation.txt`, `bitflip-fuzz.txt`, `jvm-storage-safety.txt` |
| 4 | JVM/Rust error and JSON drift | Addressed for every case the differential covers (60 of 228 diverged at baseline, 0 now). Full engine equivalence is not proven | `cli-differential.txt` |
| 5 | Query service: paging, wide hierarchy, capabilities | Addressed, with stated limits | `query-service.txt` |
| 6 | Memory/scale: process-wide ids, max-id-sized indexes | Repeated-build drift fixed. Every writer bounds the id space by the node count (the loader numbers from 1, the importer refuses a gap, the JVM writer refuses a span past 4× the nodes or 2^20 more), so every per-id index is proportional to the node count. On the final head every one of the 73 query cases over the 64 graphs executes fewer instructions than the base (median −4.05%; `78762ca` executed more for 67, from four causes removed by Attempts 329 to 333), with identical answers. The repeated pressure protocol, run with the base against a copy of itself as control, finds no case slower in all eight cells at p50 or p95 (the control has one), and "slower in both orders of a round" counts of 6 to 19 (p50) and 12 to 20 (p95) for the final binary where a binary against itself gives 6 to 21 and 10 to 21; peak RSS is within 0.6% in every run and loading costs +0.3% instructions (author-run, Linux; CPU time is not decidable on that host: one binary differs from its copy by −12% to +12%) | section 6 |
| 7 | Engineering: scheduling-sensitive tests, slow verification | Twelve scheduling-, order-, collector- or host-sensitive tests made deterministic, and the product race one of them exposed fixed. The complete path is measured per job and task; its two serial stages run in parallel (locally 9.4→7.2 min and 2.1→1.1 min; hosted medians 17.5→16.4 min for the unit-test job and 18.4→16.1 for the Rust job, over 10 to 18 runs a side). The longest job, the benchmark, is unchanged | section 7 |
| 8 | Framework-semantic extension layer | The documented extension write API now exists (it did not), and a framework layer exists at read time: container rules as data, with two views over what a graph persists, endpoints and dependency-injection wiring (REST, MCP, capabilities). No frontend knows a framework | section 8 |

---

## 1. Model fidelity: absent facts versus unrecorded facts

**Reproducer.** Build the acme fixture (`backend/bench/fixtures/acme`) with
`--include com.acme`, then ask the graph which calls reach bodies it holds:
`MATCH (c:CallSite) RETURN analysisStatus(c) AS status, count(*) AS n`.

**Expected.** Each call and method says whether the build read the body:
- `ANALYZED`: the body was read.
- `EXTERNAL`: the class was never loaded.
- `EXCLUDED_BY_SCOPE`, `INCOMPLETE`, … for the other cases (the table in
  `docs/analysis-completeness.md`).

A call on a function value says why it is not fully resolved (`dispatchGap`). A graph
without evidence answers `null` (never "complete"), and `GET /api/capabilities` reports
this per graph (`facts.completeness`).

**Baseline** (`70f908c`): `Error: Unknown function: analysisStatus`, exit 1. A method
without outgoing calls looks the same whether it calls nothing or was never read.

**Candidate.** Built by the real JVM frontend, saved, then queried in both engines:
- **Call sites:** 18 `ANALYZED` (every call into `com.acme.`) and 28 `EXTERNAL` (the JDK,
  plus SootUp's `sootup.dummy.InvokeDynamic` bootstrap callee).
- **Methods:** 20 `ANALYZED`.
- **Dispatch gaps:** 9 calls are `DISPATCH_UNRESOLVED`.

Both engines give the same answers (10 of 10).

**Committed tests**
- `backend/bench/completeness-e2e.py` with `backend/bench/fixtures/acme/completeness.expected.json`.
  It runs in CI (`rust.yml`, step "Completeness facts end to end") on the acme graph CI
  builds from bytecode, for both CLIs: frontend → saved graph → query.
- `AnalysisStatusCypherTest` (Kotlin engine).
- Rust `completeness.rs`: `statuses_follow_the_jvm_rules`,
  `another_saves_file_is_absent_and_damage_is_an_error`,
  `a_loaded_graph_keeps_its_own_evidence_after_its_directory_is_replaced`.
- The frontend's recording is covered by the existing `:sootup` tests
  (`DependencyCompletenessTest`, `DependencyLateDispatchGapTest`).

**Every status, end to end.** The acme graph holds three statuses (`ANALYZED`, `EXTERNAL`,
`DISPATCH_UNRESOLVED`); the others had unit tests only, on graphs built in memory.

- *Reproducer.* `backend/bench/fixtures/states`: a class `States` with one call per status,
  compiled by `javac`, plus three inputs no compiler emits: a method whose bytecode underflows
  its stack (`Broken.run`), a class whose methods lost their `Code` attribute (`Hollow`), and a
  class replaced after compilation by one without the method the caller names (`Gone`). Built
  with `graphite.jar build --include states.app,states.dropped --exclude states.dropped
  --include-libs --dependency-reachable 1`, then asked
  `MATCH (c:CallSite) ... RETURN analysisStatus(c), dispatchGap(c)` through both CLIs.
- *Expected.* The build succeeds and each call answers the status its name says.
- *Baseline* (`70f908c`): the build of this input fails,
  `Error: Failed to convert <states.app.Broken: int run(int)>`, exit 1. One unconvertible
  method ended the whole build: the method pass caught only an out-of-memory error, and the
  bytecode frontend reports a failed conversion as a bare `RuntimeException`. The same holds
  on `main`. Without `Broken`, the bodiless methods of `Hollow` failed it the same way.
- *Candidate.* The build succeeds; both engines give the same rows for all six queries (12 of
  12; with the two of the `INCOMPLETE` build below, 16 of 16):

  | Call in `States` | Callee | `analysisStatus` | `dispatchGap` |
  | --- | --- | --- | --- |
  | `analyzed` | `Small.read` | `ANALYZED` | |
  | `withoutControlFlow` | `Big.run` (2,504 statements) | `ANALYZED_WITHOUT_CONTROL_FLOW` | |
  | `abstractCallee` | `States$Shape.area` | `ABSTRACT` | `DISPATCH_UNRESOLVED` |
  | `nativeCallee` | `States.now` | `NATIVE` | |
  | `noBody` | `Hollow.stub` | `NO_BODY` | |
  | `resolutionFailed` | `Broken.run` | `RESOLUTION_FAILED` | |
  | `excluded` | `states.dropped.Dropped.read` | `EXCLUDED_BY_SCOPE` | |
  | `external` | `String.length` | `EXTERNAL` | |
  | `unknownMember` | `Gone.vanished` | `UNKNOWN_MEMBER` | |
  | `reached` | `states.lib.Near.read` | `ANALYZED` | |
  | (in `Near`) | `states.lib.Far.read` | `NOT_EXPANDED` | |
  | `unresolved` | `Supplier.get` | `EXTERNAL` | `DISPATCH_UNRESOLVED` |
  | `partial` | `Supplier.get` | `EXTERNAL` | `DISPATCH_PARTIAL` |
  | `Saturated.call` | `Supplier.get` (70 lambdas reach the field) | `EXTERNAL` | `DISPATCH_SATURATED` |

- *What the real build found.* Two defects the in-memory tests could not: the build abort
  above, and a method without code recorded as `RESOLUTION_FAILED` with SootUp's
  `NullPointerException` text where the documented status is `NO_BODY`. Both are fixed in
  the frontend (`catchingMethodFailure`, `declaresCode`).
- *Committed tests.* `backend/bench/completeness-states-e2e.py` with
  `fixtures/states/expected.json`, in CI (`rust.yml`, "Every completeness status end to
  end"): it fails when a status this fixture exists to produce is no longer in the answers.
  `UnconvertibleBodyTest` (`:sootup`): the unconvertible body, the bodiless method, their
  analysed neighbours, and that only SootUp's own conversion failure is a method failure;
  it fails when either fix is removed.
- *`INCOMPLETE`, from a real input.* The status is the recovery from an out-of-memory error
  inside one body, and an earlier version of this document said no input produces it on
  demand, after a first attempt failed (a method of 4,000 calls inside the ranges of 4,000
  handlers converts in 2 s within 512 MB, because SootUp keeps a trap as a range). That was
  wrong. `states.heavy.Heavy.heavy()` (`fixtures/states/tools/StackBomb.java`, written with the
  ASM of the frontend's own jar) is a valid method under 64 KB of code that holds 20,000
  values on the operand stack across 15,000 jumps; converting it keeps a copy of the stack for
  every jump, 300 million references. Built with `-Xmx512m` by the same script, in a build of
  its own:

  | Heap | `Heavy.heavy()` | `Heavy.light(int)`, same class | Build |
  | --- | --- | --- | --- |
  | 256 MB | `INCOMPLETE` | `ANALYZED` | succeeds, 2 s |
  | 512 MB (the committed check) | `INCOMPLETE` | `ANALYZED` | succeeds, 3 s |
  | 1 GB | `INCOMPLETE` | `ANALYZED` | succeeds, 4 s |
  | 6 GB | `ANALYZED` | `ANALYZED` | succeeds, 4 s |

  The frontend logs `Skipping method due to OOM while building states.heavy.Heavy.heavy(): Java
  heap space`, which the check requires, and goes on: the neighbour is read, the caller's calls
  answer `INCOMPLETE` and `ANALYZED`, and both engines agree (4 more answers, 16 of 16; five
  runs in a row). With room the same body converts, so the status is the heap's and not a
  defect of the input. Every status the JVM frontend records, and every dispatch gap, now has
  a real build behind it in CI; `FoldedBodyObservationLifecycleTest` keeps the injected case.

**Fact classes**

| Fact class | Recorded? | How a caller tells |
| --- | --- | --- |
| Body read and fully projected | yes | `analysisStatus = ANALYZED` |
| Body read, branch scopes dropped (>2,000 statements) | yes | `ANALYZED_WITHOUT_CONTROL_FLOW` |
| Abstract, native, bodiless method | yes | `ABSTRACT`, `NATIVE`, `NO_BODY` |
| Body cut short (out of memory) | yes | `INCOMPLETE` |
| Body or class unreadable | yes | `RESOLUTION_FAILED` |
| Class outside the analysis scope, loaded for types only | yes | `EXCLUDED_BY_SCOPE` |
| Class never loaded (JDK, unread jar) | yes | `EXTERNAL` |
| Class reached but past the `Reachable` budget | yes | `NOT_EXPANDED` |
| Call on a function value resolved to nothing, saturated, or only partly | yes | `dispatchGap = DISPATCH_UNRESOLVED / SATURATED / PARTIAL` |
| An Apple-built graph: a requirement, a declared-only or synthesized method, a dynamic call another body of the build could answer | yes | `ABSTRACT`, `NO_BODY`, `DISPATCH_PARTIAL` / `DISPATCH_UNRESOLVED`; a call on a closure value has no call site to carry a gap |

**JavaScript-built graphs.** Reproducer: build a module that calls a body in the artifacts
(`known`), a library binding (`JSON.stringify`), an import outside the artifacts (`missing`) and
a callback parameter, beside an artifact that does not parse, with `graphite build --lang js`;
then `MATCH (c:CallSite) RETURN c.callee_name, analysisStatus(c), dispatchGap(c)`.

| | Result |
| --- | --- |
| Baseline (`70f908c`) | `Unknown function: analysisStatus`; the build warns about the unparsable artifact and the graph keeps no trace of it |
| Before this change (`db80380`) | every status `null` (`facts.completeness: false`) |
| Candidate | `known` `ANALYZED`; `stringify` `EXTERNAL`; `missing` and `callback` `EXTERNAL` with `DISPATCH_UNRESOLVED`; the unparsable module on record as `RESOLUTION_FAILED` |

How: the frontend lists what it did in a `completeness` section of its JSON interchange and the
Rust importer writes the JVM's `graph.completeness` from it, bound to that save's node data and
sealed with the directory (`docs/analysis-completeness.md`, "The JavaScript frontend").

Committed tests:
- `frontend/web/test/cli-integration.mjs`: the reproducer through the real CLI (frontend → saved
  graph → query), run by `typescript.yml`.
- `frontend/web/test/analyzer.test.mjs`: the gap set is exactly the `isDynamic` calls; an
  unparsable artifact is `RESOLUTION_FAILED`.
- Rust `interchange.rs`: persisted, bound and answered; no section, no file; ten invalid
  sections rejected before anything is written.
- Rust `completeness.rs` and Kotlin `AnalysisCompletenessPersistenceTest`: both read the same
  bytes, the file the importer wrote for that reproducer.

**Not addressed.**
- Facts the JVM projection never models, such as reflective targets or the effect of a
  native method, are named only as far as the statuses above name them (`NATIVE`,
  `EXTERNAL`).
- `ANALYZED` is a statement about the projection, not about the program: the graph is
  context-insensitive (a helper called with several function values dispatches to all of
  them), an array is its base type with its dimensions lost, and a value that crosses a call
  is linked only under `--interprocedural`. A status says the body was read and projected
  under those rules; it does not say the projection kept everything the body means.
- JavaScript resolution is static: a call the TypeScript checker resolves to a body is not a
  gap, although JavaScript can rebind a function at run time.
- The Apple frontend now records completeness evidence (the Graph IR trailer's `Completeness`,
  persisted by the importer): classes, protocol requirements and declared-only methods, and a
  dispatch gap on a dynamically dispatched call another body of the build could answer. The
  mapping and its limits are in `docs/analysis-completeness.md`, "The Apple frontend". Verified
  here on Linux with Swift 6.1.2: the Swift suite (90 tests, 0 failures, 2 skipped as on `main`),
  `IrCompletenessTest`, and `apple-completeness-e2e.py` (both engines answer the same 10 rows
  for the fixture's calls). The macOS and Xcode paths run only in `apple.yml`.
- The Kotlin CLI could not open a graph the Rust importer wrote: its loaders opened
  `graph.comparisons` unconditionally, a file outside the required list that the importer has
  never written. Both loaders now read an absent file as no comparisons; a sealed directory
  that lists the file and lost it is still refused by its size check.
  `ImporterGraphInteropTest` loads `backend/storage/fixtures/importer-graph` (the directory
  the Rust importer writes for `importer-graph.json`; a Rust test fails when the importer's
  bytes move away from it) eagerly and mapped and compares nodes, edges and both completeness
  functions; three of its five tests fail before the change with the missing-file error. CI
  runs the 238-case CLI differential over that directory too (238 of 238 identical locally).
- The library from #169 is not used by this PR and is not evidence for it.

## 2. Storage evolvability

**Reproducer (baseline source, `70f908c`).** A new persisted file had to be named in
several separate places:
- its writer;
- each reader (JVM and Rust);
- the JVM saver's list of stale files to delete (`GraphStoreWriter.deleteIfExists…`);
- the container's required/optional entry lists;
- the CLI's list of names that make a directory replaceable (`directory_replace.rs`).

Nothing recorded which producer or which format version wrote a graph.

**Expected.** One inventory of a saved graph, a producer and a storage format that a reader
refuses by name when newer, and no deletion list to keep in step.

**Candidate.**
- **Inventory:** every writer seals the directory with `graph.manifest` (producer, storage
  format, size and SHA-256 per file, closed by `@seal`), and a later format is refused by
  name.
- **No deletion list:** saves publish a staged directory whole, so no deletion list exists.
- **One list of names:** the graph file names live in one list in `graphite-storage`
  (`OPTIONAL_ENTRIES`), which the CLI's replace check and the container share.

**A new fact through the production path, in this PR.** Type supertypes now flow from the
JSON interchange to a query result:
1. `supertypes` input in `backend/storage/src/interchange.rs`;
2. written into the existing `graph.metadata` hierarchy section;
3. read by `Graph::type_hierarchy` (`backend/storage/src/graph.rs`);
4. queried through `/api/graphs/{id}/hierarchy`, `/api/hierarchy` and the MCP `hierarchy`
   tool (`routes.rs`, `mcp.rs`, `openapi.json`).

It needed no new file, so the inventory, the publication and the name lists did not change.

Compatibility:
- A graph saved without supertypes answers `known: false` for the type.
- Graphs from before the manifest load as before.

Tests: `GraphMetadataRoundTripTest`,
`the_hierarchy_walk_is_bounded_resumable_and_says_when_a_type_is_unknown`, and
`a_wide_hierarchy_pages_to_completion_and_stops_at_its_budget_or_deadline`.

**One definition of the node record, and every codec held to it.** At the baseline the record
of `graph.nodedata` was defined independently by each of its codecs: the JVM writer and reader
(`NodeRecordCodec.kt`), the JVM build spill (`MmapGraphBuilder.kt`), the Rust reader
(`node.rs`), the Rust writer of the JSON importer (`interchange.rs`) and the Rust readers at
fixed byte offsets (`columns.rs`). Nothing compared them below a whole-graph round trip, and
the required-file list existed three times (twice in Rust, once in Kotlin).

`backend/storage/schema/node-records.txt` now states the layout once (tag, kind, fields in
order, the encoding of each) and holds golden records against a fixed string table: one per
kind, and ten variants, so that together they hold every tagged value and an absent and a
present case of every optional field.
`graph-files.txt` beside it lists the required files. Both languages are tested against them:

| Codec | Test | What fails it |
| --- | --- | --- |
| JVM writer and reader | `NodeRecordSchemaTest` (Kotlin) | the writer's bytes for a kind differ from its golden record, or the reader does not read the golden record back to the same node |
| JVM build spill | `NodeRecordSchemaTest` | a field of any kind does not survive `MmapGraphBuilder` |
| Rust reader | `node_schema_tests.rs` | `Node::read` of a golden record is not the expected node, or reads a record cut short |
| Schema text | both | a golden record's fields, read by the kind and value lines alone and rendered by name and type (`line=17`, `value=1234567890123L`, `Float(0.5f)`), are not the fields of the node the test spells out, rendered from that node's own properties; a tagged value or an optional field's absent or present case that no record holds |
| Rust fixed-offset readers | `node_schema_tests.rs` | an entry of `RAW_STRING_FIELDS` is not a string id at that offset in the schema |
| Rust importer's writer | `node_schema_tests.rs` | a record it writes, read by the schema and read by `Node::read`, is not the expected node's fields (the expectation is the typed node, not the golden bytes read through the same schema) |
| Required files | both | `REQUIRED_ENTRIES` (Rust, now one list) or `GraphManifest.REQUIRED_FILES` differs from `graph-files.txt` |

Checked by mutation: reordering a field in the schema fails three Rust tests, and writing two
fields in the other order in the importer fails its test with both renderings in the message.

The first version compared only a record's length, so a schema could name or type a field
otherwise and stay green (review: `LongConstant value:i64` as `f64`, `line` and `receiver`
exchanged, the tagged `Float` line changed, the JVM's tagged `Float`/`Double` payloads zeroed).
Sixteen such schema mutations are now committed regressions in both suites
(`a schema that names or types a field otherwise is caught`): same width and another type,
names exchanged between fields of one encoding, a tagged value's encoding or name changed, a
field added or removed. Zeroing the JVM's tagged `Float` and `Double` payloads by hand fails
`the JVM writer produces every golden record` (checked once; the tree is unchanged).

**Generated from that definition, not written beside it.** Holding five hand-written codecs to
one schema made a missed edit a test failure; a new field was still an edit in each of them.
`backend/storage/schema/generate.py` now writes them from `node-records.txt`:

| Generated file | What it holds |
| --- | --- |
| `frontend/jvm/webgraph/.../GeneratedNodeRecords.kt` | the tag of a node, its strings, the writer and the reader of `graph.nodedata`; the required-file list |
| `frontend/jvm/core/.../GeneratedNodeSpill.kt` | the build spill's writer and reader (`MmapGraphBuilder`) |
| `backend/storage/src/schema_generated.rs` | the tags and their class names, the record reader (`Node::read`), the bounded reader of the three kinds the declared-key summary decodes before a graph is trusted, the fixed-offset string fields (`RAW_STRING_FIELDS`), the required-file list (`REQUIRED_ENTRIES`) |
| `backend/storage/src/interchange_generated.rs` | the JSON importer's string collection and its writer |

The hand-written codecs are gone (`NodeRecordCodec.kt` 319 → 14 lines, 200 lines of
`MmapGraphBuilder.kt`, the `match` of `Node::read`, the importer's two `match`es, the bounded
decoder in `graph.rs`, the offset table, two of the three required-file lists). The generated text is plain code with one function per
kind and the same reads and writes in the same order as the code it replaced; the files are
checked in, and `test_generate.py` (in `build.yml` and `rust.yml`) fails when one of them is
not what the generator writes.

What stays written by hand is each language's model: the Kotlin node classes, Rust's
`NodeKind` and `InputNode`. The generated code names every field there, so a model that has
not taken a field does not compile. Where a model's name is not the schema's, one line of
`bindings.kotlin.txt` or `bindings.rust.txt` says so (17 lines for the 17 existing kinds); a
field that follows the naming rules needs none.

*Worked example.* Reproducer: add an optional name to a parameter, one edit:
`kind 10 Parameter index:i32 type:type method:method name:sid?`.

| | Result |
| --- | --- |
| Baseline (`70f908c`) | nine hand edits, none of them forced: JVM writer, JVM reader, JVM string collection, spill writer, spill reader, Rust reader, Rust bounded reader, importer string collection, importer writer. `CallSiteNode.origin` was lost in the spill this way before a test caught it |
| Before this change (`f255810`) | the same nine edits; CI names each one the golden records reach |
| First generated version (`29f2191`) | seven of the nine were generated. The review added the field and its two model properties and ran an import: the importer's string collection, still written by hand, never collected the new string, and the generated writer panicked looking it up (`no entry found for key`). The bounded reader in `graph.rs` was hand-written too |
| Candidate | `generate.py` rewrites all four files from the one line. `cargo check` then stops on `NodeKind::Parameter has no field named name` and `InputNode::Parameter does not have a field named name`, and `:core:compileKotlin` on `Too many arguments for constructor(...): ParameterNode` and `Unresolved reference 'name'`: the three models, and nothing else, are left to edit (run here, then restored) |

*The evolution, run.* `backend/storage/schema/rehearse-evolution.py` (in `rust.yml`) does the
worked example for real in a copy of the workspace: the one schema line, the generator, the
field in `NodeKind::Parameter` and in the importer's `InputNode::Parameter`, and nothing
else; then it compiles `graphite-storage` and imports a graph whose parameter carries a name
no other record holds, loads it and reads the name back, with an absent name and the record
after it. With the optional-string collection taken out of the generator it fails with the
review's panic; with it, it passes (14 s here).

*In both languages, and across them.* The review of `78762ca` noted that the rehearsal
compiled only the evolved Rust. With `--jvm` (what `rust.yml` runs) it also gives the field to
the one Kotlin model, `ParameterNode`, builds every JVM module against the generated codecs
(`:query:shadowJar`), and runs the evolved jar: the nodes go through the build spill, are
saved by `GraphStore` and read back eagerly and mapped; the graph the evolved Rust importer
wrote is read by the evolved JVM reader in both modes; and the graph the evolved JVM writer
saved is read by the evolved Rust reader (2 min 31 s here, cold).

| Control | Result |
| --- | --- |
| `--jvm`, tree as committed | passes |
| the Kotlin model left without the field | `:core:compileKotlin` fails on the generated spill codec |
| the generator's Kotlin collection of an optional string removed | the JVM save is refused: `graph.strings does not hold "orderIdentifier": the record's string collection missed it` |

The second control found a defect of its own on the first run: the JVM record writer looked a
string up with `indexOf`, which answers −1 for a string the collection never added, so the
save sealed a graph whose record failed only in the reader (`Index (-1) is negative`). The
node writers (generated, and the method and value codecs they call) now use
`StringTable.idOf`, which refuses at the write, as the Rust importer's dictionary lookup
always did (`NodeRecordSchemaTest`: `a record whose string the collection never added is
refused at the write`).

Committed tests: `rehearse-evolution.py`, and `test_generate.py`, 20 cases. The worked example as assertions on every
generated codec (the writer, reader and string collection of `graph.nodedata`, the spill's
writer and reader, the Rust reader and bounded reader, the importer's string collection and
writer, each with the new field in the record's order; no other kind's code changes; every
string the importer's writer looks up is one its collection adds, kind by kind); a string field added in front of a kind moves
the fixed offsets behind it; a file made mandatory in `graph-files.txt` is mandatory in both
languages; and eight refusals (an encoding no codec knows, a field named twice, a tag reused or
skipped, a binding for a field the schema lacks, a custom constructor that leaves a new field
out, a field name Rust cannot spell, an encoding the importer has no code for, a carried field
without its sidecar expression). The golden-record suites above are unchanged in what they
prove and now hold the *generated* codecs to the schema through interpreters of their own, so
the generator is checked, not trusted. `verify-affected.py` treats a schema change as a change
to both languages.

**Not addressed.**
- The models are per language. A new field is one schema line plus the property in each model
  that should carry it, which the compilers demand; exposing it as a Cypher property is an edit
  in each engine, checked by the CLI differential only where a case asks for it.
- A new *kind* still names its tag constant in `NodeSerializer` and `MmapGraphBuilder` (the
  schema tests compare them) and needs its model class; a new *encoding* needs its lines in
  the generator's tables.
- The generated readers are on the query path. Their text is the code they replaced, with the
  record reader inlined into `Node::read`; the fixture64 gates on this head are the evidence
  that the shape did not move (row 6).
- The JVM readers at fixed offsets (`MappedGraphNodeAccess.kt` and its neighbours) and the Rust
  call-site fast paths are covered by their own tests on real graphs, not by the schema.
- The other persisted files (metadata, type table, sidecars) have no schema file.
- A newer storage format is refused, not migrated.

## 3. Data safety and corruption handling

**Reproducers and results** (`jvm-storage-safety.txt`, `truncation.txt`, `bitflip-fuzz.txt`)

| Case | Baseline `70f908c` | Candidate |
| --- | --- | --- |
| `GraphStore.save(loadMapped(dir), dir)` (acme, 204 nodes, 188 edges) | nodes 204, **edges 0** (Rust CLI); the JVM CLI fails reading it (exit 1) | nodes 204, edges 188 in both CLIs |
| Save a graph into a directory holding another graph whose transpose was persisted | JVM engine answers **181** incoming edges from the old transpose; the oracle (Rust engine) answers 188 | 188 in both engines |
| `graph.labels` cut by 1 byte | answers `CALL 133, DATAFLOW 30297` (oracle: 134 / 30296): a call edge silently typed as dataflow | `corrupt graph: …graph.labels: 33844 bytes, but graph.manifest lists 33845` |
| `forward.graph` cut by 16 bytes | answers `CALL 129, DATAFLOW 30294` (edges silently lost) | refused, same message form |
| `graph.nodedata` cut by 64 bytes | answers | refused |
| 180 single-bit flips across six files, default mode (`fuzz.py`, every flip listed) | **63 process aborts** (exit 101), 7 errors, 110 answers | **0 aborts**, 59 errors, 121 answers |
| The same 180 flips, `GRAPHITE_VERIFY_GRAPHS=1` | (no such mode) | 180 refused |
| Manifest cut at any line boundary, down to its header | (no manifest) | refused: `has no seal line` (review of #229) |
| Target directory that cannot be renamed (mount point) | n/a | refused and the earlier graph kept byte for byte (review of #229) |
| Completeness evidence or transpose read after the directory was replaced | n/a | bound to the generation the graph was loaded from (review of #229) |

**Detection contract** (README, "What is detected, and when")

| Damage | Default load | `graphite verify`, `GRAPHITE_VERIFY_GRAPHS=1`, `pack` |
| --- | --- | --- |
| Manifest cut short or edited | refused (seal) | refused |
| A listed file missing, truncated, extended or replaced by one of another size | refused (size check) | refused |
| Same-size damage (a flipped bit) | **not detected**: a record that does not decode fails its query with an error naming the graph; one that decodes can answer wrongly | refused (SHA-256 per file) |
| Directory without a manifest (pre-manifest, or the manifest deleted) | loaded as a legacy graph, unchecked | `verify`: "nothing to verify the graph against" |

**Committed tests**
- `GraphDirectorySafetyTest`, including:
  - `saving a mapped graph back into its own directory keeps the graph intact`
  - `saving another graph into a directory does not reuse the earlier graph's backward adjacency`
  - `a failed save leaves the earlier graph in place`
  - `a directory that cannot be renamed keeps its earlier graph and the save is refused`
  - `a manifest cut short or edited certifies nothing`
  - `a sealed manifest must list every file every writer produces`
  - `a graph replaced after load never publishes its transpose for the new graph` (fails at
    the review's reproduction before `c5393c0`; MAPPED and EAGER)
  - `a transpose stamped with a generation the directory no longer holds is not read`
- `AnalysisCompletenessPersistenceTest`:
  `a loaded graph keeps its own evidence after its directory is replaced`.
- Rust `manifest.rs`: `a_manifest_cut_short_or_edited_certifies_nothing` and
  `a_sealed_manifest_must_list_every_required_file`.
- Rust `csr_prefix_tests.rs`: `an_arc_past_the_last_node_is_a_corrupt_graph_not_a_transpose_panic`.
- CLI `a_panic_while_reading_a_graph_is_an_error_naming_the_graph` and `pack.rs`'s
  sealed-directory test.

## 4. JVM/Rust error and JSON drift

**Reproducer.** `backend/bench/parity-cli.py` runs both `graphite query` CLIs on the same
fixture graph. It compares stdout, stderr and the exit code byte for byte: 44 queries in 5
output formats, plus 7 CLI cases and 1 exit-code-only case. CI runs it (`rust.yml`, step
"Kotlin-vs-Rust CLI differential over the fixture").

**Baseline** (`70f908c`): **60 of 228** diverged. Each divergence is recorded in
`cli-differential.txt` with both engines' outputs:

| Divergence at baseline | Cases |
| --- | --- |
| A node with its own `type` property (local variables, fields) printed with two `type` keys by Rust | 12 |
| Integer division and `%`: Kotlin `7 / 2 = 3.5`, Rust `3` | 5 |
| `Long.MAX_VALUE + 1` and `* 2`: one engine wrapped, the other widened | 10 |
| `sqrt(-1)`, `exp(1000)` in JSON: Kotlin crashed in Gson | 1 |
| Invalid regex `'['`: Kotlin printed the JDK's three-line message (`…near index 0`, `[`, `^`), Rust one line | 5 |
| `substring` bounds: different messages; Rust panicked on a negative length; `Long.MAX` length threw in Kotlin | 15 |
| `DELETE`, `REMOVE`: Kotlin printed an uncaught `NotImplementedError` stack trace, Rust a one-line error | 10 |
| A path that does not exist (`no such graph`), and `CREATE` | 2 |

**Candidate:** **228 of 228** identical. The suite has since grown to 238 cases with two queries
that mix `UNION` and `UNION ALL` (238 of 238 identical on the candidate); on the first of them
the baseline's Rust engine answers `3` where its Kotlin engine answers `1, 2, 3`, a divergence
the 228 did not cover. `backend/bench/test_parity_cli.py` pins that the script reads the graph
it was given from any working directory (a relative path used to be copied relative to the
caller's directory and compared another graph, or none).

Committed regressions, one per class:
- the differential itself;
- `ArithmeticExpressionTest` and `scalar_dialects.rs` (arithmetic, overflow, `substring`
  incl. the `Long.MAX` boundary);
- `node_tostring.rs`;
- `QueryCommandTest` (non-finite values in JSON, and a graph path that does not exist).
- `Utf8ConsoleTest` (the jar's output under `LC_ALL=POSIX`, below).

**The locale.** The reviewer's independent replay on macOS inherited a `C.UTF-8` the platform
does not support, so the JVM wrote its standard streams in US-ASCII and 11 cases differed: the
jar printed `?` for the em dash in "DELETE is not supported — graph is immutable", where the
Rust CLI writes UTF-8 bytes in every locale. The same happens here under `LC_ALL=POSIX`
(217 of 228 at the replayed candidate). The jar now writes UTF-8 on both streams in every locale
(`Utf8Console.kt`): 228 of 228 under `POSIX`, `C` and `C.UTF-8`. `Utf8ConsoleTest` runs the
real entry point under `LC_ALL=POSIX` and fails without the fix. The JVM still decodes its
command-line arguments in the locale's charset, so a non-ASCII query text passed to the jar
under an ASCII locale is already lost before the jar sees it; the Rust CLI receives the bytes.

**Different by design or unsupported (recorded, not counted as drift)**
- **A container file given as the graph:** the Rust CLI reads `.graphite` files and the jar
  reads directories only, so only the exit code is compared.
- **Temporal functions:** `date()` and the others exist only in the Rust engine.
- **Rust-only HTTP surface:** `/api/capabilities`, the hierarchy routes, and the
  `offset`/`nextOffset` fields. The HTTP parity suite (1,046 cases) marks them as reviewed
  Rust-only surface.
- **The `"single"` graph-id placeholder:** the Kotlin server emits it; HTTP parity notes
  and skips those 20 rows.

**Not proven.** The differential and HTTP parity cover their queries; they do not prove the
two engines equivalent.

## 5. Query service: paging, wide hierarchy, capabilities

**Reproducer** (`query-service.txt`): each revision's own `graphite serve` over the acme
graph.

| Request | Baseline `70f908c` | Candidate |
| --- | --- | --- |
| `GET /api/capabilities` | 404 | 200: dialects, paging bounds, functions, hierarchy bounds, per-graph producer, format and recorded facts |
| `GET /api/graphs/acme/hierarchy?type=java.lang.Object&limit=3` | 404 | 200, first page of subtypes |
| `…/cypher?…&limit=5&offset=5` | `offset` ignored: the first page again | the second page, `nextOffset: 10` |
| `…&offset=10000000` | the first page again | 400: a page must end within the first 50,000 rows |

**Committed tests** (`backend/explore/src/routes.rs`)
- **`cypher_pages_concatenate_to_the_whole_result_and_say_where_the_next_starts`:** pages
  concatenate to the whole result; `total` counts the rows read; a query's own LIMIT ends
  the pages (including `LIMIT 2` with page 2); the single lookahead row (review: division by
  zero in the row after the probe); a computed `LIMIT 2+6`; `UNION ALL` paged by 1; a
  deduplicating `UNION` whose branch repeats rows, including one row 17 times before the
  second (review: pages lost `2` and repeated `3`), with every page size's pages compared to
  the complete result; and the 50,000-row window.
- **`backend/cypher/tests/union_paging.rs`:** the same distinct prefix with and without the
  probe; a plain branch of 100,000 copies of one row paging correctly (it failed before); a
  branch with its own LIMIT past the row cap failing instead of answering a short page; and
  the paging contract as a property: for 200 generated UNIONs (heavy repeats, overlapping
  branches, own LIMITs, two to four branches with UNION and UNION ALL mixed per operator)
  every window is a prefix of the unwindowed result and reports a next page exactly when rows
  remain, with and without the probe. A `UNION ALL` branch after the last `UNION` keeps
  every row (`0 UNION 1 UNION ALL <100,000 × 2>`: a window of 5 is `0,1,2,2,2` with a next
  page; it was `0,1,2` and no next page), and a `UNION` after a `UNION ALL` keeps the rows
  an earlier `UNION` kept (`1 UNION 2 UNION ALL 1 UNION 3` is `1,2,3`; `main` answers `3`).
  Across two graphs with overlapping values, every window of nine UNION shapes equals the
  unwindowed prefix row for row including each row's graph provenance (this failed while the
  streaming path still merged a later duplicate's graph into a first occurrence).
- **`hierarchy_walks_share_the_query_guard_and_a_visit_budget`:** 429 under a saturated
  guard, plus the budget and a cancelled token.
- **`a_wide_hierarchy_pages_to_completion_and_stops_at_its_budget_or_deadline`:** through
  the HTTP service, 3,000 types (1,500 wide at depth 1) page to completion in 3 pages, in
  level/name order, each type once with its parent. A 500-visit budget stops the walk
  (400). An expired deadline returns 504.
- **`the_hierarchy_walk_is_bounded_resumable_and_says_when_a_type_is_unknown`.**
- **MCP smoke:** `backend/bench/mcp-smoke.py`, 41 checks including `capabilities`,
  `hierarchy` and `cypher` with `offset`.

**Limits (stated, not hidden)**
- **Paging window:** paging ends at row 50,000 (`maxWindow`).
- **Duplicate-heavy UNION:** a deduplicating UNION asks each branch for the distinct rows a
  page needs plus one more, the row that proves a next page. A branch that ends in a plain
  `RETURN` is deduplicated as it is read, keeping the first occurrence of each row as the
  union itself does, so it answers in one read however often it repeats a row, and over a
  `MATCH` the read stops at the row that completes the window. A branch with its own
  `ORDER BY`, `SKIP`, `LIMIT` or `WITH DISTINCT` is read by row count and re-read with a
  larger window, up to 8 windows or 50,000 rows, whichever is more; past that it fails the
  query (`A UNION branch repeats its rows too often to page`). No page lacks rows, and a
  duplicate past the page never claims a next page.
- **Fanout mode:** fanout mode refuses `offset`.
- **Hierarchy budget:** a hierarchy request examines at most 100,000 entries.

## 6. Memory and scale: node ids and index sizing

**Reproducer** (`repeated-builds.txt`, harness `replay/repeated-builds.jsh`): four builds of
the same input (`core-1.0.0-SNAPSHOT.jar`, SHA-256
`0116f54eafa4195d7c558d87356ccd8d37f91cd83b9a530e688be463218e2bf2`)
in one JVM, each saved in turn.

| Build | Baseline ids / `graph.nodeoffsets` | Candidate ids / `graph.nodeoffsets` |
| --- | --- | --- |
| 1st | 1–30,957 / 247,672 B | 1–30,957 / 247,672 B |
| 2nd | 30,958–61,914 / 495,328 B | 1–30,957 / 247,672 B |
| 3rd | 61,915–92,871 / 742,984 B | 1–30,957 / 247,672 B |
| 4th | 92,872–123,828 / 990,640 B | 1–30,957 / 247,672 B |

**The id space is bounded by the node count, in every writer.** Every per-id structure of a
saved graph is sized by its largest id: the offset index (8 bytes per id), the adjacency file
(an entry per id) and the per-id arrays and bit sets both engines keep in memory. Numbering
each build from 1 fixed the loader; a graph built through the JVM API with ids of its own
still paid whatever it spanned, without limit (`ids 1 and 2,000,000`: a 16 MB offset index
for two records; a 2 GiB index before the mapping failed).

| Writer | Contract | Test |
| --- | --- | --- |
| `JavaProjectLoader` | numbers each build from 1 | `NodeIdNumberingTest`, `NodeIdAllocationTest`, the table above |
| Rust JSON importer | ids dense from 0, a gap is refused | `sparse_node_ids.rs` |
| JVM `GraphStore.save` | ids may span 4× the node count, or the node count and 2^20 more for a small graph, whichever is larger; past that the save is refused before anything is written, naming `NodeId.numbered` as the remedy | `NodeIdSpaceTest`: the bound and where its two terms meet; two nodes with ids 1 and 2,000,000 are refused and the target directory is untouched. `SparseNodeIdTest`: ids 1, 7 and 1,000,000 are inside the bound, read back exactly in both load modes, and the index is the 8,000,016 bytes the span costs |

So the indexes of any graph a writer of this repository produces are at most four times what
its nodes need, or 8 MiB more for a small graph: proportional to the node count, where the
baseline's grew with every build a process had made. The layout itself is unchanged (dense,
one lookup), which keeps the readers' hot paths as they were; a sparse layout was weighed and
not built, because it buys nothing for a graph inside the bound and adds a branch to every
node lookup. A graph saved before the bound, however sparse, still loads.

**Performance on the final head.** Two kinds of evidence, each for what it can show. Counted
instructions say what the engine does for a request, to a fraction of a percent, and say
nothing about waiting. Latency under the pressure protocol says what a client sees on this
host, whose own noise is measured beside it by running the base against a copy of itself.
The raw data of both (every count, every sample of 32 pressure runs, the scripts, the
protocol as declared) is in this PR's history under `docs/pr-229-evidence/` at commit
`1d4a468`, removed from the tree by the commit after it.

*What the engine executes.* `graphite serve` over the 64 legacy-layout graphs the base built
from the four pinned JARs (`graphs.tsv` SHA-256 `0ff097e6…980eed`), under
`valgrind --tool=callgrind`; each of the 73 cases requested once unmeasured and five times
measured, each measured request between a zeroing of the counters and a dump, at concurrency
1; a case's figure is the median of its five. Every response of every arm is byte-identical
(SHA-256 of all 73 × 6). Five requests of one case differ by 0.0% for the heavy cases and by
a few percent for those under a million instructions. Base `70f908c` (`560f1641…fb3342`),
`78762ca` (`e9bfed4b…74758c`), this head (`ea2351fc…ae30816`).

| Group (cases) | `78762ca` against the base | this head against the base |
| --- | ---: | ---: |
| `zero/*` (10) | +7.34% | −25.42% |
| `targeted/*` (10) | +1.63% | −6.56% |
| `dense/*` (10) | +3.70% | −1.74% |
| `localized-early/*` (1) | +1.37% | −6.25% |
| `localized-middle/*` (1) | +1.52% | −4.25% |
| `localized-late/*` (1) | −1.36% | −3.27% |
| `broad-all-64/*` (1) | +3.18% | −1.89% |
| other `shape-*` and `schema-*` (35) | +1.26% | −3.44% |
| the four over 300 M instructions (4) | −0.43% | −0.45% |

`78762ca`: median over the 73 cases +1.54%, from −1.36% to +10.54%; 54 cases more than 1% above the base, 2 more than 1% below, 67 above it at all; sum of the 73 medians 5,511.1 M against 5,541.9 M (−0.56%).

This head: median over the 73 cases −4.05%, from −35.31% to −0.03%; 0 cases more than 1% above the base, 66 more than 1% below, 0 above it at all; sum of the 73 medians 5,493.1 M against 5,541.9 M (−0.88%).

| Case | base, M | `78762ca` | this head |
| --- | ---: | ---: | ---: |
| `shape-group-count` | 329.187 | 329.241 (+0.02%) | 329.078 (−0.03%) |
| `shape-with-aggregate` | 335.929 | 335.937 (+0.00%) | 335.824 (−0.03%) |
| `shape-count-traversal` | 2232.325 | 2212.946 (−0.87%) | 2212.835 (−0.87%) |
| `schema-relationship-histogram` | 2240.822 | 2221.476 (−0.86%) | 2221.311 (−0.87%) |
| `shape-equality` | 0.944 | 0.974 (+3.12%) | 0.835 (−11.57%) |
| `shape-traverse-filtered` | 4.177 | 4.225 (+1.16%) | 4.104 (−1.75%) |
| `targeted/global-wide-four-properties` | 1.750 | 1.779 (+1.69%) | 1.637 (−6.43%) |
| `dense/global-wide-class-pair` | 15.084 | 15.698 (+4.08%) | 14.782 (−2.00%) |
| `zero/global-wide-class-pair` | 0.420 | 0.459 (+9.27%) | 0.320 (−23.81%) |

The review's three cases execute the base's instructions to 0.03% (`shape-group-count`,
`shape-with-aggregate`) or 0.87% fewer (`shape-count-traversal`), at `78762ca` already: the
engine does not do more for them. It executed more for 67 of the 73 cases, for 54 of them by
more than 1% and up to 10.5%, from four causes nobody had looked for, removed by five attempts
(`docs/webgraph-optimization-attempts.md`, Attempts 329 to 333; the first cause took two):

| Cause | Cost | Now |
| --- | --- | --- |
| The bound on a stored node offset tipped the compiler into calling `Graph::node_offset` from the sweep's loop instead of inlining it | 4 instructions per CallSite record swept: 524,288 of a 15 M-instruction `dense/*` request | one comparison, always inlined: 70.0 instructions a record against the base's 71.6 |
| `axum::serve` converts every route again for every connection, and the PR added routes | about 115,000 of the 459,000 instructions of a zero-hit request from a client that closes its connection, as the harness does | a connection clones one reference count; the base paid this conversion too |
| The page offset was read by a fourth parse of the request body, query text included | 6,300 instructions a request | one parse for all four readers; the handler does 15,194 where the base did 26,984 |
| UNION paging cloned a branch's clauses before each read, for every query, once per graph | a copy and a drop of the query per graph executed: 11,000 of 51,000 instructions of `Expr::clone` for a zero-hit request over 8 graphs | only a branch that can be read again is cloned |

Loading is as Attempt328 left it: one graph loaded and `RETURN 1` answered is 632,055,324
instructions in the base and 634,068,411 on the final storage code (+0.32%).

*Latency, with a control.* The protocol was written down before its first run
(`pressure-rounds/PROTOCOL.md`, 11:22 UTC; first run 12:31): four rounds, each round the
73-case pressure run (`graphite-benchmark local-query --workload regression --mode measure`:
every request over the 64 graphs, concurrency 4, 2 warm-ups and 20 pressure samples a case
and arm, 40 isolated samples at concurrency 1 for a case under 100 ms, nearest-rank quantiles)
four times: the base against a byte-identical copy of itself (A/A) in order ab, the base
against the candidate (A/B) in order ab, then both in order ba. Statistics fixed there: per
round, the cases whose candidate-role arm is slower in both orders, with no tolerance; over a
comparison's eight cells (4 rounds × 2 orders), the cases slower in all eight (1/256 by
chance for one case and quantile, so 0.57 expected among 146); the seven cases with a base
p50 of 50 ms or more whatever they show; CPU and peak RSS of every run. It was executed twice:
on the binary of Attempt331 (`8d452661…e37566`) and, after Attempts 332 and 333, again on the
final one. All 32 runs completed without an error or an incomplete response.

| Final binary, cases slower / faster in both orders of a round | A/A: rounds 1, 2, 3, 4 | A/B: rounds 1, 2, 3, 4 |
| --- | --- | --- |
| pressure p50, 73 cases | slower 6, 11, 8, 8; faster 39, 29, 32, 38 | slower 10, 6, 11, 19; faster 29, 29, 33, 13 |
| pressure p95, 73 cases | slower 10, 19, 12, 10; faster 26, 20, 14, 29 | slower 12, 13, 20, 14; faster 22, 21, 18, 17 |
| isolated p50, 68 cases | slower 23, 20, 15, 10; faster 15, 19, 22, 21 | slower 8, 8, 13, 13; faster 37, 30, 27, 10 |
| isolated p95, 68 cases | slower 24, 18, 14, 14; faster 14, 18, 20, 18 | slower 12, 9, 13, 23; faster 25, 23, 26, 15 |

| Attempt331's binary, the same | A/A: rounds 1, 2, 3, 4 | A/B: rounds 1, 2, 3, 4 |
| --- | --- | --- |
| pressure p50, 73 cases | slower 19, 7, 21, 17; faster 17, 35, 11, 15 | slower 6, 6, 14, 24; faster 26, 17, 26, 19 |
| pressure p95, 73 cases | slower 20, 16, 21, 17; faster 11, 25, 22, 17 | slower 7, 17, 23, 25; faster 28, 14, 17, 8 |
| isolated p50, 68 cases | slower 10, 9, 8, 12; faster 26, 33, 14, 27 | slower 6, 2, 6, 26; faster 36, 39, 24, 3 |
| isolated p95, 68 cases | slower 11, 13, 13, 16; faster 19, 22, 18, 26 | slower 6, 8, 8, 20; faster 30, 33, 27, 8 |

So "slower in both orders of one pair" is true of 6 to 21 of the 73 cases at p50, and of 10 to
21 at p95, when both arms are the same binary (the eight control rounds of the two
executions; 6 to 11 and 10 to 19 in the second alone): the 18 (p50) and 16 (p95) the review
counted for `78762ca` are inside what the protocol reports for no difference at all. Against
those eight control rounds, the candidate's counts are inside the range in every round of the
second execution and in the first two of the first; within the second execution alone its
fourth round is above its own control at pressure p50 (19 against 11) and its third at p95
(20 against 19). They are above it in the third round of the first execution at pressure p95
(23 against the control's highest 21) and in its fourth at pressure p50 (24 against 21), at
pressure p95 (25 against 21) and at isolated p50 (26 against the control's highest 23); the
statistic over eight cells below is what says whether any case does so repeatedly.

| Over the eight cells of a comparison, final binary | A/A | A/B |
| --- | --- | --- |
| pressure p50 | slower in all 8: 0; in 7: 0; faster in all 8: 2; in 7: 15 | slower in all 8: 0; in 7: 1; faster in all 8: 1; in 7: 7 |
| pressure p95 | slower in all 8: 1; in 7: 0; faster in all 8: 0; in 7: 8 | slower in all 8: 0; in 7: 2; faster in all 8: 2; in 7: 7 |
| isolated p50 | slower in all 8: 0; in 7: 1; faster in all 8: 1; in 7: 3 | slower in all 8: 0; in 7: 0; faster in all 8: 2; in 7: 8 |
| isolated p95 | slower in all 8: 0; in 7: 0; faster in all 8: 0; in 7: 2 | slower in all 8: 0; in 7: 2; faster in all 8: 0; in 7: 2 |

No case is slower in all eight cells against the candidate, at either quantile, in either
stage, in either execution (on Attempt331's binary: none slower in all eight in A/A or A/B;
slower in seven: 7 case-quantiles in A/B, 5 in A/A). The one case that is slower in all eight
is in the control: `shape-null-check` at pressure p95, +0.99 ms on 7.2 ms, a binary against
its own copy. The candidate's cases slower in seven of eight on the final binary, all five:
`shape-incoming` (pressure p50, +1.04 ms on 2.3 ms), `localized-late/global-wide-four-properties`
(pressure p95, +1.42 ms on 5.9 ms; the control has the same case *faster* in seven of eight),
`zero/global-wide-name-pair` (pressure p95, +1.09 ms on 4.7 ms),
`targeted/global-wide-aliased` and `targeted/global-wide-caller-class` (isolated p95, +0.13
and +0.17 ms on 1.6 ms). Each executes fewer instructions than the base (by 1.9%, 3.3%,
25.3%, 5.8% and 7.1%); the control has 1 case slower in seven of eight and 28 faster in seven.

The seven cases with a base pressure p50 of 50 ms or more, final binary; base → candidate
role as medians of the eight cells, then the median of the eight differences and the number
of cells in which the candidate role is slower:

| Case | p50: A/A | p50: A/B | p95: A/A | p95: A/B |
| --- | --- | --- | --- | --- |
| `shape-group-count` | 255.7 → 243.8 (−9.6 ms; 2/8) | 264.5 → 246.3 (−15.7 ms; 1/8) | 337.2 → 300.3 (−45.7 ms; 1/8) | 324.1 → 313.9 (−9.4 ms; 1/8) |
| `shape-with-aggregate` | 261.1 → 254.1 (−12.0 ms; 1/8) | 256.2 → 257.6 (+8.6 ms; 5/8) | 314.8 → 300.0 (−25.5 ms; 1/8) | 323.1 → 328.6 (+18.7 ms; 6/8) |
| `shape-count-traversal` | 176.7 → 167.0 (−7.2 ms; 1/8) | 178.3 → 173.0 (−2.1 ms; 4/8) | 206.0 → 191.1 (−7.2 ms; 1/8) | 202.5 → 206.4 (+0.3 ms; 4/8) |
| `schema-relationship-histogram` | 176.3 → 166.7 (−8.8 ms; 1/8) | 180.3 → 173.7 (−7.9 ms; 3/8) | 340.8 → 324.4 (−2.6 ms; 3/8) | 345.6 → 341.4 (−16.6 ms; 3/8) |
| `shape-equality` | 124.5 → 120.3 (−3.1 ms; 2/8) | 127.9 → 127.9 (+1.2 ms; 4/8) | 145.8 → 145.8 (+3.0 ms; 5/8) | 149.3 → 146.9 (−4.7 ms; 3/8) |
| `shape-traverse-filtered` | 75.7 → 69.7 (−4.9 ms; 3/8) | 76.2 → 75.6 (+1.0 ms; 4/8) | 96.6 → 100.6 (+0.5 ms; 4/8) | 109.3 → 104.0 (−6.1 ms; 2/8) |
| `targeted/global-wide-four-properties` | 82.3 → 71.6 (−5.0 ms; 4/8) | 80.4 → 78.7 (−3.8 ms; 4/8) | 118.5 → 115.0 (−0.5 ms; 4/8) | 122.9 → 123.8 (+1.2 ms; 5/8) |

Read with its control, this table does not rank the candidate: in this execution the copy of
the base came out ahead of the base for most of these cases (the median over all 73 of the
per-case median difference is −0.231 ms at p50 and −0.479 ms at p95 in A/A, −0.110 and −0.025
ms in A/B), which is the size of what the protocol attributes to nothing. The case that stands
against the candidate is `shape-with-aggregate`: +8.6 ms at p50 (slower in 5 of 8 cells) and
+18.7 ms at p95 (6 of 8), where the control has it faster in 7 of 8. On Attempt331's binary
the same case was −5.1 ms at p50 (3 of 8) and +0.9 ms at p95 (4 of 8) while the control had it
+27.9 ms at p95 (5 of 8), and the two binaries execute the same 335.82 M instructions for it,
0.03% fewer than the base's 335.93 M. `shape-group-count`, whose p95 the review found 20 to 47
ms slower at `78762ca`, is −9.4 ms here (slower in 1 of 8) and was +2.6 ms (5 of 8) on
Attempt331's binary, with the control at −45.7 ms and +29.1 ms: a copy of the base moves this
case's p95 by more than either candidate does.

By the tolerance rules of `CLAUDE.md` (100 ms or 5%, p50 and p95 as intervals over a round's
two base and two candidate cells, a cheap case's tail from the isolated stage), every one of
the eight A/B rounds passes all 73 cases at p50 and at p95 and all 66 collision bounds.

| Resource, candidate role against base role, final binary | A/A, 8 runs | A/B, 8 runs |
| --- | --- | --- |
| Load CPU | −11.8% to +5.0%, median −2.0%; order ab median +2.6%, ba −6.0% | −10.8% to +8.8%, median +1.6%; order ab median +5.9%, ba −6.5% |
| Load peak RSS | −0.1% to +0.5% | −0.4% to +0.3% |
| Query-lifetime CPU | −10.3% to +2.4%, median −3.1% | −5.9% to +3.1%, median −2.6% |
| Query-lifetime peak RSS | −0.2% to +0.4% | −0.6% to +0.1% |
| Pressure-stage CPU | −8.9% to −3.0%, median −5.1% | −6.7% to +5.5%, median −1.2% |

Peak RSS is within 0.6% of the base in all 16 A/B runs of both executions, loading and query
lifetime. CPU is not decided by these runs and cannot be on this host: the load CPU of one
binary differs from that of its own copy by −11.8% to +5.0% here and by −9.9% to +12.1% in
the first execution, and it follows the order the two arms ran in: with the candidate role
second its median is +2.6% (A/A) and +5.9% (A/B) here and +5.1% and +7.0% in the first
execution, with it first −6.0% and −6.5% here and −6.9% and −6.0% there, whichever binary it
is. A per-order figure such as the +5.6% and +6.8% the review read off the `78762ca` pair
measures that. What is decided is what CPU is spent
on: fewer instructions than the base for every query case, and 0.32% more for a load.

What this evidence is and is not. It is author-run, on a 4-vCPU container that the protocol
saturates. The counts establish that the engine does less work than the base for every case
of the workload, on the base's own graphs, with identical answers; they are user-space
instructions, not time. The latency rounds establish that no case is slower repeatedly and
that the candidate's "slower in both orders" counts are those of a binary against itself;
they do not establish that every case's p50 and p95 are at or below the base's in every run,
which the base does not achieve against its own copy either (6 to 24 cases slower in both
orders, one slower in all eight cells). The review's host and the hosted gates remain the
independent measurements; the hosted benchmark job runs each revision's own graphs and
reports its timings without gating on them. The JVM side is covered by the large-corpus gates
of `:webgraph:largeCorpusTest` (whole-JAR build, save, mapped load and query within their
limits), which are correctness and limit gates, not a multi-graph latency comparison.

**The complex workload, loading and construction on `649ab7f` (2026-11-30).** The review's
matched local comparison of the base and `2e68eda` (same compiler, the 64 graphs as v2.15.0
built them, the harness's six `complex` queries, 100 requests a case at concurrency 4) had
`bi-dataflow-optional-sinks` slower in both orders (p50 +505 and +1,146 ms, p95 +1,025 and
+591 ms) and the query stage's peak RSS 5.7% and 2.5% higher; its single construction pair
had peak RSS 7.03% higher. Those six queries were outside every count and protocol above.
Four attempts followed (`docs/webgraph-optimization-attempts.md`, Attempts 334 to 337), and
the measurements below, whose protocols, drivers, analysis scripts and every recorded request
are in this PR's history under `docs/pr-229-evidence/` at commit `ea4ac4c`, removed
from the tree by the commit after it. Arms: A the base `70f908c`, A' a byte-identical copy of it, B
`2e68eda`, D `649ab7f` (`835b0055…7cbe8a18`, which a rebuild of the committed tree reproduces),
all built here with rustc 1.97.0.

*What was found and changed.* Counted by function, three of the six cases executed the base's
instructions everywhere but in two functions that call `Graph::node_offset` once per node
(45 and 22.4 instructions a CallSite where the base executes 34 and 17): its bound, added by
this PR, read the node data's length by slicing the map again, which a scan's loop hoists and
a per-node caller cannot. Attempt334 keeps the length beside the data; both are back at the
base's count to the instruction. The optional path's source is the base's; Attempt335 removes
three pieces of work from it that the result never needed and Attempt336 sizes its group table
once.

| Case, 8 graphs, one request, instructions | base | `2e68eda` | `649ab7f` |
| --- | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | 4,229,881,718 | 4,244,453,705 (+0.345%) | 4,233,033,380 (+0.075%) |
| `bi-global-target-support` | 4,958,795,413 | 4,970,620,029 (+0.238%) | 4,959,140,517 (+0.007%) |
| `bi-two-hop-dataflow` | 8,375,672,765 | 8,387,917,608 (+0.146%) | 8,358,768,055 (−0.202%) |
| `bi-dataflow-degree-histogram` | 7,126,333,987 | 7,127,060,184 (+0.010%) | 7,109,772,224 (−0.232%) |
| `bi-dataflow-optional-sinks` | 13,031,510,059 | 13,068,479,148 (+0.284%) | 10,877,420,833 (−16.530%) |
| `bi-dependency-co-use` | 3,210,083,715 | 3,222,943,449 (+0.401%) | 3,203,190,398 (−0.215%) |

The six responses are byte-identical in every arm. A total of these cases moves by about 0.2%
between two processes that execute the same engine code (libc's `memcmp` and `memcpy` and
jemalloc's extent bookkeeping execute a different number of instructions for the same calls),
and by function the +0.075% and +0.007% are those three and 252,052 instructions of
`PartitionPlan::rows`, which the compiler laid out differently; the per-function figures in
the attempts' records are what attributes a change. The 73-case workload on the same binary: every case executes
fewer instructions than the base (median −4.30%, from −36.09% to −0.03%, sum of the medians
5,416.6 M against 5,541.9 M), all 73 responses identical in every repeat. Against the count of
Attempt333 the two large traversals fall by 1.75% and 1.76% and the ten `dense/*` sweeps rise
(eight by 0.6% to 1.6%, two by 0.06% and 0.41%): with Attempt334 the compiler again leaves the
record read out of the sweep's closure, as it does in the base, so the sweep is the base's to
the instruction (6,687,783 and 2,695,217, 71.6 a record) where Attempt331's build had it at
70.0.

*Concurrency 4 over 16 graphs, all six cases.* This host's 15 GiB kills the base server in the
six-case workload over 64 graphs, and the harness accepts only a 64-graph manifest, so the
same six queries and stages were driven over every fourth graph of the v2.15.0-built corpus:
four blocks in the orders of a Latin square, 100 pressure requests a case and run, 400 samples
per case and arm, no failed request, every body hash equal.

| Pooled over an arm's four runs, ms | A p50 / p95 | A' | B | D |
| --- | --- | --- | --- | --- |
| `bi-caller-dependency-rollup` | 1547 / 1868 | 1541 / 1907 | 1547 / 1904 | 1539 / 1895 |
| `bi-global-target-support` | 1972 / 2343 | 1969 / 2348 | 1955 / 2318 | 1932 / 2352 |
| `bi-two-hop-dataflow` | 1611 / 2034 | 1572 / 2030 | 1566 / 1974 | 1570 / 1997 |
| `bi-dataflow-degree-histogram` | 2411 / 2937 | 2374 / 2826 | 2435 / 2880 | 2380 / 2832 |
| `bi-dataflow-optional-sinks` | 4796 / 5373 | 4788 / 5370 | 4837 / 5538 | 4226 / 4789 |
| `bi-dependency-co-use` | 1625 / 1958 | 1610 / 1971 | 1604 / 1993 | 1614 / 1961 |

`bi-dataflow-optional-sinks`: B against A is +40 ms at p50 and +165 ms at p95, above A in
three and in all four blocks (INDETERMINATE under the 100 ms / 5% tolerance: the direction
the review found, at a quarter of its data); D against A is −571 ms (−11.90%) at p50 and
−584 ms (−10.87%) at p95, below A in all four blocks, PASS on both. For the other five, D
against A is PASS or INDETERMINATE on both quantiles and none is FAIL; the pooled differences
are −41 to −8 ms at p50 and −105 to +27 ms at p95, where A' against A gives −38 to −4 and
−111 to +39. The pressure stage of a run, D against A per block: wall −6.59%, −5.75%, −5.00%,
−3.17%; server CPU −7.18%, −5.54%, −4.98%, −2.81% (PASS at 5%); minor faults −6.42%, −6.22%,
−6.68%, −6.23%.

The highest anonymous RSS of that stage was above A's in all four blocks for D (+13.05%,
+1.80%, +10.34%, +5.21%; A' +5.28%, +1.24%, +4.74%, −2.30%), and D's lowest run (5.36 GiB) was
above every run of the other three arms. All 16 runs had shuffled their requests with one
seed, so an arm whose requests take a different time met a different set of coincidences, the
same ones in each of its runs: a defect of the protocol, which leaves its memory figures
unable to tell the binary from the order. A second
part, declared before it ran with what would count either way, gave A and D four other
orders:

| Request order | highest RssAnon A → D, GiB | server CPU | minor faults |
| --- | --- | ---: | ---: |
| 11 | 5.01 → 4.69 (−6.42%) | −1.73% | −5.61% |
| 12 | 5.19 → 5.44 (+4.76%) | −6.36% | −6.48% |
| 13 | 5.62 → 5.44 (−3.22%) | −6.38% | −7.35% |
| 14 | 5.27 → 4.91 (−6.76%) | −2.66% | −5.96% |

D is above A in one order of four (median −4.82%; INDETERMINATE at 5%, PASS at 10%). The
criterion declared for this part reads that as the order and not the binary; what it shows is
narrower: the excess of the first part does not recur under four other orders. It does not
show why D was above A under the first one, whose four blocks (two of them more than 5% above
A in VmHWM, +12.40% and +10.83%) stand as measured. With identical overlap (four identical
requests started together, one server per arm, three rounds a case) a case's increase over
the server's idle level is the same for D as for A or below it, and D's idle level was
0.13 GiB higher in that one process. Pooled over the four orders `bi-dataflow-optional-sinks`
is 4903 → 4303 ms at p50 and 5535 → 4901 at p95; the largest increases among the others are
`bi-caller-dependency-rollup` at p50 (+36 ms) and `bi-global-target-support` at p95 (+59 ms).

*Concurrency 4 over the 64 graphs, four cases.* On `649ab7f` the review's host has
`bi-dataflow-optional-sinks` and `bi-dependency-co-use` faster than the base and the query
stage's peak RSS 10.8% and 3.2% lower, and `bi-caller-dependency-rollup`,
`bi-global-target-support` and `bi-two-hop-dataflow` slower at both quantiles in both orders
(`bi-global-target-support` p95 by 1,777 and 1,950 ms). Those three and
`bi-dependency-co-use` fit four at a time over all 64 graphs here (the other two do not), so
they were run so: 60 pressure requests a case and run, four blocks in Latin-square order, a
different request order per block and the same one for the four arms of a block, 240 samples
per case and arm, no failed request, every body hash equal.

| Pooled, ms | A p50 / p95 | A' | B | D | D against A, p50 and p95 | blocks D above A, p50 / p95 |
| --- | --- | --- | --- | --- | --- | --- |
| `bi-caller-dependency-rollup` | 7654 / 8741 | 7589 / 8700 | 7503 / 8488 | 7591 / 8622 | −63 ms (−0.82%), −119 ms (−1.36%) | 1/4, 2/4 |
| `bi-global-target-support` | 9135 / 10347 | 9126 / 10052 | 8933 / 10095 | 9049 / 9826 | −86 ms (−0.94%), −521 ms (−5.03%) | 1/4, 2/4 |
| `bi-two-hop-dataflow` | 6430 / 7788 | 6431 / 7515 | 6180 / 7078 | 6193 / 7200 | −237 ms (−3.68%), −588 ms (−7.55%) | 0/4, 0/4 |
| `bi-dependency-co-use` | 7306 / 8475 | 7216 / 8395 | 6950 / 8260 | 7230 / 8151 | −76 ms (−1.04%), −324 ms (−3.83%) | 1/4, 1/4 |

D against A is PASS at p50 for all four and PASS or INDETERMINATE at p95, none FAIL; server
CPU −7.29%, −0.17%, −1.97%, −1.14% per block (PASS at 5%); highest RssAnon +2.09%, +2.63%,
−0.58%, +4.09% (PASS at 5%; A' against A +2.44%, +1.92%, +0.78%, +1.89%). D against B is not
below B everywhere: `bi-dependency-co-use` p50 is above B's in all four blocks (+280 ms pooled,
+4.03%, INDETERMINATE), on a path none of the three attempts touches and for which D executes
fewer instructions than B. The slowdown the review measured for three of these cases does not
appear here. This is not its measurement: the two heaviest queries are absent, and with them
whatever they do to the requests beside them, and it is another host.

*Attempt337, on `10c6474` (`9d2df4e5…f8c867c1`).* The review's three slower cases have no
cause here, in the counts or in the runs above, so the fourth attempt does not chase one: it
removes work those cases share. A binding row hashes a variable's name before it compares a
key, and every stage asks its rows by name; a row of up to eight bindings is now compared
key by key at those sites. Its raw records are in this PR's history under
`docs/pr-229-evidence/attempt337/` at commit `50b2f5a`, removed from the tree by the
commit after it.

| Case, 8 graphs, one request, instructions | base | `649ab7f` | `10c6474` |
| --- | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | 4,229,881,718 | 4,233,033,380 (+0.075%) | 3,854,147,145 (−8.883%) |
| `bi-global-target-support` | 4,958,795,413 | 4,959,140,517 (+0.007%) | 4,557,476,793 (−8.093%) |
| `bi-two-hop-dataflow` | 8,375,672,765 | 8,358,768,055 (−0.202%) | 7,355,039,505 (−12.186%) |
| `bi-dataflow-degree-histogram` | 7,126,333,987 | 7,109,772,224 (−0.232%) | 6,398,399,880 (−10.215%) |
| `bi-dataflow-optional-sinks` | 13,031,510,059 | 10,877,420,833 (−16.530%) | 9,507,877,525 (−27.039%) |
| `bi-dependency-co-use` | 3,210,083,715 | 3,203,190,398 (−0.215%) | 3,042,957,217 (−5.206%) |

The six responses are byte-identical. The 73 cases on the same binary: every one below the
base (median −6.74%, from −42.45% to −0.12%; sum of the medians 5,481.2 M against 5,541.9 M),
all responses identical in every repeat. Against `649ab7f`, 32 cases fall by more than 1% (to
−20.70%) and four rise by more than 1%: `shape-count-traversal` and
`schema-relationship-histogram` by 1.69% each (2,173.9 M → 2,210.8 M; 0.97% and 0.96% below
the base), all of it in the closure of `PartitionPlan::rows`, a function this attempt does
not edit and the compiler laid out differently, and two zero-hit cases of a third of a
million instructions by 1.2%. The hosted gate's 73 responses for `10c6474` (run 46449878473)
are the same digests as for every earlier head.

Concurrency 4 over 16 graphs, all six cases, as above but with a request order per block
(four blocks in Latin-square order, the four arms of a block serving the same order): base A,
its copy A', `649ab7f` D, `10c6474` E; 400 samples per case and arm, no failed request, every
body hash equal.

| Pooled, ms | A p50 / p95 | A' | D | E | E against A, p50 and p95 | blocks E above A, p50 / p95 |
| --- | --- | --- | --- | --- | --- | --- |
| `bi-caller-dependency-rollup` | 1594 / 1920 | 1601 / 1905 | 1593 / 1892 | 1468 / 1769 | −126 ms (−7.90%), −151 ms (−7.86%) | 0/4, 0/4 |
| `bi-global-target-support` | 2017 / 2386 | 2027 / 2369 | 2022 / 2379 | 1851 / 2154 | −166 ms (−8.23%), −232 ms (−9.73%) | 0/4, 0/4 |
| `bi-two-hop-dataflow` | 1631 / 2006 | 1640 / 1980 | 1606 / 1952 | 1370 / 1750 | −261 ms (−15.99%), −257 ms (−12.79%) | 0/4, 0/4 |
| `bi-dataflow-degree-histogram` | 2488 / 2924 | 2467 / 2880 | 2486 / 2883 | 2264 / 2626 | −224 ms (−9.01%), −298 ms (−10.18%) | 0/4, 0/4 |
| `bi-dataflow-optional-sinks` | 5007 / 5604 | 4955 / 5518 | 4402 / 4918 | 3972 / 4521 | −1035 ms (−20.68%), −1083 ms (−19.32%) | 0/4, 0/4 |
| `bi-dependency-co-use` | 1712 / 2038 | 1718 / 2024 | 1721 / 2029 | 1662 / 1984 | −50 ms (−2.91%), −54 ms (−2.66%) | 0/4, 1/4 |

E against A is PASS at p50 for all six and at p95 for five (`bi-dependency-co-use` p95 is
INDETERMINATE, as A' against A is for it). The pressure stage of a run, E against A per
block: wall −11.31%, −13.76%, −14.66%, −11.36%; server CPU −11.42%, −13.78%, −14.62%, −11.44%
(PASS at 5%); minor faults −8.38%, −9.64%, −8.36%, −7.24%. Highest RssAnon: −4.30%, −5.29%,
+3.28%, +2.97% (INDETERMINATE at 5%, PASS at 10%; A' against A +2.21%, −0.94%, +0.53%,
+3.31%, INDETERMINATE at both), and D against A, which had been above it in all four blocks
of the one-order protocol, −4.69%, +1.34%, −2.57%, −3.64% here. This is 16 graphs on this
host; the review's repeat on its own, with a control arm and rotated positions, is the
measurement of the frozen protocol.

*Attempts 338 and 339, on `264d5b1` (`9e4d84a1…35651601`).* The review's repeat on `10c6474`
had every p50 below the base and `bi-global-target-support` p95 above it in all four blocks
(+308 to +512 ms), which its own position analysis could not assign to the binary or to the
company the requests keep, and which no run on this host shows. Comparing the head with the
base had nothing left to say about that case, so it was profiled alone: 45% of one request
was the output of its groups, each of which cloned its first row, renamed its aggregates,
rebuilt its output row by insertion and copied it back for an ORDER BY the query does not
have, and the base does the same. Attempt338 fills a group's row from one that has the keys
and reads the first row only when an item does; Attempt339 orders two strings by their bytes
unless the first difference is where UTF-16 disagrees. The raw records are in this PR's
history under `docs/pr-229-evidence/attempt338-339/` at commit `b744e59`, removed from the
tree by the commit after it.

| Case, 8 graphs, one request, instructions | base | `10c6474` | Attempt338 | Attempt339 |
| --- | ---: | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | 4,229,881,718 | 3,854,147,145 (−8.883%) | 2,402,461,801 (−43.203%) | 2,302,581,147 (−45.564%) |
| `bi-global-target-support` | 4,958,795,413 | 4,557,476,793 (−8.093%) | 2,794,374,608 (−43.648%) | 2,569,923,484 (−48.174%) |
| `bi-two-hop-dataflow` | 8,375,672,765 | 7,355,039,505 (−12.186%) | 7,288,451,545 (−12.981%) | 7,288,469,237 (−12.981%) ¹ |
| `bi-dataflow-degree-histogram` | 7,126,333,987 | 6,398,399,880 (−10.215%) | 6,377,276,676 (−10.511%) | 6,393,525,386 (−10.283%) |
| `bi-dataflow-optional-sinks` | 13,031,510,059 | 9,507,877,525 (−27.039%) | 9,486,426,329 (−27.204%) | 9,483,718,383 (−27.225%) |
| `bi-dependency-co-use` | 3,210,083,715 | 3,042,957,217 (−5.206%) | 2,897,143,376 (−9.749%) | 2,637,755,204 (−17.829%) |

¹ The run that counted the other five read 7,338,391,740 for this case, and two more
processes of the same binary 7,288,469,237 and 7,288,422,934: every row of a request shares
one SipHash key, and in the first process two variable names of one length fell on the same
tag (779,985 more `memcmp` calls from the row's `entry`, the number of rows one stage of the
matcher extends). The six responses are byte-identical in every count.

The 73 cases on the same binary (64 graphs, five requests a case), all responses identical in
every repeat: against the base, median −6.35%, from −41.28% to +0.11%, 65 cases more than 1%
below it and none more than 1% above. Two cases that were below the base at `10c6474` are no
longer: `shape-group-count` +0.11% (329.19 M → 329.55 M) and `shape-with-aggregate` +0.01%.
On 8 graphs the first reads 52.96 M at `10c6474`, 53.06 M at Attempt338 and at Attempt339, and
53.10 M at the base: the rise is 0.75 M instructions (64 graphs) in the self cost of
`bounded_call_site_groups`, which neither attempt edits and which makes the same calls.
Against `10c6474`, nine cases fall by more than 1% (`shape-order-by` −35.5%, the two schema
histograms −12.3% and −11.6%, `shape-count-traversal` −1.77%) and six requests of 0.2 M to
3.3 M instructions rise by more than 1% (3,500 to 41,000 instructions each, the largest
+2.03%), with about twenty more of that size rising by 0.5% to 1%: `IndexMap::get` is a
function of its own in this build where it was inlined before. Neither is chased. The hosted
gate's 73 responses for `264d5b1` (run 46513966615) are the same digests as for every earlier
head, and its other 14 checks pass.

Concurrency 4 over 16 graphs, all six cases, in the harness's own request order (the six
cases in catalog order, 100 times, four workers; the order the review's host serves, which no
earlier protocol of mine did): base A, its copy A', `10c6474` E, Attempt339 F; four blocks in
Latin-square order, 400 samples per case and arm, no failed request, every body hash equal.

| Pooled, ms | A p50 / p95 | A' | E | F | F against A, p50 and p95 | blocks F above A, p50 / p95 |
| --- | --- | --- | --- | --- | --- | --- |
| `bi-caller-dependency-rollup` | 1524 / 1726 | 1529 / 1748 | 1407 / 1625 | 1074 / 1261 | −450 ms (−29.51%), −465 ms (−26.96%) | 0/4, 0/4 |
| `bi-global-target-support` | 1872 / 2130 | 1873 / 2126 | 1787 / 2096 | 1308 / 1524 | −564 ms (−30.12%), −606 ms (−28.44%) | 0/4, 0/4 |
| `bi-two-hop-dataflow` | 1460 / 1707 | 1444 / 1743 | 1326 / 1641 | 1417 / 1704 | −42 ms (−2.90%), −3 ms (−0.18%) | 0/4, 2/4 |
| `bi-dataflow-degree-histogram` | 2439 / 2747 | 2445 / 2732 | 2264 / 2550 | 2236 / 2538 | −203 ms (−8.31%), −209 ms (−7.60%) | 0/4, 0/4 |
| `bi-dataflow-optional-sinks` | 4726 / 5138 | 4707 / 5111 | 3789 / 4201 | 3920 / 4339 | −806 ms (−17.05%), −798 ms (−15.53%) | 0/4, 0/4 |
| `bi-dependency-co-use` | 1728 / 1971 | 1724 / 1985 | 1632 / 1887 | 1597 / 1839 | −131 ms (−7.56%), −132 ms (−6.69%) | 0/4, 0/4 |

F against A is PASS at p50 for all six and at p95 for five; `bi-two-hop-dataflow` p95 is
INDETERMINATE (A's runs 1760 1669 1744 1645, F's 1657 1654 1752 1722), as A' against A is for
it. By queue position, `bi-global-target-support` in F took longer than the same position in
A at 0, 1, 0 and 0 of 100 positions per block, the median of the paired differences −601,
−601, −557 and −517 ms (A' against A: 52, 40, 48 and 59 positions; +7, −58, −10, +42 ms). The
pressure stage of a run, F against A per block: wall −18.17%, −16.70%, −14.05%, −14.52%;
server CPU −18.15%, −17.23%, −14.02%, −14.67% (PASS at 5%); minor faults −7.79%, −7.35%,
−7.35%, −7.62%. Highest RssAnon +5.23%, +0.37%, +1.73%, −2.72% (INDETERMINATE at 5%, PASS at
10%; A' against A +6.12%, +1.01%, +1.60%, −2.74%, the same verdicts); against E it is +0.54%,
+3.44%, +6.90%, +3.13% (INDETERMINATE at 5%, PASS at 10%), E having been below A where F is
level with it.

Against its parent F is not better everywhere, and that is the instrument the review's
question was about. `bi-two-hop-dataflow` p50 is 1326 ms in E and 1417 ms in F, above E in
all four blocks (+91 ms pooled, INDETERMINATE), and `bi-dataflow-optional-sinks` 3789 ms and
3920 ms, above E in all four (+130 ms, INDETERMINATE; p95 +138 ms, three blocks of four),
although one request of either executes the same instructions in both binaries (−0.9% and
−0.2%). A diagnostic declared after that table and before its first run serves only the three
cases the attempts do not change (two-hop, degree, optional; 60 requests a case at
concurrency 4 in catalog order; E F F E F E E F), so that both arms keep the same company:

| Three unchanged cases alone, pooled ms | E p50 / p95 | F p50 / p95 | F against E | pairs with F above E, p50 / p95 |
| --- | --- | --- | --- | --- |
| `bi-two-hop-dataflow` | 1355 / 1746 | 1380 / 1723 | +25 ms (+1.87%), −23 ms (−1.30%) | 2/4, 2/4 |
| `bi-dataflow-degree-histogram` | 2407 / 2835 | 2333 / 2732 | −74 ms (−3.07%), −103 ms (−3.62%) | 1/4, 2/4 |
| `bi-dataflow-optional-sinks` | 4000 / 4496 | 3989 / 4513 | −11 ms (−0.29%), +17 ms (+0.37%) | 2/4, 2/4 |

Interval verdicts F against E: PASS for the p50 of two-hop and degree, INDETERMINATE for the
other four quantiles, E's own four runs differing by more than the tolerance among themselves
(optional p50 3895 to 4143 ms); the stage's wall −0.78% and server CPU −0.70%. With the
company held equal the two cases are not slower in F: by the reading declared before the
runs, the +91 ms and +130 ms of the six-case table are what the same requests cost beside
different neighbours once two of the six cases take 30% less time in a closed loop of a fixed
number of requests. A case's latency in that loop is therefore not a property of the case's
code alone, and "the same sign in four blocks of four" can be produced by shortening its
neighbours; this shows the mechanism on this host with an order of the harness, not that it
is what the review's host measured for `bi-global-target-support` at `10c6474`.

Not established: 64 graphs with all six cases, which this host cannot hold, and the review's
host, whose measurement of `264d5b1` under its frozen protocol is the one that decides.

*Earlier on `2e68eda`, before the attempts* (the 73-case workload and loading, on the 64
base-built graphs, arms A, A' and B): loading to readiness in 24 rotated blocks, CPU of B
against A per block from −3.82% to +3.75% (median +0.40%; A' against A −5.39% to +3.27%), none
above +5%, INDETERMINATE at 5% for B and for A' alike and PASS at 10%; VmHWM within 0.39% in
every block, PASS at 5%. Four graphs loaded to readiness execute 0.27% more instructions than
the base on both corpora (44,034 M against 43,917 M; 44,015 M against 43,897 M), unchanged by
Attempts 334 and 335 (336 is not on that path). Sustained closed loop at concurrency 4, 18 runs of 36,500 requests, none failed:
p50, p95 and p99 PASS for all 73 cases, B's pooled p50 higher than A's in 2 cases (the control
52), p95 in 23 (45), p99 in 30 (38); requests per second +1.01% and server CPU −1.29% (medians
of six blocks). One request at a time, interleaved across live servers, 100 rounds a case: no
case's median paired difference beyond max(1 ms, 2%) in either direction, for B or for A'; the
p95 is higher for B in 25 cases and for A' in 33, the two cases the review named among B's
(`shape-group-count` 128.58 → 132.24 ms, `shape-with-aggregate` 140.53 → 142.09). The six
complex queries one at a time over 64 graphs were started twice and stopped by the author
twice (in block 2 of 6, and after block 3 of 6 when the cause above was found); their runs are
kept, the declared statistics need six blocks and are not claimed.

*Construction.* The JMH construction fork (64 graphs, 4 GiB G1), ten forks alternating base
and head (the head's jar built at `649ab7f`, whose `frontend` and `ir` trees are `2e68eda`'s),
each alone on the host, all exiting 0:

| Five forks an arm | base | head |
| --- | --- | --- |
| peak VmHWM, GiB | 2.511, 3.235, 2.442, 2.520, 2.411 | 2.597, 2.826, 2.702, 2.329, 2.152 |
| fork CPU, s | 659.9, 622.4, 639.9, 660.5, 653.9 | 575.6, 546.1, 562.2, 572.3, 562.1 |

Peak RSS: the ratio of the medians is +3.45% and the interval verdict is INDETERMINATE at 5%
and at 10%, which is all ten forks can say when the base's own five span 34%; the head's
highest is below the base's highest and its lowest below the base's lowest. CPU is −14.02% and
wall −15.32% by the medians, PASS at 5%. The review's +7.03% pair lies inside the base's own
spread.

What this evidence is and is not: as above, author-run on a saturated 4-vCPU container. It
establishes on this host that `10c6474` executes fewer instructions than the base for all 79
query cases, with identical answers (`649ab7f`: for 77, and within 0.08% for the other two);
that under concurrency over 16 graphs all six complex cases are faster than the base at p50
in every block, the optional count by about 20%; and that at `649ab7f` no complex case was
slower than the base beyond the tolerance in the two four-arm protocols, nor by more than
59 ms pooled under the four other request orders.
It does not establish the review's 64-graph, six-case result on its own host, where three
cases were slower at `649ab7f`; that measurement stands until it is repeated there with a
control, and `10c6474` has not been measured there at all.

**The measurement of `78762ca`, kept as it was made.** The 73-case multi-graph pressure protocol
(`graphite-benchmark local-query --workload regression --mode measure`: every request spans
64 graphs, concurrency 4, 2 warm-ups and 20 pressure samples per case and arm, then 40
isolated samples at concurrency 1 for a case whose pressure p50 is under 100 ms; nearest-rank
quantiles, complete responses), base `70f908c` against the release binary of `78762ca`, on 64
graphs the base built from the four pinned JARs (legacy layout; `graphs.tsv` SHA-256
`0ff097e6…980eed`), once in each order (binaries: base `560f1641…fb3342`, candidate
`e9bfed4b…74758c`). The reports, the judging script and the loading measurements are in this
PR's history under `docs/pr-229-evidence/final-pressure/` at commit `9c18002` (removed from
the tree by the commit after it, as the earlier evidence was).

*By the rules of `CLAUDE.md`*, declared before the run (a latency within 100 ms or 5% of the
base; p50 and p95 as intervals over the two base and the two candidate cells, FAIL only when
every candidate cell is past every base cell by more than the tolerance; a cheap case's tail
from the isolated stage, its pressure p95 kept as a collision bound):

| | Result |
| --- | --- |
| p50, 73 cases | PASS 73, INDETERMINATE 0, FAIL 0 |
| p95, 73 cases (isolated stage for the 66 cheap ones) | PASS 73, INDETERMINATE 0, FAIL 0 |
| collision bound, 66 cheap cases | PASS 66 |
| errors, incomplete responses | none in either order |

*Without a tolerance*, which is the stricter reading the review holds this PR to, the same
samples say:

| Pressure stage, 73 cases | Slower in both orders | Faster in both | Direction follows the order |
| --- | ---: | ---: | ---: |
| p50 | 18 | 13 | 42 |
| p95 | 16 | 25 | 32 |

The seven cases with a pressure p50 of 50 ms or more, ms, base AB/BA → candidate AB/BA:

| Case | p50 | p95 |
| --- | --- | --- |
| `shape-group-count` | 308.4/273.1 → 266.9/286.5 | 357.2/354.2 → 377.6/401.2 |
| `shape-with-aggregate` | 298.1/257.0 → 286.3/265.2 | 458.4/350.4 → 354.5/312.2 |
| `shape-count-traversal` | 206.0/170.8 → 208.4/178.4 | 234.5/189.0 → 235.6/223.3 |
| `schema-relationship-histogram` | 206.8/169.8 → 188.3/179.4 | 416.4/355.0 → 424.3/343.1 |
| `shape-equality` | 152.8/122.8 → 149.6/129.7 | 184.9/143.1 → 169.8/152.6 |
| `shape-traverse-filtered` | 92.5/68.9 → 96.0/84.6 | 125.4/96.3 → 124.7/105.5 |
| `targeted/global-wide-four-properties` | 94.3/63.0 → 100.7/80.3 | 138.9/124.6 → 150.2/155.8 |

So three of these seven are slower in both orders at p50 (`shape-count-traversal` +2.4 and
+7.6 ms, `shape-traverse-filtered` +3.6 and +15.7, `targeted/global-wide-four-properties`
+6.4 and +17.3) and three at p95 (`shape-group-count` +20.4 and +47.0,
`targeted/global-wide-four-properties` +11.3 and +31.2, `shape-count-traversal` +1.2 and
+34.3); `shape-with-aggregate` is faster in both orders at p95 and, at p50, faster in one order
(298.1 → 286.3 ms) and slower in the other (257.0 → 265.2 ms). Two earlier versions of this
section were wrong here, each against its own table: the first said the review's three cases
were "not slower in either order", the second that `shape-with-aggregate` was "faster in both
orders on both" quantiles. The sentences of the section above are printed by the script that
computes its tables.

What separates the engine from the host in these numbers:
- The base's own two cells differ by more than any of those gaps: `shape-group-count` p50
  308.4 against 273.1 ms, `shape-with-aggregate` p95 458.4 against 350.4. Four workers on four
  processors saturate this host, and a request's pressure latency is the queue it stood in.
- The isolated stage (one worker, 40 samples a case, 67 cases) takes the queue away: the
  median difference of the candidate from the base is −0.008 ms (AB) and −0.062 ms (BA) at
  p50, on a median p50 of 1.6 ms, and +0.094 and −0.021 ms at p95; 13 cases are slower in both
  orders and 21 faster at p50.
- Two more runs of the protocol on the two preceding binaries gave PASS for all 73 cases on
  both quantiles as well, with a different set of cases slower in both orders each time.

| Resource (base AB/BA → candidate AB/BA) | | Per order |
| --- | --- | --- |
| Load CPU | 59.75/54.80 → 59.25/57.85 s | −0.8% / +5.6% |
| Load peak RSS | 3.68/3.68 → 3.69/3.66 GiB | +0.3% / −0.5% |
| Query-lifetime CPU | 108.25/94.47 → 103.27/100.87 s | −4.6% / +6.8% |
| Query-lifetime peak RSS | 4.83/4.82 → 4.81/4.82 GiB | −0.6% / −0.0% |
| Pressure-stage CPU | 32.83/27.42 → 31.27/28.46 s | −4.8% / +3.8% |
| Pressure-stage wall | 9.72/7.88 → 9.10/8.29 s | −6.3% / +5.2% |

Peak RSS is inside the 5% limit in both orders. CPU is not decided by this run: the base's
two cells differ by 9% (load) and 15% (query lifetime), more than the limit, and the
candidate is below the base in one order and above it in the other. Two measurements that do
not depend on the host's scheduling settle the loading side:
- *Instructions* (`valgrind --tool=callgrind`, loading one graph and answering `RETURN 1`):
  base 632.0 M; the candidate before Attempt328 640.1 M (+1.27%), all of it in the forward
  adjacency build, where this PR's check that no arc points past the last node searched every
  decoded row; the candidate now 633.9 M (+0.30%), with the same check done once over the
  whole target array (`docs/webgraph-optimization-attempts.md`, Attempt328).
- *Load-only CPU until the server answers*, base and candidate alternating, three pairs: base
  57.78, 56.71 and 56.18 s; candidate 56.79, 56.76 and 56.23 s (−1.7%, +0.1%, +0.1%). Before
  Attempt328 four pairs gave 0.0%, −2.2%, +7.3% and +5.4%.

What that run could not say, and the section above now does: one AB/BA pair has no control, so
its "slower in both orders" counts (18 and 16) could not be told from what two copies of one
binary give (6 to 21); and its CPU columns compare arms that differ by as much when the binary
is the same.

**Earlier measurements (`6925e90`, `performance-linux.txt`).**

`performance-linux.txt` holds the runs
below, with every case. They are author-run observations on a 4-vCPU cloud container; they are
not the repository's fixture64 gates and they do not establish acceptance.

The review's own measurements on macOS (in the matrix comment on #229) found a slower
`shape-group-count` and `shape-count-traversal` tail on legacy-layout graphs in both orders, and
a construction-fork peak RSS 27% above the base in one pair. Reproducing them here, on graphs
the base built from the four pinned JARs, against base `70f908c`:

| Measurement | Result here |
| --- | --- |
| 73-case pressure protocol (`local-query --workload regression`, 64 graphs per request, concurrency 4), AB and BA | no case exceeds the 100 ms / 5% latency tolerance in both orders; `shape-group-count` p50 245→236 ms (AB) and 212→222 ms (BA), p95 279→307 and 321→295: the direction follows the order |
| Loading CPU and peak RSS, query-lifetime CPU and peak RSS | candidate within 3.3% of base in every pair (load CPU −2.5% and −3.5%; load peak RSS +0.3% and +0.1%; query-lifetime CPU +3.3% and −1.5%; peak RSS −0.4% and +0.1%) |
| `shape-group-count` at concurrency 1, requests interleaved across live servers, three runs of fresh processes (700 paired rounds) | head minus base: −1.4 ± 1.5, −3.7 ± 1.7 and −4.8 ± 1.2 ms on about 145 ms; head is not slower |
| Construction fork, two runs per revision | peak RSS base 2.63 and 3.06 GiB, head 2.18 and 2.48 GiB; the peak is the G1 heap (anonymous memory), and two runs of one revision differ by 14–16% |
| Construction fork again, sampled by phase (Attempt327): base ×3, #229 before the change ×3, after it ×5 | peak RSS base 2.42, 3.38 and 2.50 GiB; before 2.61, 2.90 and 2.43 GiB, with 0.83, 0.58 and 0.08 GiB of files of closed graphs still mapped at the end (base 0.07–0.13 GiB); after 2.44–2.73 GiB, with 0.12–0.18 GiB in every run |

What this does and does not show:
- The tail increase did not reproduce on this host. Two starts of the same binary differ by up
  to 10% on this query, so a comparison with one server per arm measures the process instance
  as much as the revision; interleaving requests across live servers removes that.
- The construction peak's run-to-run spread is larger than the 5% and 10% limits (the base
  alone: 2.42 to 3.38 GiB), so no single pair settles it: the review's first pair was +27%, its
  second, on `afb6c33`, −19.8% (3.30 → 2.65 GiB). Setting the first pair aside as "not
  reproduced" was wrong all the same. Sampling the fork by phase found a component #229 did
  add: its read-back kept the files of graphs it had already closed mapped (0.58–0.83 GiB),
  because nothing collected the old generation any more once the id-sized arrays were gone.
  Attempt327 bounds it (0.12–0.18 GiB in every run) without asking a process that still has a
  graph open for a collection; what remains of the peak is G1's committed heap.
- The host is saturated at concurrency 4 (4 workers on 4 vCPU) and is not the reference
  machine. The two findings stay open against the review's measurements until they are
  repeated there with several server instances per arm, or on the hosted gates.
- The hosted fixture64 gate records report-only timings, which are not acceptance evidence.
- Two experiments came out of the investigation: Attempt326 was not kept, Attempt327 was
  (`docs/webgraph-optimization-attempts.md`).

## 7. Engineering: scheduling-sensitive tests and verification time

| Test | Scheduling condition that failed it | Deterministic replacement |
| --- | --- | --- |
| `CypherExecutionBudgetTest` › execution context cancellation stops graph-free range and unwind work | a second thread cancelled after `Thread.sleep(20)`; on a loaded runner the query finished, or had not started, first | the query cancels itself at its own third checkpoint (`CypherCancellationSignal` callback); asserts the stop at that checkpoint |
| `ExploreGraphArchitectureTest` (serve command blocks until interrupted) | `Thread.sleep(2000)` "to let it start"; a slow runner interrupted before the server joined | spins until the thread is `WAITING` in the server's join (60 s ceiling), then interrupts |
| `tck/src/runner.rs` probe start | `ETXTBSY`: a freshly written probe binary still open in a child another test thread was forking | `spawn_retrying_busy` retries the spawn (10 ms, at most 50 times); test included |
| `benchmark/src/native.rs` stage test | bound the fixed port 18080, so it failed whenever anything else held it (a local server, a parallel test) | the stage takes its port; the test binds an ephemeral one |
| C4 warm-up route tests (`routes.rs`) | waited on real idleness time (`C4_WARM_QUIET`) | `freeze_clock` / `advance_clock` drive the idleness clock |
| `only_one_recoverer_repairs_a_killed_publishers_exact_files` (`cli`, `replace.rs`) | assumed the claim's `flock` free the instant its holder was dropped; a process another test thread forks keeps a copy of the locked descriptor until it execs, so both racing recoverers found the lock held (once in CI on `b57577d`; 48 of 60 runs with 16 threads spawning processes, 0 of 336 run alone) | waits for the lock where it took it for granted, and asserts what `recover` promises: never two winners, and one once nothing else holds the lock. 0 of 60 under the same pressure. `recover` itself is unchanged: declining while the lock is held is its contract |
| `AdapterResolutionHelpersTest` (a second write of an annotation a member already has is refused) | compared two annotation nodes in the graph's iteration order, which is the hash order of ids taken from a counter every test of the JVM shares: the order moved when a new test class (`UnconvertibleBodyTest`) allocated ids first, and one full local check failed on it | the nodes are compared in id order, which is write order whatever the counter held |
| `SplitCallSiteWorkerTest` (interruption during failure cleanup wins without leaving a worker running) | not a test defect: a product race, present on `main`. A failed split execution joined its background worker's body and returned while the worker had yet to leave the active count (the count was kept around the task the join waits for, not inside it). The window is a few instructions wide and opens when waking the caller takes the worker's processor: one full local check failed on it while another build ran, and a 20,000-round stress with every processor busy failed in 1 run of 5 | `executeSplitCallSiteTasks` counts the worker inside the joined task. New test: the worker leaves the count on the test's word, and the execution must not return before it has (fails on the earlier composition every time, passes on the fix) |
| `listener_binds_default_ipv4_and_explicit_ipv6_loopback` (`serve.rs`) | not scheduling: the host. The test excuses a host without IPv6 by the error kind, and a kernel built without the address family answers `EAFNOSUPPORT`, which std maps to no kind of its own, so the test failed on such a host (this PR's development container; on `main` too) | the excuse also takes that error number, and a test of its own pins that a port in use or a refused permission still fails |
| `BoundedParallelCallSiteScanTest` (two counts in `RawCallSiteScanAssertions.kt`) | "at least one worker was aborted" held only for some interleavings: in the projection case whichever worker accounted first failed, and when that was the background worker the inline one had already finished its range; in the interruption case the workers were released together with the interrupt and could finish before the interrupted request ran again. Under four CPU hogs the base failed 0 of 34 runs and #229 6 of 84 on the first count and once in 124 on the second; one full local check failed on it | the inline worker is the one that fails and the background worker waits for it to leave; the workers are released once the request has taken the interruption (its interrupt flag is cleared and it waits again); both counts are exact, and 60 runs under the same load pass |
| `ClosedGraphMappingsTest` (closing mapped graphs past the budget unmaps the files of those nothing holds) | expected one collection request per close after the first, which holds only while no collection of the JVM's own runs between two closes: one that does releases the graph closed before, and the next close has nothing to ask for. One full local check failed on it on a busy host (4 requests of 5); with a collection forced between the closes the old assertion gets 0 | each closed graph is held until the close after its own, so that close finds it counted and asks whatever the collector did; the test waits for the files of every graph it has let go. With the forced collections it passes |
| `apple_build_prepares_nested_output_and_refuses_blocked_parent_before_building` (`cli`, `build.rs`) | wrote a stub frontend and ran it at once; a child another test thread forked while this process held the stub open for writing kept that descriptor until its exec, and the run failed with `Text file busy` (once in CI on `64fe79a`; the same cause as the TCK probe above) | `test_stub::write_stub` writes a stub from a child shell, so this process never holds it open for writing and no fork of it can; used by every test of the CLI that writes a stub and runs it. Its own test writes and runs 200 stubs while eight threads fork without pause: written the old way it fails in each of three runs, written this way it cannot |

**Verification time.** `.github/scripts/verify-affected.py` maps the changed files to the
crates and Gradle projects that can observe them, and runs the Rust and JVM groups in
parallel. Some plans:

| Change set | Checks planned |
| --- | --- |
| docs only | none |
| `backend/explore` route | `graphite-explore`, `graphite-cli` |
| `backend/storage` reader | storage, cypher, explore, cli, tck |
| `frontend/jvm/webgraph` | `:webgraph`, `:query`, `:explore` |
| `frontend/jvm/core` | all 7 Gradle projects |
| build files, the storage schema, or `--all` | everything, including `npm test` |

**The complete path, measured.** The complete path is CI: every job below runs on every PR. On
`6925e90` (hosted runners, one run):

| Job | Wall | Largest steps |
| --- | ---: | --- |
| Run unit tests | 20.2 min | `./gradlew check` 18.7 min |
| Rust | 19.8 min | JVM-to-native interoperability 5.4, JVM frontend and fixture build 3.6, CLI differential 3.2, unit tests 1.9 |
| Apple frontend (three jobs) | 5.8 min | |
| JavaScript artifact frontend (three jobs) | 3.5 min | |
| Cypher TCK | 1.1 min | |
| Benchmark correctness and OOM | 31.9 min | the matched base/head run 29.9 |

Inside `./gradlew check`, by the log's task timestamps: `:webgraph:test` 8.75 min,
`:webgraph:largeCorpusTest` 3.77, `:sootup:test` 1.33, everything else under half a minute
each. `:webgraph:test` is 84 classes, each in its own JVM, one after another; one of them, the
Android SDK gate, is 274 s of the 413 s of test time, and the other 83 spend about as long
starting JVMs as running tests.

**Shortened, with every check kept.**

| Change | Before | After | Measured |
| --- | ---: | ---: | --- |
| `:webgraph:test` runs two classes at a time (`maxParallelForks = 2`); each class still gets a fresh 4 GiB JVM, so the Android gate proves what it proved | 9 min 24 s | 7 min 10 s | locally, 4 vCPU, `--rerun-tasks`; 84 classes, 481 tests, 0 failures, coverage 8403/8403 lines both times |
| The CLI differential runs four cases at a time, each worker on its own copy of the graph so no two JVMs write derived files into one directory | 2 min 07 s | 1 min 05 s | locally; 228 of 228 both times, and still 168 of 228 on the baseline's two CLIs |

Neither removes or weakens a check. `:webgraph:largeCorpusTest` stays serial: its three gates
time whole-JAR builds and must not share the host.

**The complete path on hosted runners, before and after.** Wall time of every first-attempt
run of each workflow that ran every job (collected 2026-11-29 from the Actions API; minutes,
`min / median / max`). "Before" for the two jobs this PR changed is this PR's own runs before
`b57577d` (the commit that runs two test classes and four differential cases at a time);
`main` is the same workflows on pushes to `main`, which this PR's base is.

| Workflow | `main` | #229 before `b57577d` | #229 after |
| --- | --- | --- | --- |
| Run unit tests (`build.yml`) | 12.8 / 19.1 / 19.8 (14 runs) | 16.3 / 17.5 / 22.4 (12) | 14.1 / 16.4 / 21.4 (10) |
| Rust (`rust.yml`) | 8.8 / 11.7 / 18.3 (13) | 15.3 / 18.4 / 21.4 (18) | 14.7 / 16.1 / 20.7 (18) |
| Benchmark correctness and OOM | no runs on `main`; other PRs of 11-14 to 11-16: 25.9 / 31.9 / 40.1 (10) | | 27.3 / 29.4 / 35.3 (9) |
| Apple frontend | 8.0 / 10.4 / 17.1 (7, none since 11-14) | | 5.6 / 6.6 / 8.0 (15) |
| JavaScript artifact frontend | 3.1 / 4.2 / 7.2 (15) | | 3.0 / 3.8 / 4.5 (15) |
| Cypher TCK | 0.8 / 1.0 / 2.2 (15) | | 0.9 / 1.1 / 1.2 (15) |

What the numbers say, and do not:
- The complete path is its longest job, the benchmark: a median of 29.4 minutes here against
  31.9 on the PRs before this one. It builds 64 graphs with each of two revisions and this PR
  does not change how; the difference is within the spread of either group.
- The unit-test job's median went from 17.5 to 16.4 minutes across the change and is 2.7
  minutes under `main`'s (19.1), with the tests this PR adds. Both groups are
  bimodal (about 14-16 or 19-22 minutes for runs minutes apart: the runner, not the
  revision), so a single pair proves nothing and the medians are the comparison.
- The Rust job's median went from 18.4 to 16.1 minutes across the change, and is 4.4 minutes
  *over* `main`'s (11.7). That is the price of checks this PR added to the job and `main`
  does not run: the CLI differential over two graphs (238 cases each, about 4 minutes
  together), the completeness, importer-interoperability and wiring end-to-end checks, and
  the JVM frontend build they need. The job is not on the longest path (the benchmark is),
  so the complete path did not grow by it.
- `main`'s runs are push events and mostly from 11-12 to 11-16; this PR's are `pull_request`
  events on the merge ref. Durations include queueing. `rust.yml` does not cancel superseded
  runs, so some of this PR's runs overlapped.

**Not addressed.**
- The benchmark job is the longest path and is unchanged: it builds 64 graphs twice. Reusing
  the base revision's graphs across runs would halve it and would also put a cache between a
  trusted-base gate and its inputs; that trade is not made here.
- `:webgraph:test` is still bounded by the Android gate (4.5 min in one class).
- `verify-affected.py` shortens the first feedback loop for a narrow change; it does not
  shorten the complete path.

## 8. Framework-semantic extension boundary

**Reproducer (baseline source, `70f908c`).** The README told an extension to call
`context.addMemberAnnotation(...)`, and the SPI's own documentation named
`GraphiteContext.writer`. Neither existed: `GraphiteContext` offered `toMethodDescriptor`, `log`
and `resources`, so an extension could read a class and write nothing. The extension mechanism
carried no framework knowledge into any graph.

**Candidate.** `GraphiteContext.addMemberAnnotation(className, memberName, annotationFqn,
values)` records a fact through the one path a bytecode annotation takes
(`NodeMetadata.recordAnnotation`): member metadata plus an `Annotation` node, normalized,
persisted, and visible to `Graph.memberAnnotations`, to Cypher and to the views derived from
annotations. A context without a class, member or name is refused.

**One conflict policy (review).** The metadata is keyed by (class, member, name) and a second
write replaced the entry while the graph kept a node for each, so after a save and a load
`Graph.memberAnnotations` said `/second` and `MATCH (a:Annotation)` returned `/first` and
`/second`. A name the member already has is now refused before either representation is
written: at the call (`IllegalArgumentException`) when an extension or the bytecode already
recorded it, and when the build commits the extensions' annotations (`IllegalStateException`,
none of them written) when the class was read after the extension named it. Extension writes
are held until every class is read, so the outcome does not depend on class order. The
sootup module now exposes `sootup.core` as API: the SPI's signatures use its types, and a
module implementing an extension did not compile against `:sootup` alone.

Not changed, and present on `main`: the metadata key is the member *name*, so two overloads
that carry the same bytecode annotation share one metadata entry (the last read) and have a
node each. The node is the fact; the metadata view is lossy for overloads. Keying members by
signature changes persisted metadata for every graph and is left out of this change.

Committed tests: `GraphiteContextTest` (the writer receives the fact; an incomplete one is
refused and writes nothing), `AdapterResolutionHelpersTest` (an extension's annotations on a
class and on a member are in the built graph, as metadata and as nodes, with the values a
bytecode annotation would have; a duplicate is refused and the first stays the only one; a
name the bytecode carries is refused at the call and at commit; a context kept past the build
is refused) and `ExtensionAnnotationPersistenceTest` (an extension registered through
`ServiceLoader`, real bytecode with an annotation of its own, both builders: metadata and
`Annotation` rows agree in the built graph and after `GraphStore.save` and `loadMapped`).

**A framework layer, at read time.** The model stays framework-neutral (README, "Extension
Mechanism"): what a framework means is applied to a saved graph, not encoded in it. The layer
is `backend/explore/src/wiring.rs` beside the endpoints view: a table of containers
(`FRAMEWORKS`: Spring, JSR-330, CDI, Guice, Dagger), each a list of the annotations that
declare a bean, a factory method, an injection point, a bean name and a preference, and a view
that reads annotations, methods, fields and the type hierarchy of the graph. Adding a
container is a row of the table; a graph saved before the view existed answers it.

- *Reproducer.* `backend/bench/fixtures/wiring`: 17 application classes annotated with
  stand-ins that carry the real names of Spring's and JSR-330's annotations, compiled, built
  by the JVM frontend with `--include wiring.app`, then asked through the service:
  `GET /api/graphs/wiring/injections` (MCP tool `injections`).
- *Expected.* The beans the build declares, each injection point, the beans that can fill it
  and how the choice is made.
- *Baseline* (`70f908c`): no such route or tool (`404`; `tools/list` has 16 tools, none for
  wiring). The question needed a hand-written query per container and per injection style.
- *Candidate.* 12 beans (11 classes, one of them through the application's own stereotype
  `@UseCase`, and one factory method), 9 injection points:

  | Injection point | Kind | Asked for | Resolution | Filled by |
  | --- | --- | --- | --- | --- |
  | `Orders.<init>` #0 | the one constructor, no annotation | `Store` | `preferred` | `fastStore` (`@Primary`), of two |
  | `Orders.<init>` #1 | constructor | `Audit` | `unique` | `audit` |
  | `Reports.store` | field, `@Qualifier("slowStore")` | `Store` | `qualified` | `slowStore`, against the preference |
  | `Reports.clock` | field, `@Inject` | `Clock` | `unresolved` | a class of the build no bean has |
  | `Reports.executor` | field | `java.util.concurrent.Executor` | `external` | not a class of the build |
  | `Billing.gateway` | field | `Gateway` | `ambiguous` | `bank`, `cardGateway` |
  | `Config.mailer` #0 | factory parameter (`@Bean`) | `Audit` | `unique` | `audit` |
  | `Notifier.setMailer` #0 | method, JSR-330 | `Mailer` | `unique` | `mailer`, the factory's bean |
  | `Checkout.<init>` #0 | constructor of a `@UseCase` class | `Billing` | `unique` | `billing` |

  A tenth point, `Receipts.mailer` with `@Qualifier("aliasMailer")`, is `qualified` by the
  factory's bean, which the fixture declares as `@Bean(name = {"mailer", "aliasMailer"})`: one
  bean with a name and an alias, 13 beans in all. `GET /api/capabilities` names the views, the
  containers and the visit budget (`frameworks.views: ["endpoints", "injections"]`).
- *Review of the first version (`29f2191`), three findings, each reproduced and fixed.*
  **Aliases:** the view kept the first string of a name array, so a qualifier naming the second
  resolved to nothing; a bean now keeps every name (`aliases`), a qualifier may ask for any, and
  the fixture and a unit test hold it. **Admission:** both routes answered 200 with every
  permit of the execution guard held, ran on the async executor, and had no budget or
  cancellation; they now run as a query runs: a permit or 429, a blocking thread, the permit's
  deadline and cancellation, and a visit budget of 10,000,000 members shared by the graphs of
  a request (a pass over a graph's methods and fields is the work, so the output limit never
  bounded it). Filling a point is a lookup in an index built by one hierarchy walk per bean,
  not a test against every bean.
  `the_wiring_view_shares_the_query_guard_a_visit_budget_and_the_deadline` holds all of it.
  **Service parity:** the Kotlin-against-Rust suite (`parity.py`) compares the two servers'
  OpenAPI documents and requires every declared route to be exercised, and failed on the two
  new routes; they are now in its Rust-only list with behaviour checks of their own (the
  grouped route is each graph's own route; every candidate is one of its graph's beans), and
  the suite passes 1,057 of 1,057 against both servers.
- *What the real build found.* The first version listed the annotation type `UseCase` itself
  as a bean, because it carries `@Service`. An annotation type is now skipped; the end-to-end
  check asserts it.
- *Committed tests.* `backend/bench/wiring-e2e.py` with `fixtures/wiring/expected.json`, in CI
  (`rust.yml`): annotated bytecode, the JVM frontend, the saved graph, the MCP tool and the
  REST route behind it; it fails when a resolution it exists to produce is no longer among
  the answers. `wiring.rs` unit tests: the resolution rules (type through the hierarchy, a
  qualifier that is not a fallback, one preference among several), the default bean name, and
  that every annotation of the table has one role and one container. Route tests: both shapes
  of the route over a graph without a container, an unknown graph, and the capabilities.
  `mcp.rs`: the tool, appended after the existing sixteen so no client's tool order moves.

**Still a boundary, stated.**
- The view reads declarations. Beans registered in code or XML, conditions, profiles, scopes
  and the element type of a collection (`List<Handler>`) are outside it.
- A parameter's own annotations are not in the graph, so a qualifier is read from the member
  that carries the parameter; overloads share a member's annotations (the metadata key is the
  member name, as on `main`).
- An extension adds annotations and cannot add node kinds or edges; the JavaScript and Apple
  frontends have no extension point and record no annotations, so their graphs answer an empty
  wiring.
- Routing tables beyond Spring Web and lifecycles are not views yet. The Kotlin legacy server
  has neither view's capability entry; the layer is the Rust service's.

---

## Review findings of #229

| Finding | Fixed in | Regression test |
| --- | --- | --- |
| Truncated manifest accepted as an inventory | `d8c786d`, `946f117` | `a_manifest_cut_short_or_edited_certifies_nothing` (Rust), `a manifest cut short or edited certifies nothing` (JVM), `pack.rs` |
| Fallback publication deleted the original first | `d8c786d` | `a directory that cannot be renamed keeps its earlier graph and the save is refused` |
| Offset enlarged the retained rows | `d8c786d` | route test, 50,000-row window cases |
| Hierarchy outside the guard, unbounded | `d8c786d` | `hierarchy_walks_share_the_query_guard_and_a_visit_budget`, `a_wide_hierarchy_pages_to_completion_and_stops_at_its_budget_or_deadline` |
| `nextOffset` past the query's own LIMIT | `d8c786d`, `83ff3ed` | route test (LIMIT 2 with page 2 and 5) |
| `total` from the requested offset | `d8c786d` | route test (offset 20) |
| `verify-affected --all` with no changes | `d8c786d` | `test_all_checks_everything_even_with_no_changed_paths` |
| Completeness evidence of another generation | `d8c786d` | Rust and JVM generation tests |
| `substring` length overflow in Kotlin | `02891c2` | `ArithmeticExpressionTest`, `scalar_dialects.rs`, `parity-cli.py` |
| Second lookahead row failed a valid page | `83ff3ed` | route test (division by zero past the probe) |
| Transpose stamped with another generation | `c5393c0` | `a graph replaced after load never publishes its transpose for the new graph` |
| Expression LIMIT ended the pages | `28e761b` | route test (`LIMIT 2+6`, `LIMIT 2+1`) |
| UNION page window per branch | `28e761b` | route test (UNION ALL, deduplicating UNION with repeats) |
| Deduplicating UNION past the re-run cap answered a short page | `f026363` | route test (one row 17 times, every page size), `union_paging.rs` (explicit failure past the cap) |
| A duplicate past a deduplicating UNION's page claimed a next page | `88364ee` | route test and `union_paging.rs` (`a_duplicate_past_the_page_is_no_next_page`, failing before) |
| A raw probe on top of the distinct lookahead evaluated a row nothing needed | `39ae076` | route test (`1.0/(7-…)` UNION, page of 6, failing before with Division by zero) |
| A plain UNION branch that repeats a row past the re-read cap failed the query (found by the author, not the review) | `f77f233`, then the commit that deduplicates a plain branch as it is read | `union_paging.rs`: 100,000 copies page correctly; the prefix property over 120 generated UNIONs; the cross-graph prefix-and-provenance test |
| A `UNION ALL` branch after a `UNION` was read as distinct rows and lost its duplicates and the next page (review); a `UNION` after `UNION … UNION ALL` dropped every row the first `UNION` kept (found by the generated cases; `main` has it) | the commit that decides deduplication per branch | `union_paging.rs`: `a_union_all_branch_after_a_union_keeps_every_row`, the prefix property with operators mixed per branch, two mixed shapes in the cross-graph test |
| Evidence harness counted a crash as a rejection, ignored failed steps, trusted any listener on its port | `39ae076` | `test_replay.py` (classifier, crashing binary, failing build) |
| A `{ ...; } \|\| handler` block in the replay hid a failed candidate command followed by a passing one | `717b45e` | `test_replay.py` `SectionPropagationTest` (bit flip, completeness, differential; failing before) |
| Effective heap ≤ 8 GiB not shown for every JVM of the replay | `c428401` | `test_replay.py` `HeapTest`; `jvm-heap.txt` |
| An inherited `_JAVA_OPTIONS` heap outranked the replay's bound | the commit moving the bound to `_JAVA_OPTIONS` | `HeapTest` (guard alone with `-Xmx9g` inherited; real JVMs asking for more through every source get 64 MiB; failing before) |
| The jar wrote `?` for every non-ASCII character under a non-UTF-8 locale | the commit adding `Utf8Console.kt` | `Utf8ConsoleTest` (`LC_ALL=POSIX`, failing before); differential 228/228 under `POSIX`, `C`, `C.UTF-8` |

The latest-head correctness/OOM gate is in CI. Its only failing check is the two
reviewed node-numbering transitions (`shape-id-lookup`, `shape-traverse-filtered`), which
need the separate approval of `benchmark/src/transitions.rs` on `main`.
