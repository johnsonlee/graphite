# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Development Workflow

Follow these steps in order when working on a task:

1. **Design** — Explore the codebase, understand the problem, and plan the implementation approach. Use plan mode for non-trivial tasks.
2. **Implement** — Write the code changes. Keep changes focused and avoid over-engineering.
3. **Run tests** — Run the affected Rust, JVM, JavaScript or Apple checks listed below; `./gradlew check` covers only the JVM projects. Verify producer/consumer boundaries when a frontend or persisted format changes, and complete the required CI gates in `CONVENTIONS.md`. Report unavailable checks explicitly.
4. **Commit** — Always show a summary of changes and wait for explicit user confirmation before committing.
5. **Squash commits and submit PR** — Squash all commits on the branch into a single commit, push, and create a PR via `gh pr create`.
6. **Watch CI build result** — CI posts build results as PR comments on failure. If the build fails, read the failure comment, fix the issue, and repeat from step 3.
7. **Ask user to approve and merge** — Once CI passes, ask the user to review, approve, and merge the PR.
8. **Publish** — NEVER publish via local `./gradlew publish*` commands. ALWAYS publish by creating and pushing a git tag, which triggers GitHub Actions to publish automatically: `git tag vX.Y.Z && git push origin vX.Y.Z`. Before publishing:
   1. Check existing versions: `gh api /users/johnsonlee/packages/maven/io.johnsonlee.graphite.graphite-cli/versions --jq '.[].name' | head -5`
   2. Determine the next version number based on existing versions
   3. Show the user the current latest version and proposed new version for confirmation
   4. Rehearse with a dry run first: `gh workflow run publish.yml --ref <branch> -f tag=vX.Y.Z` runs the release jobs from that branch and publishes nothing to any remote: Maven artifacts go to the runner's local repository (signed when the GPG secrets are available), the four binaries, `graphite.jar` and the rendered Homebrew formula are checked and kept as the `release-vX.Y.Z` artifact, the formula is installed from those assets on macOS, and both image architectures are built. It does not exercise the Sonatype upload, the GitHub Release, the tap push or the registry push; a tag with a pre-release suffix (`vX.Y.Z-rc.1`) runs those for real without touching the default channels (GitHub pre-release, no tap update, no `latest` image tag). The dispatch trigger exists once the workflow is on `main`.
9. **Update docs** — After tagging a release, update documentation (README version references, etc.) to reflect the new version. This is a docs-only change — commit and push directly to `main` without a PR.

## Performance regression tradeoffs

These rules apply to graph construction, graph loading, and query execution. When a change such as a SootUp upgrade introduces a regression that cannot be eliminated across every metric, apply the following priorities independently to each affected operation and workload. These are acceptance constraints, not permission to declare an unresolved regression fixed.

**User-defined benchmark baselines (2026-12-25).** Follow the [benchmark requirements in AGENTS.md](AGENTS.md#performance-regression-tradeoffs) for both the current tip of `main` and the previous stable release. See [CONVENTIONS.md](CONVENTIONS.md#verification-and-benchmarks) for measurement and reporting.

**User-defined priority order (2026-10-10): correctness > availability and stability > query p50/p95 performance > build/save performance.** Apply this order when scheduling work and evaluating tradeoffs. Complete correctness and service availability/stability validation before query performance acceptance; prioritize those checks and representative multi-graph query validation over build/save optimization. Never improve a lower-priority metric at the expense of a higher-priority requirement. Keep build/save observations visible and evaluate them separately; their lower priority does not establish regression recovery or change the explicit resource limits and scoped exceptions below.

1. **Preserve correctness and stability.** Existing features, graph semantics, query results, cancellation, work-budget behavior, and stability are non-negotiable. Do not disable features, reduce coverage, weaken checks, or accept failures to obtain better performance numbers.
2. **Respect the heap ceiling.** JVM maximum heap must not exceed `-Xmx8g` (8 GiB). This is a hard limit and cannot be traded for speed or used to bypass an out-of-memory failure. Smaller heaps are allowed; baseline and candidate must use matching settings. Apply the ceiling to launchers and forked JVMs as well.
3. **Prioritize server query p50 and p95 latency, then end-to-end time.** Query p50 and p95 latency are the primary performance metrics because Graphite operates as a server. Restore or improve both relative to the accepted baseline before the regression (for an upgrade, the pre-upgrade version). End-to-end time is the secondary optimization priority; a faster overall pipeline or a lower mean cannot compensate for worse query p50/p95. Accept graph construction, loading, and query execution separately for each representative workload. Measure construction through production of a usable saved graph, loading through readiness for the declared use, and queries through complete consumption of requested results. Include required work within each boundary; improvements in one operation or workload do not establish recovery in another.
4. **Allow bounded CPU and RSS increases for latency gains.** For each affected operation and workload, total CPU time (user plus system) and peak process RSS may each increase by at most **5%** over its matching pre-regression baseline. These are independent limits: latency gains or savings in one resource or workload cannot offset an overrun in another. CPU and RSS have equal standing as constraints; neither has an approved priority over the other. Among cumulative candidates satisfying the hard constraints and both resource limits, prioritize query p50/p95, then end-to-end time, and avoid unnecessary resource increases.

**User-approved loading tradeoff (2026-10-09).** For the declared-type feature's native64 loading workload, the user explicitly accepts the observed approximately1–2s extra loading time and CPU time: wall +1,630.718/+1,647.832ms and ready CPU +2.10/+2.04s versus accepted4f. Treat these scoped time/CPU increases as an accepted feature tradeoff, including the CPU increase above the default5% limit; do not keep optimizing solely to eliminate this approved overhead or present it as a remaining blocker. Preserve the actual measurements and label the exception as accepted overhead, not performance recovery. This approval does not waive RSS, query p50/p95, correctness, stability or heap constraints, and does not grant an unbounded allowance to other workloads or operations.

**User-approved query latency tolerance (2026-10-12).** In the multi-graph pressure gates, a case's p50 or p95 is accepted when the candidate is within 100ms of the base or within 5% of it, whichever allows more (`withinLatencyTolerance` in `benchmark-multigraph-pressure.mjs`). Repeated-request quantiles of a 50ms case move by that much between runs on the hosted runner; the rule accepts that variance, not a regression a slower case shows beyond both bounds. It applies to query cases only; the pressure stage's own wall time stays strict.

**User-approved query tail protocol (2026-10-13).** In the multi-graph pressure gates, p50 keeps the per-pair 100ms/5% rule. p95 is judged as intervals: the run's two base cells against its two candidate cells, FAIL only when every candidate cell is slower than every base cell by more than the latency tolerance, PASS when none is, INDETERMINATE between (reported in the status and the PR comment, not red). A cheap case, base pressure p50 under 50ms, takes its tail from the isolated stage that every cell runs after the pressure stage (one worker, 40 samples of every case whose pressure p50 is under 100ms, `isolated_tasks` in `multigraph_pressure.py`), and keeps its pressure p95 only as a collision bound: at most twice the base's, or 250ms more. A 20-sample pressure p95 is the second-slowest sample and a cheap case's pressure tail is the queue behind the heavy requests it collided with, which a faster candidate changes (Attempt278, Attempt285); the rule measures the engine's tail and leaves the collision tail as a sanity bound. The tolerances themselves are unchanged.

**User-approved construction/loading, CPU and RSS tolerance (2026-10-12).** In the fixture64 gates, construction and loading wall time may exceed the base by up to 5% (`withinWallTolerance`), and total CPU time and peak RSS may each exceed it by up to 10% in every gate (construction, JVM and native loading, native and JVM query pressure: `CPU_TOLERANCE_RATIO` and `RSS_TOLERANCE_RATIO` in `benchmark-multigraph-pressure.mjs`); this supersedes the 5% CPU/RSS limit of rule 4 for these gates. The hosted runner's base cells themselves spread by about that much between runs (construction wall 397–421s and CPU 505–528s across four base cells of one run; whole-stage peak RSS 11.75–12.93GB), so the tolerance accepts that variance, not a regression a slower candidate shows beyond it. Each limit is independent: a wall gain cannot pay for an RSS overrun, and the interval rule (PASS only when the candidate's upper bound is within the limit of the base's lower bound, FAIL only when its lower bound is past the base's upper bound, INDETERMINATE between) is unchanged. The CI job names carry the limits they enforce. This approval does not change the heap ceiling, correctness, stability or the query latency rules.

**User-approved interval verdicts for p50, construction resources and the collision bound (2026-10-14).** In the multi-graph pressure gates, p50 is judged as p95 is: the run's two base cells against its two candidate cells with the latency tolerance (`p50Verdicts` in `benchmark-multigraph-pressure.mjs`), FAIL only when every candidate cell is slower than every base cell by more than the tolerance, INDETERMINATE between, reported, not red; the per-pair `p50Passed` verdicts stay in the report. Run 915's `shape-group-count-broad` spread 2012–2306 ms across the four base cells while both candidate cells fell inside that range, and the per-pair rule failed two of four pairs on that noise. A cheap case's collision bound (twice the base pressure p95, or 250 ms more) FAILs only when every candidate cell exceeds it; one cell over is one collision and INDETERMINATE. In the construction gate, total CPU and peak RSS are judged as the loading gate judges them, as base/candidate cell intervals with the 10% tolerances (`resourceVerdicts` in `benchmark-construction.mjs`), FAIL blocking and INDETERMINATE reported; the per-pair `cpuPassed`/`rssPassed` stay in the report and the construction wall rule (5% per pair) is unchanged. The loading and query gates keep requiring PASS for their CPU and RSS intervals. The tolerances themselves are unchanged.

**User-approved JVM presence-scan tolerance (2026-10-24).** For the declared-type feature's JVM `feature-methods` case (`IS NOT NULL` over the five declaration properties of 1,375,082 methods across the 64-graph corpus), the user accepts the measured residual of +159 ms (+13%) warm p50 of 5 requests, 3–6% by fastest request, against `main` (PR #174, Attempt310). It is the presence question itself (about 20 ns per property per method) on a scan `main` never performs. This is an accepted feature cost, not performance recovery; the p50 rule and every other limit are unchanged.

Peak RSS includes non-heap memory and is separate from the maximum heap setting. A permitted RSS increase never permits raising the heap ceiling; heap size or allocation measurements do not substitute for RSS evidence. The CPU/RSS allowance does not authorize regressions in other existing performance guarantees or relax required regression gates.

Evaluate individual experiments as incremental changes, and evaluate final recovery on the cumulative candidate. **Retain an attempt when it has a verified positive benefit; do not abandon it prematurely because it has not achieved the overall goal.** Preserve the beneficial changes for continued composition and optimization. Mixed results require targeted validation of the tradeoff, not automatic rejection or loss of the positive increment; an isolated candidate remains active work. An individual attempt need not independently restore every metric to the pre-upgrade level. Parent-relative comparisons attribute changes but do not replace the accepted pre-regression baseline for final acceptance. Correctness, existing functionality, stability and the heap ceiling remain hard constraints at every step. Retaining an intermediate candidate is not a claim that the cumulative solution has passed final acceptance.

Use matched, representative real workloads, feature settings, measurement boundaries, and environments for baseline and candidate. For loading and queries, match cache state, concurrency, and result-consumption behavior; report cold and warm scenarios separately when relevant. Account for deferred work across loading and queries so moving work between them cannot hide a regression. Measure server request p50/p95 under a declared representative workload and concurrency. Distinguish repeated-request latency distributions from distributions across different query cases; mean latency, one cold replay, or a pipeline total cannot substitute for server p50/p95 evidence. Declare the sampling and aggregation method before measurement, retain every sample and failure, and report variability and uncertainty. Do not select a favorable statistic after seeing results. Record separate conclusions for query p50/p95, end-to-end time, CPU, RSS, correctness, and stability for each affected operation and workload in the experiment history required by `CONVENTIONS.md`.

Query performance benchmarks must use representative **multi-graph workloads**. Do not use single-graph query timings to establish performance gains, select a performance candidate, or accept regression recovery: their small timing baseline and variability are unsuitable for this task. Single-graph runs remain useful for correctness and diagnosis only. Preserve historical single-graph measurements with this limitation, and revalidate retained query optimizations on multi-graph workloads that exercise their changed paths. Loading many graphs is not sufficient if a request still targets only one; declare each query's actual graph scope, concurrency, and result-consumption boundary. Distinguish batched comparisons with validation gaps from sustained load or saturation tests.

Prioritize query optimization by absolute latency and practical impact under representative load, especially slow multi-graph queries and concurrent p95. Report baseline and candidate milliseconds and the absolute change before percentages. A large percentage on a tiny timing baseline does not establish a material benefit or justify repeated stabilization runs; this applies to fast multi-graph queries too. Preserve such observations without making them the main optimization target.

If no candidate meets these constraints, report the remaining regression and concrete options. Do not silently expand the allowances, accept a violating candidate, or claim recovery. Changing these priorities or limits requires an explicit user instruction. For the current SootUp recovery, prioritize JAR workloads; APK investigation is lower priority.

## Project Overview

Graphite analyzes program artifacts from multiple language ecosystems and exposes their
saved graphs through one Rust CLI, Cypher engine, HTTP server and MCP tools.

- **JVM:** the Kotlin/SootUp frontend analyzes JVM bytecode (including JAR/WAR and
  Android APK/AAR/DEX inputs) and writes persisted graphs through the JVM writer.
- **JavaScript:** `frontend/web` analyzes compiled `.js`, `.mjs` and `.cjs` artifacts,
  including output from TypeScript projects. It emits JSON interchange that the Rust
  storage importer persists. The `js`, `ts` and `es` selectors share this frontend;
  TypeScript source and `tsconfig.json` are not build inputs.
- **Apple:** the Swift frontend analyzes Swift/Objective-C using compiler index data
  and SwiftSyntax, emits protobuf Graph IR, and currently uses the JVM importer to
  persist it. Apple builds therefore still need the JVM frontend as well as the Apple
  toolchain appropriate to the input.

`graphite build` dispatches analysis and publishes a `.graphite` archive; `query`,
`serve` and `mcp` read archives or graph directories through the shared Rust backend.
The Kotlin query/server implementations remain for compatibility and differential
validation. The full language-neutral Graph IR migration described in
`docs/architecture-frontend-backend.md` is a proposal, not the current implementation.

## Test Coverage Requirements

**Each of the seven JVM modules (`core`, `ir`, `sootup`, `cypher`, `webgraph`, `query`, and `explore`) MUST have exactly 100% line coverage.** The gate uses each report-wide Kover `LINE` counter and exact integer comparison: any missed line fails, even when a rounded percentage displays `100.00%`. Add meaningful tests when changing code; do not add exclusions to meet the gate.

## Build and Test Commands

Run these from the repository root, selecting checks for the changed components.
Use `CONVENTIONS.md` and the workflows for required fixture and interoperability
checks; passing one language's suite does not validate the others.

```bash
# Rust CLI and shared backend
cargo build --locked -p graphite-cli
cargo test --locked
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings

# JVM projects only (Gradle names map to frontend/jvm/<name>)
./gradlew build
./gradlew :core:build
./gradlew check
./gradlew :sootup:test --tests "io.johnsonlee.graphite.sootup.UseCaseValidationTest"
# Runnable JVM frontend for local CLI integration
./gradlew :query:shadowJar
# JVM line-coverage gate, also enforced by CI
./gradlew koverXmlReport
python3 .github/scripts/check-coverage.py

# JavaScript artifact frontend (Node.js 20+; npm test also builds and checks types)
npm ci --prefix frontend/web
npm test --prefix frontend/web

# Apple frontend (requires the matching Swift toolchain; Xcode cases need macOS)
frontend/apple/swift.sh build -c release
frontend/apple/swift.sh test

# CI TypeScript helpers (Bun version is pinned in .github/scripts/package.json)
(cd .github/scripts && bun install --frozen-lockfile && bun run check && bun test)
```

For local JVM builds, set `GRAPHITE_FRONTEND_JVM` to the absolute path of
`frontend/jvm/query/build/libs/graphite.jar`. For a local JavaScript frontend, set
`GRAPHITE_FRONTEND_JS` to the absolute path of `frontend/web/dist/cli.js` after
building it. Managed release frontends are installed with `graphite frontend install`.
See `.github/workflows/rust.yml`, `build.yml`, `typescript.yml`, `apple.yml` and
`cypher-tck.yml` for the corresponding CI checks. Every PR must also pass the
benchmark correctness/OOM gate; hosted timing observations are report-only.

## Module Structure

```
graphite/
├── ir/                     # graphite_ir.proto: protobuf Graph IR used by the Apple import path
├── frontend/
│   ├── jvm/                # JVM frontend: Kotlin Gradle projects (project names have no prefix)
│   │   ├── core/           # Core framework (zero external dependencies except fastutil)
│   │   │   ├── core/       # Node, Edge, TypeDescriptor, MethodDescriptor
│   │   │   ├── graph/      # Graph interface, DefaultGraph
│   │   │   ├── analysis/   # DataFlowAnalysis
│   │   │   ├── query/      # QueryDsl - declarative query API
│   │   │   └── input/      # ProjectLoader interface, LoaderConfig
│   │   ├── ir/             # IrReader: protobuf IR stream → FullGraphBuilder (generated bindings excluded from coverage)
│   │   ├── sootup/         # SootUp backend + GraphiteExtension SPI
│   │   ├── cypher/         # Kotlin Cypher engine (legacy server)
│   │   ├── webgraph/       # Persisted graph writer/reader (WebGraph)
│   │   ├── query/          # `graphite.jar`: build, import, query, serve
│   │   └── explore/        # Legacy Kotlin Explorer server
│   ├── web/                # TypeScript implementation: compiled JS artifacts → JSON interchange
│   └── apple/              # Swift frontend (SwiftPM): IndexStoreDB + SwiftSyntax → Graph IR; swift.sh build|test
│
├── backend/                # Rust backend: serves and queries persisted graphs
│   ├── storage/            # Shared graph readers, JSON importer/writer, containers, indexes and columns
│   ├── cypher/             # Cypher parser, planner, executor
│   ├── explore/            # HTTP/stdio MCP, REST server, UI, C4, topology
│   └── bench/              # Kotlin-vs-Rust differential harness and benchmarks
│
├── cli/                    # Rust CLI: JVM/JS/Apple build, import, query, serve, mcp, frontend and archive commands
├── benchmark/              # Rust controller and JVM harness for correctness/OOM and benchmark evidence
├── tck/                    # Cypher compatibility test kit
└── Cargo.toml              # Workspace: backend/storage, backend/cypher, backend/explore, cli, benchmark, tck
```

Gradle project paths are `:core`, `:ir`, `:sootup`, `:cypher`, `:webgraph`, `:query`, `:explore`
(mapped to `frontend/jvm/<name>` in `settings.gradle.kts`); Cargo package names keep the
`graphite-` prefix (`graphite-storage`, ...) while their directories do not. Rust commands
(`cargo build`, `cargo test`) run from the repository root. See
`docs/architecture-frontend-backend.md` for the frontend/backend split, the Graph IR, and
the proposed migration plan; consult the README and current frontend guides for shipped behavior.

## JVM Library Abstractions

| Abstraction | Description |
|-------------|-------------|
| `Node` | Program element: constant, variable, parameter, return value, call site |
| `Edge` | Relationship: dataflow, call, type hierarchy |
| `Graph` | Unified program representation, supports traversal and queries |
| `ProjectLoader` | Interface for loading bytecode into Graph |
| `DataFlowAnalysis` | Backward/forward slice analysis |
| `GraphiteQuery` | Declarative query DSL |

## CLI Usage

```bash
graphite build app.jar -o app                 # writes app.graphite and its SHA-256 sidecar
graphite build --lang js ./dist -o web       # analyze compiled JS; writes web.graphite
graphite build --lang apple ./MyPackage -o apple
graphite query app.graphite "MATCH (n) RETURN n LIMIT 10"
graphite serve app.graphite                  # HTTP web UI, REST and MCP; default graph ID: app
graphite mcp app.graphite                    # independent stdio subprocess for an MCP client
graphite verify app.graphite
graphite unpack app.graphite app-files       # obtain a graph directory when needed
```

`build -o app.graphite` keeps the explicit archive name; `build -o app` appends the
suffix and reports the destination, warning if an old `app/` directory remains.
Trailing directory separators are rejected. There is no `--pack` flag. `import`
retains its output contract: a bare output names a directory, while `.graphite`
selects an archive. Direct frontend commands retain their own output formats.

`serve` listens on HTTP (default port 8080), including MCP at `/mcp`. `mcp` loads its
own graphs and exchanges MCP messages on stdin/stdout; it opens no HTTP listener
and does not need a running `serve`. Both accept graph directories and archives,
use the positional graph's basename as its default ID, and allow `--id` to override
it. `--graph id:path` supports multiple explicitly named graphs. See each command's
`--help` and `docs/quickstart-demo.md` for complete examples.

## JVM Library Usage

```kotlin
// Load bytecode
val graph = JavaProjectLoader(LoaderConfig(
    includePackages = listOf("com.example")
)).load(Path.of("/path/to/app.jar"))

// Query: find constants passed to specific methods
Graphite.from(graph).query {
    findArgumentConstants {
        method {
            declaringClass = "com.example.SomeClass"
            name = "someMethod"
            parameterTypes = listOf("java.lang.Integer")
        }
        argumentIndex = 0
    }
}

// Dataflow: backward slice from a node
val analysis = DataFlowAnalysis(graph)
val result = analysis.backwardSlice(nodeId)
result.constants()  // all constant values that flow to this node
```

## Dependency Management

JVM dependencies use `gradle/libs.versions.toml` and Gradle build files. Rust uses
workspace/crate `Cargo.toml` files with `Cargo.lock`; the JavaScript frontend uses
`frontend/web/package.json` and `package-lock.json`; Apple uses
`frontend/apple/Package.swift` and `Package.resolved`. CI TypeScript helpers have a
separate Bun package and lockfile under `.github/scripts`. Preserve the matching
lockfiles when changing dependencies.

## Publishing

GitHub Packages is a required release channel for the five JVM libraries: `core`, `ir`, `sootup`, `cypher`, and `webgraph`. All use the group `io.johnsonlee.graphite` and prefix-free artifact IDs. Both manual and automated publishing are supported; Sonatype publication runs independently and does not block release assets.

### Prerequisites

Configure GitHub credentials in `~/.gradle/gradle.properties`:

```properties
gpr.user=your-github-username
gpr.key=your-github-token
```

Publishing requires a token with `write:packages`. Gradle properties take precedence; when absent, `GITHUB_ACTOR` and `GITHUB_TOKEN` provide the username and token for CI or local use. Keep credentials outside the repository.

### Manual Publishing

Set `VERSION` to the intended unpublished version (for example, `x.y.z-alpha.n` or `x.y.z`), then publish the five `mavenJava` publications:

```bash
./gradlew publishMavenJavaPublicationToGitHubPackagesRepository -Pversion="$VERSION"
```

To verify all five publications without credentials or uploads:

```bash
./gradlew verifyGitHubPackagesLocalPublication -Pversion=0.0.0-local \
  -PgithubPackagesLocalRepository=/tmp/graphite-maven-rehearsal
```

The verification task invokes the same named publication tasks against the local file repository and checks POM coordinates plus the main, sources, and Javadoc JARs.

### Automated Publishing (GitHub Actions)

Publishing is triggered by creating a git tag. GitHub Actions automatically derives the version number from the tag name.

```bash
# Create and push a tag to trigger release
git tag "v${VERSION}"
git push origin "v${VERSION}"
```

### Using Published Artifacts

Add GitHub Packages to your project using a token with `read:packages`. Set `graphiteVersion` in your project's Gradle properties to a version available in that channel; older releases are not backfilled:

```kotlin
repositories {
    maven {
        url = uri("https://maven.pkg.github.com/johnsonlee/graphite")
        credentials {
            username = project.findProperty("gpr.user") as String? ?: System.getenv("GITHUB_ACTOR")
            password = project.findProperty("gpr.key") as String? ?: System.getenv("GITHUB_TOKEN")
        }
    }
}

val graphiteVersion: String by project

dependencies {
    implementation("io.johnsonlee.graphite:core:$graphiteVersion")
    implementation("io.johnsonlee.graphite:sootup:$graphiteVersion")
}
```

### Release Workflow

Follow this progression when releasing versions:

| Stage | Version Format | Purpose |
|-------|----------------|---------|
| 1. Alpha | `x.y.z-alpha.n` | Internal testing during active development |
| 2. Beta | `x.y.z-beta.n` | Limited testing with early adopters |
| 3. RC | `x.y.z-rc.n` | Public testing, feature-complete |
| 4. Release | `x.y.z` | Production-ready stable release |

Example version progression:
```
0.0.1-alpha.2 → 0.0.1-beta.1 → 0.0.1-rc.1 → 0.0.1
```

## Implementation Learnings

The following records describe specific JVM implementation and benchmark work.
Historical measurements and rejected experiments are retained as evidence, not as
a current feature inventory or a substitute for the performance acceptance rules
in `AGENTS.md` and `CONVENTIONS.md`.

### Type Hierarchy Analysis & Generic Type Tracking

When implementing nested generic type analysis (e.g., `ApiResponse<PageData<User>>`), several key insights emerged:

#### 1. JVM Type Erasure Requires Constructor Analysis
- Generic type information is erased at runtime in JVM bytecode
- To discover actual type arguments, analyze **constructor calls** and trace argument types
- Example: `new L1<>(l2)` where `l2` is type `L2` → infer `L1<L2>`

#### 2. Depth Budget Management
- Multiple analysis phases (field analysis, generic analysis) consume depth budget
- Each level of nesting consumes ~2x depth (once for fields, once for generics)
- **Rule of thumb**: Set `maxDepth ≈ 2.5 × desired_nesting_levels`
- Default `maxDepth=10` supports ~5 levels; use `maxDepth=25` for 10 levels

#### 3. Caching Considerations
- Type structure caching uses `"${className}:${methodSignature}"` as key
- Cache doesn't include depth, so early analysis at higher depth can affect later queries
- Be careful with analysis order when multiple methods analyze the same types

#### 4. Cross-Method Field Tracking
- Fields assigned in one method may be returned in another
- Build a global field assignment map at initialization: `Map<"class#field", Set<assignedTypes>>`
- Scan all `CallSiteNode` for setter patterns and `FieldNode` for direct assignments

#### 5. Inheritance Hierarchy for Object Fields
- Child classes may assign to parent class Object fields
- Use heuristics when type hierarchy edges aren't available:
  - Same package suggests possible inheritance
  - Check for setter calls from child to parent's methods

#### 6. Test Depth Verification
- When testing N-level nesting, create wrapper classes L1 through LN
- Measure actual depth reached vs expected to catch depth budget issues early
- Example test pattern:
  ```kotlin
  val maxDepthReached = measureTypeDepth(result.returnStructures.first())
  assertTrue(maxDepthReached >= 10, "Should reach 10 levels")
  ```

### Memory Optimization with Primitive Collections

When optimizing for memory efficiency in graph-based data structures:

#### 1. NodeId: String → Int
- String-based IDs use ~40 bytes per node (object header + char array + length)
- Int-based IDs use 4 bytes per node
- **Savings: 90% reduction in NodeId storage**

#### 2. Graph Maps: HashMap → Fastutil Int2ObjectOpenHashMap
- HashMap<Integer, V> uses ~64 bytes per entry (Entry object + boxing)
- Int2ObjectOpenHashMap uses ~24-32 bytes per entry (no boxing, open addressing)
- **Savings: 50-60% reduction in map overhead**

#### 3. Benchmark Results (500K nodes)
```
NodeId:     40 bytes → 20 bytes per node (50% savings)
Graph maps: 64 bytes → 31 bytes per entry (51% savings)
Total:      63% memory reduction for large applications
```

### Feature Flags & Special Case Handling Anti-Patterns

When adding special handling for specific cases (like collection factory methods), several pitfalls emerged:

#### 1. Testing "Bug as Feature" Trap
- A test that validates "feature X disabled should NOT find results" may actually be testing broken behavior
- **Correct approach**: Regression tests should verify "scenarios that worked before still work after changes"
- Example: Testing `expandCollections=false` shouldn't find constants was actually validating a bug

#### 2. Early Return Breaks Generic Traversal
```kotlin
// BAD: Special case with early return breaks default behavior
if (isSpecialCase) {
    if (config.enableSpecialHandling) {
        // do special handling
    }
    return  // <- This breaks normal traversal when flag is false!
}

// GOOD: Special case only adds behavior, doesn't remove default
if (isSpecialCase && config.enableSpecialHandling) {
    // do special handling
    return  // Return only when special handling is active
}
// Default traversal continues for all other cases
```

#### 3. Config Flags Add Complexity Without Value
- Before adding a config flag, verify the default behavior actually needs changing
- The original backward slice already traversed all incoming edges correctly
- Adding `expandCollections` flag created complexity and introduced bugs
- **Rule**: If the default behavior is correct, don't add flags to disable it

#### 4. Test Coverage Blind Spots
- Original `FeatureFlagAnalysisTest` tested direct constant passing: `getOption(1001)`
- Real-world usage included collection patterns: `getOption(List.of(AbKey.KEY))`
- Bug only surfaced in production use, not in tests
- **Rule**: Test coverage should mirror real-world usage patterns

### Function Values: Every Lambda Shape Must Dispatch

A call on a function value (`fn.apply(x)`, `fn(x)` → `Function1.invoke`) only reaches the lambda
body if `SootUpAdapter` knows what `fn` holds. The shapes differ by compiler and version, and
Kotlin 2.x's `invokedynamic` default does **not** cover all of them:

| Shape | Bytecode | Dispatch target |
|-------|----------|-----------------|
| Java lambda / method ref, Kotlin 2.x lambda / SAM conversion | `invokedynamic` (LambdaMetafactory) | `DispatchTarget.Handle` |
| Kotlin 1.x lambda, `@JvmSerializableLambda`, `-Xlambdas=class` | `new Foo$bar$1(captures)` / `getstatic INSTANCE` | `DispatchTarget.FunctionObject` |
| Kotlin callable / property references, suspend lambdas (even in 2.x) | `FunctionReferenceImpl` / `PropertyReference1Impl` / `SuspendLambda` subclass | `FunctionObject` (property refs map `invoke` → `get`) |
| Anonymous classes, Kotlin `object :`, `$sam$` wrappers | `new Outer$1` | `FunctionObject` |
| D8/R8 desugared lambdas (Android, `minSdk < 26`), retrolambda | `new Outer$$ExternalSyntheticLambda0(captures)` (synthetic flag, so R8 renaming does not matter), `Outer$$Lambda$1` | `FunctionObject` |
| `fn::apply` (reference to a function value's own method) | `invokedynamic` with an instance handle | `DispatchTarget.Adapted` |

Lessons:
- A handle's resolved call must line up with the implementation's parameters: static handles take
  `captures ++ args`; instance handles take the first of those as the receiver.
- Function values cross methods through parameters, returns, fields, arrays and captures, in any
  processing order. They are recorded as flows between `DispatchSlot`s and resolved to a fixpoint
  in `resolveFunctionalDispatch()`, not by per-phase special cases. Override boundaries are flows
  too, derived lazily from the view's type hierarchy: a value passed to `Invoker.invoke` reaches
  the parameter of every implementation, including one inherited from a superclass that does not
  itself implement the interface, and a value returned by an implementation is what a call on the
  interface returns. `fn::apply` on a parameter is a `SlotAdapter`, applied in the fixpoint; a
  site never re-binds its own result twice, which keeps `fn = fn::apply` loops finite while
  distinct sites nest freely.
- Resolving a call is itself a flow: once `invoker.apply(seed())` resolves to `run(fn)`, the
  argument reaches `Parameter(run, 0)` and `Return(run)` reaches the result, so propagation and
  resolution alternate until nothing new resolves.
- Resolution is context-insensitive: a helper called with several function values dispatches to
  all of them.
- A function-object class is recognized by JVM-level facts (anonymous binary name `Outer$<digits>`,
  synthetic flag, Kotlin function interfaces and base classes), not by tool-specific name markers.
  Allocating one creates a call site only to the methods it implements for a supertype, so the
  helper methods of `new Object() { ... }` or `new Runnable() { ... }` get no phantom caller. A
  supertype outside the view (JDK, Kotlin stdlib) is inspected through the analysis JVM's own copy
  of the class, loaded without initialization.
- Resolution must stay bounded on inputs it cannot be precise about. A dex body (APK input) keeps
  the compiler's registers as untyped locals, each reused for hundreds of values, with no
  `LocalSplitter`; the per-local target sets are therefore shared, immutable and merged by subset
  test (a copy that brings nothing allocates nothing), the fixpoint shares one set between a slot
  and everything it fans out to (an interface parameter reaching every lambda's), and a holder
  that more than `MAX_TARGETS` (64) function values reach saturates: it resolves nothing and
  passes nothing on. Slots are numbered on first use and the fixpoint sweeps a compressed int
  flow graph in reverse postorder (`SlotPropagation`), not a map keyed by `DispatchSlot`: a data
  class hash of a `MethodDescriptor` per step was half the build. Before this, one
  6,250-statement Android method doubled its array targets on every register round trip, and
  the fixpoint copied a 27k-target set into millions of slots; 2.10.0 needed more than 40 GB for
  an APK that 2.8.0 built in 9 GB and 85 s (now 11 GB and ~100 s, with 930k resolved dispatch
  call sites more).
- Kotlin fixtures in `frontend/jvm/sootup/src/kotlinLambdaFixtures` compile twice (`indy` and
  `class`), and D8 desugars the `indy` output (`desugarKotlinLambdaFixtures`);
  `KotlinLambdaDispatchTest` runs every shape against all three outputs. Desugaring adds a
  `$r8$lambda$` trampoline per lambda, so reachability checks need a deeper hop budget.

### Constant Folding Runs on Jimple, Not on the Graph

`--fold` (`LoaderConfig.folding`) replaces gate calls by constants in a body interceptor
and removes the side they rule out before any node exists (`docs/constant-folding.md`).
Lessons from building it:

- A gated block made only of `return`, constants and field accesses has no node of its own, so
  no post-hoc view of branch sides can remove it; the body is the only place to fold.
- SootUp validates the statement graph after every interceptor: a pass that makes statements
  unreachable must remove them itself or the next validation fails.
- SootUp's `ConditionalBranchFolder` is not usable for this: 2.0.0 kept the side a constant
  `if` rules out, and 3.0.1, which fixed the sign, still prunes the join point behind the
  dropped side (`if (gate) work(); tail();` loses `tail()`), and its
  `ConstantPropagatorAndFolder` does not substitute a folded local into the `if`.
  `ConstantFolding.FoldBranches` does its own propagation, evaluation and rewiring;
  `ConditionalBranchFolderTest` pins the SootUp behaviour so an upgrade that fixes it is noticed.
- Extra passes run only on bodies in which a rule matched, so every other method goes through
  exactly the chain it would without rules and the parity baseline holds. That chain is empty
  for a jar or a class directory: `PathBasedAnalysisInputLocation.create(path, type)` passes
  `Collections.emptyList()` (2.0.0 and 3.0.1 alike), while `JavaClassPathAnalysisInputLocation`
  defaults to `BytecodeBodyInterceptors.Default`. Building the fold chain on `Default` added
  `LocalSplitter` and friends to every method and changed graphs no rule named (six `#l` locals
  on the acme fixture); the fold passes go on whatever the location runs without them.
- Passing an extra parameter into the archive loaders tripped detekt's `NestedBlockDepth`; the
  fold chain travels in a loader field instead.
- A rule is a node pattern in the graph's own vocabulary (`CallSite` properties, constant
  labels for the arguments and the value), not a symbol grammar of its own: users already know
  the names from queries, every frontend reuses its node schema, and the report can hand back
  the Cypher that previews a rule. Argument matching is what makes keyed gates
  (`Flags.isEnabled("x")`) foldable at all.
- YAML 1.1 reads bare `on`/`off`/`yes`/`no` as booleans: a test fixture named `on` must be quoted.
- Constant comparisons must follow the JVM, not Kotlin: `lcmp` compares longs exactly (a
  `Double` detour loses bits above 2^53), `fcmpl`/`dcmpl` yield `-1` and `fcmpg`/`dcmpg` `1` on
  `NaN`, and `-0.0 == 0.0`, which `Double.compareTo` denies. Rule arguments compare the same
  way: integers exactly, floating point as IEEE 754, a `FloatConstant` at `float` precision.
- An `if` whose two sides are the same statement (`if (gate) { }`) has one successor; resolving
  it must keep that statement for either value.
- The callee a rule names is the declaring class, as the graph's `CallSite` has it, not the
  receiver class the bytecode spells; the fold pass resolves it the way the adapter does.
- A static field typed as its own class is not an enum constant unless the class is an enum
  (`static final Flags SELF`); ask the view, or the analysis JVM for a class outside it.
- The interceptor chain runs on every resolution of a body, and a body is resolved more than
  once per build (detached streaming copies, the enum initialiser read again, the view's own
  copy under a call-graph algorithm). Accounting is kept per calling method and replaced per
  resolution, never summed, or the report counts calls twice.
- A report file describes one build: a build without rules deletes the `graph.folds.json` an
  earlier build left in the same output directory.
- A call site's stable key is `(caller_signature, callee_signature, ordinal)`, where `ordinal`
  ranks the call among the caller's invokes of that callee in statement order, over the
  unfiltered body: the adapter turns an assigned boxing call into a dataflow edge and emits no
  call site for it, so a pass that counted only the call sites it could see numbered the
  invokes differently from a pass over the Jimple and a `select` key folded the wrong call.
  One function (`callOrdinals`) numbers the body for the adapter and the fold pass alike;
  an identity is computed once and consumed, never reconstructed from a filtered view. No other node
  needs an identity of its own: constants are keyed by value, fields, parameters and returns by
  their owner and name or index, and a synthetic owner contributes its fingerprint. A bytecode
  offset would be unique too, but it moves with every unrelated edit and SootUp does not keep
  it. The adapter numbers the sites it creates per method, derived sites (resolved dispatch,
  lambda bodies, function-object methods) from `-1` downwards so the bytecode's own calls keep
  the ranks a pass over the body computes, and the fold pass numbers the invokes of
  `builder.stmts` (linearised; `controlFlowGraph.nodes` is a set in no particular order).
  A folded body is numbered as it was before the fold (`ordinalsBeforeFolding`, keyed by the
  surviving statements): numbering the reduced body again renumbered the survivors, so the
  report's `selected #1` named a removed call while the folded graph's `#1` named a different
  one, and a key read back off the folded graph folded the wrong site.
  The ordinal is persisted in its own sidecar (`graph.callsite-ordinals`), not as a field of the
  `CallSite` record: the benchmark gates query the candidate's graphs with the base revision's
  code, so a record-format version the base does not know fails every comparison at once
  (`Unsupported GraphStore format version 4` across a dozen jobs), while a file the base never
  opens costs nothing, which is also how the synthetic identities and the branch definitions
  travel. The sidecar is mapped, not read: pulling a million entries through a
  `DataInputStream` cost about a tenth of a second per fresh mapping, and the cold rows of the
  slow-query-shapes gate (a fresh private mapping per query) charged it to every query that
  decodes a call site, a 30% regression on three of them. A file a hot path opens lazily must
  cost nothing to open. A sidecar is bound to the graph it describes: its digest is the last
  section of `graph.metadata` (read from the file's tail, not by parsing it), because a writer
  that does not know the sidecar rewrites the metadata and leaves the sidecar behind, and
  ordinals attached to the reused node ids of another graph would fold the wrong call. The
  readers hash against the binding; the digest copied into the sidecar's own header proves
  nothing about the bytes behind it, and a path, size and modification time are no content
  identity either: every fresh mapping hashes. What it hashes must be proportional to what it
  reads: hashing the whole 14 MB sidecar per fresh mapping cost the cold hit rows of the
  slow-query-shapes gate 15–20% per query (a runner without SHA extensions hashes at ~300 MB/s),
  where the miss rows, which decode no call site, paid nothing. The binding now covers an index
  (counts, the first id of each 256-entry block, one SHA-256 per 2 KB block of entries), hashed
  on open at a sixty-fourth of the entries' size, and a block is hashed against its index entry
  on its first touch (`CallSiteOrdinals.verify`), so a lookup proves exactly the bytes it reads;
  a block that no longer hashes is corruption after binding, not another graph's file, and
  throws rather than reads as absent.
- A fold file's numbers are read exactly or refused: an integer outside a `long` is an error,
  not a value wrapped modulo 2^64, a decimal or exponent literal is a `double` in JSON as in
  YAML, and `.inf`/`.nan` are errors, applied per rule once the rule is known to be this
  frontend's (a shared file's Swift rule may carry a `UInt64`); a `float` value or argument must stay finite at `float`
  precision, and a `byte`, `short` or `char` keeps its own range although Jimple carries all
  three as an `int`. A key named twice, after alias resolution or spelled the same (SnakeYAML
  and Gson's tree parser both keep the last one silently; read the JSON token by token and set
  `allowDuplicateKeys = false`), is an error, not
  "the last one wins". The report `graph.folds.json` must read back as a fold file, so the
  loader drops the diagnostic keys beside a rule.
- A `select` rule is a Cypher query, because a pattern on one call cannot say "the calls
  that the constant 1234 reaches through two helpers" and the graph's query language can.
  The frontend cannot query the graph it is building, so the Rust CLI builds twice: once
  without rules, runs the queries there, and once with the selected keys (`cli/src/fold.rs`).
  The frontend keeps the one schema validator (`graphite.jar fold plan` prints the rules as
  JSON for the CLI), so the CLI needs no YAML parser and every error reads the same. The
  Kotlin API takes a `FoldPlan` of sealed `FoldRule`s (`ConstantFold`, `FoldSites`), so a new
  rule kind is a new subclass, not a new `LoaderConfig` field.
- A graph's dataflow stops at call boundaries: a value reaches a callee's `ReturnNode` and the
  caller's `CallSite`, never the caller's result or the callee's `ParameterNode`. A `select`
  query that follows a key through a helper needs `LoaderConfig.interproceduralDataflow`
  (`--interprocedural`), which the CLI sets on the staging build only; the adapter clears its
  per-method node maps after each method, so the linker keeps its own ids
  (`InterproceduralDataflow`).
- A key needs the complete method identity: `MethodDescriptor.signature` has no return type,
  so a bridge and its covariant override collide. `caller_descriptor` and `callee_descriptor`
  (JVM descriptors) complete it, and every fold-pass map keyed by method uses signature plus
  descriptor. The fold pass must name types exactly as the adapter does (`graphTypeName`: an
  array is its base type and one `[]`, dimensions lost); a `toString()` rendering wrote
  `int[][]` where the graph says `int[]` and no key for such a method ever matched. The lost
  dimensions make overloads that differ only in them (`run(int[])`, `run(int[][])`) share a
  key, caller or callee: the fold pass refuses a selection naming such a method, with both
  methods in the message, rather than folding the calls of both (`ambiguity`); recording
  the dimensions in the graph and the sidecar would be the real fix. The report's per-method
  accounting is keyed by the Jimple `MethodSignature`, which keeps the dimensions, not by the
  graph's rendering: keyed by the latter, one overload's entry overwrote the other's and the
  report named one refusal where two calls were refused.
- A folded local propagates into the invokes that read it, and each such invoke becomes a new
  statement object (`withNewUse`): the pre-fold ordinals, keyed by statement identity, must
  follow it (`replace`) or the surviving call loses its key and the folded graph says it has
  no ordinal. The clean-up passes rebuild statements too: `DeadAssignmentEliminator` turns
  `v = f()` into `f()` through its own `replaceNode`, around the same invoke expression, so
  the accounting pass gives a surviving statement without an ordinal the ordinal of the
  removed statement that held its invoke expression (`reconcileOrdinals`).
- `withNewUse` cannot put a constant where Jimple wants a local (the receiver of a call), and
  returns an equivalent statement; counting that as progress looped the propagation fixpoint
  for ever on `String s = name("k"); s.length()`. Progress is a replacement that leaves fewer
  uses of the local, nothing else.
- A bare `select` is an assumption about the call sites it names, not about a key: every
  selected call folds, whoever calls the method around it. `args` and `receiver_args` are
  extra match conditions (the call's own arguments; the arguments of the call that produced
  the receiver, `Box a = boxed(1234); if (a.isOn())`), and a call they cannot be shown to
  hold on is reported and left alone. Holding a bare selection to "every argument is a
  constant" was tried and dropped: constants do not prove the key the query meant, a
  parameter does not forbid stubbing the whole call (the acme e2e does exactly that), and
  returning a `CallSite` keeps nothing of the path the query walked, so no check at the call
  can recover it. A selection inside a shared helper folds for every caller, and the report
  says so; a per-key fold needs a per-key call boundary or a context-sensitive fold.
- A key is only valid for the bytecode it was read from, and for the build that read it.
  Resolved `selected` keys carry `provenance`: the input's SHA-256, the frontend version and
  the build's `analysis` identity (sorted `include`/`exclude`/`lib_filter`, `include_libs`,
  and the SHA-256 of the platform jar an APK build reads), because a build that reads other
  classes may hold other calls, and a key selected on the strength of a helper that build
  had can be applied where the helper is gone. `fold plan` takes the same options as `build`
  and the CLI forwards them; the CLI re-runs a stale query and the frontend refuses stale or
  unattributed keys, naming what differs.
- A call on a function value folds for every body it runs: a `select` row that is one lambda
  body of a shared `gate.get()` is not a narrower rewrite than the call, so the CLI refuses a
  selection that covers some of an origin's bodies and not the call itself, rather than
  widening it to the other bodies.
- Statements removed are a method's result: the counts bracket every rule's folds and one
  clean-up pass, so they are reported per method, once, never summed per rule.
- An erased `Object` return (`Supplier.get`, `Function1.invoke`) folds to a box
  (`Boolean.FALSE`, `Integer.valueOf(n)`, an enum field read), and `FoldBranches` looks
  through the cast and the unboxing call after it. A derived call site records its `origin`
  in the ordinal sidecar so the CLI can turn a selected lambda body into the call it came from,
  with the lambda's return type as `result_type`. The origins are a separate table after the
  `(id, ordinal)` pairs, read only for a derived site: a third int per entry doubled the
  lookups on every call-site decode and hashed half again as many bytes per fresh mapping, and
  the slow-query-shapes gate failed on it. An origin can itself be derived: a reference to the
  function type's own method (`BiFunction<Function, String, String> invoke = Function::apply;
  invoke.apply(seed(), x)`) resolves the outer call to an adapted `Function.apply` site, and
  that site to the body, so the CLI follows the chain of origins up to the bytecode call
  (`bytecode_origin`) and down to the bodies (`leaves`); one hop produced a plan whose key had
  a negative ordinal, which the frontend refuses (`cli/fixtures/fold/fx/Unbound.java`).
- `MmapGraphBuilder` spills nodes in its own record format during a build: a field added to a
  node class must be written and read there too, or it silently disappears before the graph
  is saved (`CallSiteNode.origin` did).
- **Check upstream before working around a library bug.** `ConditionalBranchFolder`'s inverted
  side selection was already fixed in SootUp 3.0.1 (released before this work) while the
  project still pinned 2.0.0; the first move on a suspected library bug is to diff the latest
  release's source for that class, then upgrade or at least record "removable after upgrade",
  and only then write a replacement. Here the upgrade showed a second bug the replacement
  also covers, which is the kind of thing only the diff plus a test tells you.

### A Query-Only Table's Derived Summary Is Written by the Saver, Not Computed by the Reader

The native reader read `graph.types` lazily (the table is query-only state, and reading it before
readiness charged every graph's load for declarations no request had asked for), but the planner's
first declared-key question (`keys(n)` over Field/Parameter/Return nodes) then parsed the table
and walked every declaration-bearing node of every graph: 49 ms a graph, 3.8 s for the 64-graph
corpus on the hosted runner, paid by whichever first requests collided on the same `OnceLock`.
Eager loading would have spent most of the loading CPU budget; a background read after readiness
still left the first requests waiting. The saver holds both the table and the nodes, so it writes
the answer (`graph.declared-keys`, under 130 bytes, `DeclaredKeySummaryBuilder`) in the pass that
writes the nodes, with the same lookups and the same declining conditions as the reader's
computation, and binds it to the SHA-256 of `graph.types` that `forward.properties` already names
and the load already verifies, so binding costs nothing and a sidecar beside a rewritten table
reads as absent. `graph.metadata` stays untouched: its tail is the ordinal binding that the JVM
reader and the proof chain read from the last 36 bytes, so a new binding there would have broken
both. The reader answers from the summary while the table is unread and from the table's own state
afterwards; parity is proved on the interop fixture (`persisted_key_summary_*`) and by the
fixture64 query-correctness oracles, since a wrong summary changes a `keys()` histogram. The
table itself is still needed by the first request that renders a declared type, and where that
read goes was measured three ways: on first use it was a 1.5–2.3 s cold row; after the server
listens it competed with the first requests on the same cores and slowed a heavy aggregate by
50%; so the server reads each table on a second thread beside the single-threaded loader and
is ready with the tables read (`serve::DeclaredTableReader`), about 1 s of CPU inside the
loading boundary and no wall. Deferred work is not free anywhere: put it where the gate that
owns the cost has room, and never where it overlaps what another gate measures.

### Bind Persisted Nodes to Side Tables by String ID, Never by Spelled Keys

A property read of a mapped node must not rebuild the member key the table was saved under: the
Kotlin engine spelled (class, name, JVM descriptor) from freshly decoded strings, hashed them and
let the table decode its own texts per probe, and the first complete JVM multi-graph measurement
put `feature-nodes` at 2.3× and `feature-methods` at 3.5× the base (Attempt308). The record already
carries the string IDs and the GTY05 table keys its rows by the same IDs, so a graph that can answer
by ID exposes `Graph.declaredTypeBinding()`, the index (class ID, name ID) → rows is built once per
table, erased shapes compare as (leaf name ID, dimensions) ints, and presence flags are read off the
row's ints. The native reader (`field_type_by_ids`) had done this from the start; a Kotlin feature
that mirrors a Rust one should mirror its lookup path too, and a per-node cost is only visible
under the multi-graph measurement, never in the single-graph tests.

### A Presence Question Must Cost What a Name Check Costs

Binding by string ID (above) made a declared-type lookup cheap, and `IS NOT NULL` over every node
of 64 graphs still paid 22% for it, because the base answers a property it does not have by its
name alone. The saver resolves every node and knows the method order it writes, so it persists
the answer (`graph.declared-presence`: a bit per node id, a shape byte per method, bound to
`graph.types` and to its own digest), and the engine reads a bit where it resolved a row
(Attempt310). When a feature adds a per-node question to a hot scan, measure it against a base
that never asks it, and put the work where the saver already has the answer.

### A Sidecar Indexed by Node Id Binds to the Node Layout

`graph.types` binds `graph.metadata` and `graph.strings`, not `graph.nodedata`, so a sidecar
that answers per node id (`graph.declared-presence`, `graph.declared-keys`) and was bound to the
table digest alone would accept the same table's sidecar from a graph whose nodes are numbered
differently, and a wrong `ABSENT` bit answers `IS NOT NULL` without consulting the table
(review of #174, Attempt311). The save now hashes the node data as it writes it and records
`graphite.nodeLayout.sha256` in `forward.properties`; each such sidecar carries both digests and
its own trailer, readers compare the bindings and never hash the node data, and the native reader
also checks a summary's partitions against the type index and the table's counts before it skips
a scan on them. Ask of every sidecar: which file's bytes does each of its answers depend on, and
is every one of them in the binding? Likewise `MethodDescriptor.signature` has no return type:
anything keyed by it collapses a bridge onto its covariant override (`identity` is the full key),
and that includes the external identity a Cypher client sees: `elementId`/`qualifiedId` of a
Method are built from `identity` in both engines, never from the signature.

### Node Order Must Not Depend on Identity Hashes

SootUp's `resolveFields()` returns a `HashSet` of `JavaSootField` without a `hashCode`, so it iterates
in identity-hash order. HotSpot seeds that generator the same way every run, so a revision builds the
same graph twice, but any change in how many objects the build hashes first (new snapshots, a new
table) renumbers the fields a body never references, and an order-sensitive gate query (`LIMIT 200`
without `ORDER BY`) then flags a reorder on classes the change never touched (Attempt309). Sort any
SootUp collection before numbering nodes from it; `SyntheticIdentity` and `visitFieldsForClass` do.

### SootUp 3.x: What the Upgrade From 2.0.0 Changed

- API renames, all mechanical: `StmtGraph`/`MutableStmtGraph` are `ControlFlowGraph`/
  `MutableControlFlowGraph` (`builder.controlFlowGraph`), `Local`/`Value`/`Immediate` live in
  `sootup.core.jimple.common`, `BodyInterceptor` in `sootup.core.interceptor`, `Stmt.getUses()`
  returns a `List`, `AsmUtil.asmIdToSignatures` is plural, and `ApkAnalysisInputLocation`
  takes an `AndroidVersionInfo`. `SootMethod`, `SootClass` and `SootClassSource` are interfaces;
  test fakes extend `JavaSootMethod`, `JavaSootClass` and `JavaSootClassSource`.
- The bytecode frontend no longer hands out an `AsmClassSource` with a `ClassNode`: it converts
  each class into an `OverridingJavaClassSource` that already holds one `JavaSootMethod` per
  method (its ASM `MethodNode` is the body source) and releases the `ClassNode`. The adapter's
  streaming path reads those methods instead of reflecting on `classNode`; without that it
  silently fell back to `sootClass.methods`.
- `JavaSootMethod` memoizes its body. Resolving graphs through the methods the view holds keeps
  every body of the corpus alive and ran the Android SDK out of a 4 GB heap; the adapter
  processes a detached copy of each method (same body source, own cache) and drops it.
  `AsmMethodSource` keeps per-instruction scratch maps after resolving a body; the adapter
  nulls them after every path that resolves one (the method pass, the enum initialiser, bridge
  bodies, and the view's own methods once a call-graph algorithm has run), not only in the
  streaming sequence, whose `finally` runs before a `toList()` consumer resolves anything and
  never runs for an abandoned `firstOrNull`.
- The DEX frontend is eager where the bytecode frontend is lazy: `DexClassSource.resolveMethods()`
  jimplifies every method and runs the body interceptors to *list* a class's methods, and the
  class the view caches memoizes the list. A signature lookup (`declaresMethod`, dispatch's
  method index, enum safety) therefore converted and pinned every body of the class it asked
  about, more than half of the fixture APK's bodies before the graph pass reached them, and a
  fold that asked about an enum whose initializer was the body being intercepted converted that
  body again inside its own interception: the second resolution replaced the fold's ordinals and
  the folded graph lost the call's ordinal (`Right.<init>` in `DeclarationLookups`). Declaration
  lookups read dexlib headers (`DexClassSource.methodHeaders()`), the graph pass converts each body
  once through the headers, a body converted ahead of the pass (enum initializer, bridge, enum
  safety) is lent to it through the build's `DexBodyLedger` and dropped when taken, and enum safety
  answers conservatively, without caching, when the initializer it needs is one of the bodies
  whose fold is asking (`DexBodyLifetimeTest`). The ledger belongs to one build (opened by
  `buildGraph`, found by the fold interceptors through the view, closed with the build) and holds
  bodies only of classes pass 2 reads: a process-wide ledger kept the previous build's `processed`
  set and brought the double conversion back on a second build over the same view, and one that
  held every lent body kept library enum initializers the scope excludes until dispatch ended.
  Extensions get the methods the pass built, bodies included, on a class of their own, not the
  view's class, whose method list would convert every body again. A body that fails to convert,
  bridge or enum initializer included, fails that method alone (`catchingMethodFailure`, the
  one list of per-method failures). The adapter never asks the view's own DEX classes for their
  methods (an opt-in SootUp call-graph algorithm still does); an abstract DEX method no longer runs the interceptors on its empty body.
- `AsmClassSource.resolveMethods()` collects into a `HashSet` keyed by identity, so the order
  changes from load to load; the adapter sorts by signature. Unsorted, synthetic fingerprints
  were non-deterministic across two loads of the same classes.
- The type assigner gives every local a type: the parity baseline moved 7904 `type=unknown`
  facts to concrete types, nothing else changed. The richer `type` values also exposed a
  Kotlin engine bug the Rust parity harness had never hit: `RETURN n.type, count(*) ORDER BY
  n.type` was not sorted, because the grouped path never evaluated the sort key on the
  group's source row the way the Rust engine (and the non-grouped Kotlin path) does.
- The frontend semantic gate (`frontend-correctness/expectations.tsv`) names locals by type, so
  its oracle must say what the source holds, not what a frontend happened to infer: 2.0.0 left
  loaded locals `unknown`, which let a `forbid FIELD_LOAD ... local:int` pass in a method that
  really does read the field back (`return stored + values[0]`). Under 3.0.1 such rules are
  rewritten to the source types, and a forbid names an edge no source can produce (a
  reversed field store, an array store into an `int`). DEX registers stay untyped; 3.0.1 fixed `sput`/`aput`/`iput` read back as loads, so
  those entries left `known-deviations.tsv`.
- 3.0.1 built a large corpus 10-20% slower than 2.0.0 (kotlin-compiler: +22% on the CI gate,
  whose limit is 20%; +9.6% on an M3 Max). JFR alone could not say where: the extra wall
  time was main-thread CPU in the graph pass that the sampler under-reported, and the only
  measurement that resolved it was per-phase main-thread CPU time
  (`ThreadMXBean.getCurrentThreadCpuTime()` at each phase log) next to process CPU and GC time.
  The cause is SootUp 3's eager class source: `AsmJavaClassProvider.createClassSource` reads
  the file to check its name, reads it again, and wraps it in an `OverridingJavaClassSource`
  that converts every method's descriptor and annotations and every field of every class as
  the input is enumerated, before the graph pass, on code the JIT has not compiled, and
  under the identifier factory's lock (`cache.asMap().computeIfAbsent`, which locks on a hit
  too) when the enumeration runs in parallel: parsing 25k classes on four cores cost 17 s of
  CPU for 5.7 s of wall, against 4.5 s serial. It then drops the `ClassNode`, so the field
  generic signatures the adapter read off the node in 2.0.0 had to be read again from the
  class file, one zip entry per class (0.45 s on Tika). `ParsedClassLocation` parses each
  class once into SootUp's own node (`GraphiteClassNode`, in SootUp's package because
  `AsmMethodSource`'s constructor is package-private) and hands the view the lazy
  `AsmClassSource` that 2.0.0 handed it, so members are resolved when the graph pass reaches
  the class, on hot code and one thread; the field signatures are kept from that parse
  (`fieldSignatures`). The other costs of this frontend's that the phase CPU found, each a
  few hundred milliseconds: `resolveMethods()` called two or three times per class (each
  call converts every descriptor again; `bytecodeMethods` reads the class's memoised methods
  and caches them while the class is processed), the method sort rendering a signature per
  method (sorted by the method node's name and descriptor), the ordinal pass resolving each
  callee a second time (resolved once, by the identity of the invoke's signature object,
  for the ordinal pass and the call-site pass), and `getDeclaredField` per method for the
  scratch-field release (looked up once per class). Resolving bodies ahead on worker threads
  was measured and rejected: 4 s slower, from the same lock. A shared `AsmJavaClassProvider`
  across threads produced a `ClassNode` whose methods were plain `MethodNode`s (a
  `ClassCastException` in `resolveMethods`); one node per class does not.


### The Benchmark Proof Chain Compares an Actual Arm by Its Shape, Not Its Slot

The fixture64 gates prove each non-accepted arm's 64 graphs equivalent to the accepted baseline's
(4f2ccf3) before comparing latency. The chain was written while the only actual arm was the
candidate, and it assumed the candidate's shape in five places: the renderer kind of the `B`
comparison slot, the production formatter tests, the declared-type table, the raw local array
rendering, and the JVM derivation's declared bindings. A PR rebased onto main gets main as its
parent arm `A`, compared in the same slot with the baseline's flat renderer and no table, and every
one of those assumptions failed in turn, one CI hour apart. Lessons:

- A fact about a writer (its renderer, whether it writes `graph.types`) is read off its bytes
  (`formatter_binding.formatter_kind`, `declarations.table_shape`) and recorded in the rule or
  the receipt, never inferred from which slot the arm is compared in.
- The facts are tied to each other where they are one feature: the writer that keeps every array
  rank is the one that writes the table, so the outer runner refuses a rank-preserving writer
  without a table and a flat one with it; a candidate build that silently lost its table cannot
  pass as "a parent".
- A claim that does not apply is recorded as not applicable, not as verified: a flat writer's
  audit says `productionFormatterTestsApplicable: false`, and every consumer checks the verdict
  against the pair's renderers rather than for `true`.
- The 4f writer is not byte-deterministic (two builds of one shard differ in `graph.metadata`
  and `graph.nodedata`), so "A's graphs equal C's" is never a usable shortcut; the proof's
  corrections are what absorb that, for any pair.
- Before pushing a fix for one failing CI step, read the arm's remaining steps against the
  arm's actual shape; each later step would otherwise cost another full run.
- A consumer gate restores the whole checkpoint closure onto a hosted runner's disk, so every
  evidence file a stage seals is paid for again by every consumer, per arm. The per-node raw
  local proof reports (16.8 GB for one arm's 64 graphs) and the raw local exports (10 GB) made a
  two-arm chain 93 GB where 56 GB had fit; both are JSON lines that gzip 13–20×, and the readers
  decompress on the gzip magic so a pin remains the digest of the file's bytes. Size the evidence
  for the consumer, and do not hardlink identical files across arm directories: the JVM reader
  rewrites files beside a graph in place.
- The hosted runner image rolls out while a four-hour run is in flight (run 912: sealing jobs on
  one provisioner version, every job from 10:54Z on the next). Bind a chain's toolchain by
  content digests, never by the image's version label; a label check only turns a rollout into a
  failed run. The JDK's trust store (`cacerts`) is image configuration, not toolchain: it changes
  between images and nothing in the chain reads it, so it is required present and its content
  drift reported, not refused (run 913).
- A whole-process RSS on a host that cannot hold the mapped graphs beside the heap (10.4 GB of
  graphs, a 9 GB heap, 16 GB of RAM) is the engine's memory plus the share of the graphs the
  kernel kept resident, and that share is set by what else the host held: the first cell of a
  stage, after the input verification and the restore, held 3 GB less than the same binary in
  the sixth cell and re-read 7 GB from the disk, failing the RSS rule by position alone (runs
  38661758869, 38706906914). Drop the whole page cache before every cell, not only the graphs,
  and record the host's memory counters and the anon/file split of each sample beside the
  verdict, so a pressure one cell saw is visible in its record rather than inferred.

### Application Identity and Body Scope Are Two Settings, and a Node Is Not a Status

`includePackages` said two things at once: what the application is, and which bodies are built.
A build that named its application packages therefore built no body of any library, and a Spring
Boot or WAR build did not even load a nested jar that held no application package (issue #192:
`kotlin-stdlib` beside the application turned a valid resource proof into a failure, because the
graph stopped at the stdlib call). `LoaderConfig.dependencyBodies` (`DependencyBodyScope`) is the
second setting: a library class it covers is processed as an application class is, its bodies and
fields, but registers no endpoint and runs no extension, and its artifact keeps the `LIBRARY`
role. The loader keeps a nested jar the scope names, or one that holds a class of a scope
package, whatever `includePackages` says (`jarInScope`). Lessons:

- A proof cannot read completeness off the graph: `processMethod` creates the method and its
  `ReturnNode` before the body is read, an out-of-memory body is skipped and the build goes on,
  a streaming resolution failure is a log line, and a method with no outgoing call looks exactly
  like one whose calls were never read. `Graph.analysisCompleteness()` records, per class, whether
  it was analysed, excluded by scope or failed to resolve, and per method every status other than
  `ANALYZED` (`ABSTRACT`, `NATIVE`, `NO_BODY`, `INCOMPLETE`, `RESOLUTION_FAILED`,
  `ANALYZED_WITHOUT_CONTROL_FLOW`), keyed by the full identity; `Graph.analysisStatus(callee)`
  adds `EXTERNAL` (never loaded) and `UNKNOWN_MEMBER` (analysed class, no such method), and
  answers `null` on a graph built before the evidence existed. Record the exceptions, not the
  corpus: a map of every analysed method would have cost a string per method on every build.
- A call site's `callee` is the declaring method as the adapter resolves it, not the class the
  bytecode spells: `kotlin.text.StringsKt.trim` is `StringsKt__StringsKt.trim` in the graph, and
  asking about the facade answers `UNKNOWN_MEMBER`. Ask about what the `CallSite` holds.
- `Graph.hasMethod` is an index lookup on every implementation; the mapped graph answers through
  the method index's class range, never a scan per callee, because a proof asks it once per call.
- The evidence is a sidecar (`graph.completeness`) whose own trailer digest the save records in
  `forward.properties` beside the node layout digest it carries, read on first use, like the
  other sidecars and for the same reasons: a record-format
  bump fails the base revision's reader across every gate, a file the base never opens costs
  nothing, and a file left beside a rewritten graph must read as absent. It names classes and
  methods, not node ids, so it needs no layout to read, only a binding to the save that wrote it.
- The scope is part of the fold provenance (`dependency_artifacts`, `dependency_packages`): a
  build with more bodies holds more calls, and a key selected on one scope may name another call
  on another. New identity keys are written only when set, so earlier plans read unchanged.
- Duplicate class definitions are detected from the archive listing, not the view (the view holds
  one class per name), across every nested jar whether loaded or not; a `META-INF/versions/`
  entry marks its archive multi-release rather than defining a class, since this frontend reads
  the base version as SootUp does. The existing bogus `META-INF.versions.9.x.Y` origins the
  listing produces for unloaded jars were left as they were: changing `classOrigins()` of
  multi-artifact graphs is a separate change.
- `DependencyBodyScope.Reachable(maxClasses)` is the selective expansion: every library jar is
  loaded, pass 2 reads the application, then a worklist reads the class of every noted callee
  (declared callee, CHA overrides of a virtual one, the class a `new` names) and the class that
  declares the field every static field access resolves to (`getstatic` runs its initialiser
  with no call in sight, review of #193; `Child.value` on a field `Base` declares initialises
  `Base`, not `Child`, and javac spells a superinterface's field through the implementing
  class, so the lookup is the JVM's: the class, its superinterfaces, then its superclass, per
  reference and before the class is deduplicated), and before each class it reads the classes
  the JVM initialises first (its superclass, and every superinterface that declares a default
  method, JVMS 5.5: an interface initialiser runs with no call in the class's bytecode) until
  nothing new is reached or the budget is spent; the frontier past the budget is `NOT_EXPANDED`. Callees are
  noted at call-site creation only under that scope (once per callee, by identity: descriptors
  are canonical per signature), and the expansion runs before the dispatch fixpoint, so a
  function-object class the application allocates is read through its constructor call and its
  body is a dispatch target; it runs once more after the fixpoint for bodies reached only through
  a resolved function value. Only library classes are reached: `--exclude` keeps excluding.
- A call on a function value that resolves to nothing is a gap, not a call with no effect:
  after the fixpoint, every pending dispatch whose holder saturated (`SATURATED_TARGETS`, by
  identity) or resolved no target is recorded by call-site node id (`CallSiteGap`). Resolving
  some bodies does not close a call either (review of #193): a receiver that merges a lambda
  with a parameter no known caller fills ran the lambda in the graph and nothing for the other
  branch. A slot nothing flows into and nothing seeds holds a value the scope cannot name, and
  so does everything it flows into; one pass over the final flow graph marks them
  (`computeOpenSlots`), and a resolved call on an open slot is `DISPATCH_PARTIAL`. The closure
  derives the override flows itself (`expandOverrideFlows`): the fixpoint records a parameter's
  flows to its overrides only once a target reaches it, so an interface parameter that only an
  unknown value reaches had no flow to the implementation's parameter, and `Impl.use(cb)` read
  as complete while `Sink.use(external)` ran it too. A saturated
  holder lost its targets rather than never having any: the loss follows its flows and its
  seeds (`lostSlots`, `lostSeeds`), so `choose ? lambda : saturatedField` is partial and a call
  downstream that resolved nothing is saturated, not unresolved. With cross-method tracking
  off the same question is answered per method: a local assigned from a parameter, a field, a
  call result, an element of such an array or a copy of such a local is open (`openLocals`),
  openness follows a store into an array to the array and its aliases whatever their type says
  (`inheritOpenness`), and a call on it that resolved a lambda is partial too. A reached
  stdlib carries thousands of them (its own `invoke` calls on values from outside the scope),
  which is the honest answer; a test asserting the exact gap set on a real stdlib is wrong.
- A static field reference is the field of the class that declares it, by the JVM's field
  resolution (`resolvedFieldSignature`), for the field node and the dispatch slot alike: javac
  spells an inherited or interface field through the class it is read from (`getstatic
  Leaf.inherited` on a field `Top` declares), and keyed by that spelling the initialiser's
  `FIELD_STORE` ended on `Top.inherited` while the read started on a second node `Leaf.inherited`
  that nothing wrote (review of #193). Instance field references keep the class they spell
  for the field node: javac spells every inherited instance field through the subclass too, so
  resolving them is a graph-wide identity change to be measured on the corpora and declared to
  the gates first. Their dispatch slot is resolved all the same (`Base.install` storing
  `this::value` into `Base.callback` and `child.callback.get()` reading `Child.callback` are one
  slot), or the call dispatched to the overwrite alone with no gap (review of #193); the slot
  of a Kotlin callable reference's `receiver` resolves the same way on both sides.
- `Reachable.roots` restricts which application classes seed the expansion (the others are
  still read; they are the application), and a root's reach runs through the application: an
  application method nothing followed has reached holds its notes (callees, classes its
  static accesses initialise) with the method, and a followed call, override, resolved function
  value or class initialisation that reaches the method releases them (review of #193: a root
  calling `Helper.read()` that calls `lib.Live.read()` left `Live` unread). The walk over the
  classes the JVM initialises first goes through an analysed application class to the library
  class it extends (`lib.Owner extends app.Mid extends lib.Base`: `Base` was never reached
  because `Mid` was already read). `BOOT-INF/classpath.idx` orders a Spring Boot jar's
  nested libraries as the launcher loads them, for the view's input locations and for the
  duplicate-definition evidence alike, so the definition the graph holds is the one that runs;
  other layouts keep the listing order; every archive the listing names is ranked, loaded or
  not, since an archive without a role is a library, never the application. A root decision is
  the caller's: a call on a function
  value is resolved after every class was processed, so a flag left by the last class is the
  wrong class's (review of #193); the resolved call seeds by `callSite.caller`. An APK beside its
  platform jar is a single-artifact input for the graph's origin index, which stays empty, but
  the evidence names the input location each class was read from, or the platform's classes read
  as the APK's and no scope could name them. The Rust reader (`graphite_storage::completeness`,
  read on first use) answers `analysisStatus(x)`/`dispatchGap(c)` in both engines: without it the
  production query path could not tell an unread body from one that calls nothing.

### A Graph Directory Is Sealed, Saved Whole, and Numbered Per Build

- `GraphStore.save` truncated files in place: `save(loadMapped(dir), dir)` left a graph with no
  nodes, and a `backward.*` transpose derived from the previous graph in that directory answered
  the new graph's `incoming()`. The save now fills a sibling staging directory and swaps it in
  (`GraphDirectoryPublication`), refusing a target that holds anything but graph files, so no
  writer keeps a list of stale files to delete.
- Every writer seals the directory with `graph.manifest` (producer, storage format, size and
  SHA-256 per file). Readers check sizes before decoding (one `stat` per file, so loading pays
  nothing measurable); hashing is `verify`'s job, or `GRAPHITE_VERIFY_GRAPHS=1`'s. Before it, the
  Rust reader padded a short `graph.labels` with zeros and decoded a truncated `forward.graph`,
  answering queries from the wrong bytes. A file derived after the save names the manifest digest
  it was derived from instead of being listed. A test that tampers with a file to reach a
  reader's own validation unseals the directory first (`unsealGraph`).
- `NodeId.next()` was one process-wide counter, and every persisted index is sized by the
  largest id: the same input built twice in one JVM, with 1,000 ids allocated in between, wrote
  a node offset index three times the size. `JavaProjectLoader` numbers each build from 1
  (`NodeId.numbered`), and ids handed out afterwards stay above every built id.

### Two Engines Drift Where Nothing Compares Them

A differential probe of the same queries through `graphite query` and `graphite.jar query`
found the Kotlin engine answering `7 / 2` with `3.5` and `2 ^ 3` with `8`, both engines
mishandling `Long.MAX_VALUE + 1` (one wrapped, one widened to a double), Kotlin crashing in Gson
on `sqrt(-1)`, printing a stack trace for `CREATE` and the last line (`^`) of a regex error, and
Rust panicking on `substring('abc', 2, -1)`. Both now follow openCypher arithmetic, fail
overflow with `long overflow`, and share one-line messages. Run such a probe whenever one engine
changes a value or an error, and pin the agreed answer with a test in each engine.

### A Test Must Be Able to Refute the Claim It Is Cited For

Four review rounds of #229 found the same shape of defect: the test passed, and would have
passed for a wrong implementation too.

- The node schema's tests compared a record's length, so a schema that typed a field otherwise
  or exchanged two fields of one encoding stayed green. Compare what a definition *says* (names,
  types, values) to an independently written expectation, cover every variant the format has,
  and commit the mutations that must fail (`a schema that names or types a field otherwise is
  caught`). A claim like "every codec is held to the schema" is only as wide as the mutations
  that refute it.
- UNION paging was fixed three times from hand-picked cases. The contract ("every window is
  a prefix of the unwindowed result, and reports a next page exactly when rows remain") written
  first and checked over generated queries, with each operator chosen independently, found the
  mixed `UNION`/`UNION ALL` defect and one `main` already had (`1 UNION 2 UNION ALL 1 UNION 3`
  answered `3`: the merge seeded its keys on top of an earlier UNION's).
- A write API needs its conflict rule before its first line: an extension's second annotation
  of one name replaced the metadata entry and appended a second node. One fact in two
  representations is written at one place, checked before either is touched. Note that the
  metadata key is the member *name*: overloads carrying the same bytecode annotation share an
  entry and have a node each, on `main` too.
- A piped check reports the last command's status: `cargo clippy ... | tail` is green whatever
  clippy said, and so is `gradlew ... | grep -v noise` red when nothing is left to print. Use
  `set -o pipefail`, or write the log to a file and read the tool's own exit code; and read a
  test report's timestamp and test count before calling it a pass (a failed compile or a
  failed detekt leaves the previous run's XML in place).

### A Join Must Cover Everything the Caller Can Observe

`executeSplitCallSiteTasks` joined its background worker through a latch the worker released
in its own `finally`, while the active-worker count was decremented by a wrapper *around* that
task: the join returned with the worker still counted. The window is a few instructions wide
and opens when waking the joiner takes the worker's processor, which a busy host does; it was
on `main`, and one full local check failed on it while another build ran. Lessons:

- When a join exists so that a caller sees no trace of the worker, everything the caller can
  observe (a count, a metric, a released resource) belongs inside what the join waits for.
- A stress test did not catch it: 20,000 rounds with every processor busy failed one run in
  five. The test that does is a seam (the function takes how a worker is counted) and a
  negative wait: the worker leaves the count on the test's word, and the call must not have
  returned 300 ms later. A correct implementation can never fail that; a wrong one fails it
  unless the host stalls, so the test has no false failures and near-certain detection.
- A scheduling-sensitive failure in a test the change did not touch is still a finding. Read
  the product code under the test before calling it a flake.

### A Framework View Reads the Graph; It Is Not in the Graph

The framework-semantic layer is a table (which annotations declare a bean, a factory, an
injection point, a name, a preference, per container) and views that apply it to persisted
annotations, methods, fields and the type hierarchy (`backend/explore/src/wiring.rs`, beside
the endpoints view). No frontend learns a framework, a graph saved before a view existed
answers it, and a new container is a row. Keep the resolution rules a pure function over
beans and points (unit-tested without a graph) and prove the extraction with real annotated
bytecode: the first real build listed an annotation type as a bean because it carried
`@Service`. Append a new MCP tool after the existing ones; tests and clients index the list.

### Count Instructions When the Host Cannot Hold Still

Loading CPU came out 3% to 6% above the base in four pairs of the pressure protocol, on a
host whose two base cells differed by 9%: a repeated direction and no decidable size. `valgrind
--tool=callgrind` on one graph's load gave the answer in two runs: +1.27% instructions, every
one of them in the forward adjacency build, where this PR's check that no arc points past the
last node searched each row as it was decoded. Done once over the whole target array (the
largest target decides; the offending row is looked up only to report it) it costs +0.30%
and refuses the same graphs (Attempt328). When a difference repeats in direction and drowns
in run-to-run spread, measure something the scheduler cannot move (instructions, allocations,
bytes read), attribute it to a function, and only then go back to wall and CPU time. And a
safety check belongs where the data is already in one array, not inside the loop that
produces it.

When a table and the sentence under it disagree, the table is right: an earlier version of
the acceptance text said three cases were "not slower in either order" above a table that
showed two cells slower. Generate such sentences from the numbers (the judging script now
prints the no-tolerance reading: slower in both orders, faster in both, direction follows
the order), and state the stricter reading next to the tolerant one when a reviewer holds
you to it. The corrected section then said `shape-with-aggregate` was "faster in both orders
on both" quantiles beside a table whose BA p50 was 257.0 → 265.2: a sentence typed from
memory of a table is the same defect twice. Every such sentence is a line the analysis
script printed.

**Count per case, over the served workload.** One graph's load told nothing about queries.
`graphite serve` over the 64 graphs under `valgrind --tool=callgrind --instr-atstart=no`,
with `callgrind_control --zero` before a request and `--dump=<name>` after it (the short
`-d name` reads the name as a process to control and dumps nothing), gives every case of the
workload a count that five repeats reproduce to 0.0% for a heavy case and a few percent for
a tiny one. It showed in one run what four pressure pairs could not: the three cases the
review named execute the base's instructions to 0.02%, while 54 others executed 1% to 10%
more, from two causes nobody was looking at.
- An inlining decision is part of a change. The scan's source was byte-identical to the
  base's and ran four instructions more per record: a bound added to `Graph::node_offset`
  tipped the compiler into calling it from the sweep's closure and inlining the record read
  instead. `#[inline]` is a hint; a lookup that sits in every hot loop is `#[inline(always)]`
  (Attempt331). Attempt326 had tried the cheaper comparison alone, timed it on a case that
  never reaches the function, and reverted it for showing nothing.
- Read what a framework does per connection. `axum::serve(listener, router)` converts every
  route again for every connection (`Router::with_state(())`), about 115,000 of the 459,000
  instructions of a zero-hit request for a client that sends `Connection: close`, and more
  with every route a PR adds; `router.into_make_service()` clones one reference count (Attempt330).
  The base paid it too, which is why it looked like nothing.
- Count the path a real client takes as well as the harness's. Removing the per-connection
  cost left a request on a kept connection 10% above the base, which the harness, closing its
  connection each time, could never show: the page offset was read by a fourth parse of the
  request body (each reader parsed it for itself; one parse now serves all, Attempt332), and
  UNION paging cloned the query's clauses before every read, for every query, once per graph
  (only a branch that can be read again is cloned, Attempt333). A loop written for a rare
  case must not charge the common one for the rare one's freedom to retry.
- Give a judgement its null. "Slower in both orders of one AB/BA pair" was the review's count
  against the candidate (18 cases at p50, 16 at p95). Run under the same protocol in the same
  session, the base against a byte-identical copy of itself gives 6 to 21 of 73, one case
  slower in all eight cells of four rounds, and a load CPU that differs by −12% to +12% and
  follows the order the arms ran in. Declare the rounds and the statistics in a file before
  the first run, run the control interleaved with the candidate, and print every sentence of
  the write-up from the script that computed the table: the control can come out ahead of
  the candidate (it did, in the second execution), and a write-up that says so is the only
  kind a reviewer can check.

**What a protocol holds fixed is part of what it measures** (Attempts 334 to 336).
- A lookup fixed for the loop that showed it is not fixed for its other callers. Attempt331
  inlined `Graph::node_offset` so a scan's loop could hoist the bound's operand; two functions
  called once per node could not hoist it and paid ten instructions a node, in queries no
  count had covered. When a hot lookup changes, count every caller's own instructions on a
  workload that reaches it, and keep what the bound compares against where one load finds it.
- A count is comparable only with one callgrind process on the host: four at once beside a
  release build added 0.45% to the same binary's request, because a server that waits
  executes instructions too. Totals of an allocating request also move by about 0.2% between
  two processes (libc's `memcmp` and jemalloc's extents); attribute by function.
- One shuffle seed for every run makes every run serve the same order, and an arm whose
  requests take a different time then meets the same different coincidences each time: the
  candidate's peak RSS was above the base's in four blocks of four, and above it in one of
  four under four other orders, which shows the excess does not recur and not why it
  occurred. Give each block its own order and every arm of a block the same one, so the
  question does not arise.
- Three rounds of a measurement that moves by 10% between rounds are an impression. "Slower
  under concurrency in both heads" was reported from three, and twelve rounds showed nothing
  for one case and overlapping ranges for the other. Say what the sample can carry, or wait.

**A diff-relative count is blind to what the base wastes too** (Attempts 338 and 339).
- Four attempts compared the candidate's instructions with the base's, function by function,
  and brought every case below the base. The case the review still held above it spent 45% of
  its request finishing groups: each group cloned its first row, renamed its aggregates,
  rebuilt its output row by insertion and copied it back for an ORDER BY the query does not
  have. The base does the same, so no comparison showed it. When a case is named and the diff
  explains nothing, profile the case alone and read its largest inclusive costs against what
  the query asks for.
- Rows cloned from one another share one hasher, so a request has one SipHash key: in one
  process in a few, two variable names fall on the same tag and every insertion compares
  them, about 0.5% more instructions for the same binary. A count that differs only in
  `HashTable::entry` and `memcmp`, with equal call counts, is that; repeat the process, do
  not chase the function.
- A mutation caught only by another module's test is a finding about your own test. The
  comparison with the replaced implementation passed "every first row is kept" because the
  out-of-order input sat on a group whose later rows merged over it. Put the distinguishing
  input where nothing after it can restore the answer, and read which test failed, not only
  that one did.
- `rustfmt` changes a release binary (a panic's line number is in it). Count and name the
  build of the tree that is committed, not the one from before formatting.
- In a closed loop of a fixed number of requests a case's latency is also its neighbours'.
  Attempt338 took 30% off two of six cases, and two cases whose instructions did not change
  had a higher p50 than under the parent in four blocks of four (+91 ms, +130 ms); served
  alone on both binaries, the unchanged cases did not differ. Before reading a
  parent-relative slowdown of a case that executes the same instructions, serve the
  unchanged cases by themselves on both binaries: equal there is company, slower there is
  the binary.

### "Infrastructure" That Only Your Head Hits Is Your Change

Three of five benchmark attempts on #229's last heads lost the head's JMH build to an HTTP 429
from Maven Central, each time on `error_prone_annotations-2.47.0.jar`, never on the base, and
twice I wrote that it was not the PR's. It was the PR's exposure: `:sootup` had changed its
dependency on `sootup.core` from `implementation` to `api` (its extension SPI names `SootClass`),
which put `sootup.core`'s guava on `:webgraph`'s benchmark compile classpath, where it selected
`2.47.0`; the runtime classpath, which also holds `:sootup`'s implementation dependencies,
selects `2.48.0`. The benchmark job restores its dependency cache read-only from `main`, so the
one artifact `main` had never resolved was one download per run from a host that rate-limits
hosted runners. The benchmark's compile classpath now resolves consistently with its runtime
classpath (`shouldResolveConsistentlyWith`), and needs nothing the runtime does not.

- A transient failure that names the same file every time, and only on one side, is asking
  what that side resolves that the other does not. `dependencyInsight` on the failing
  configuration at both revisions answers it in a minute.
- A dependency's scope is every dependent's classpath: `implementation` to `api` changes what
  dependents compile against and which versions win there. Check that compile and runtime
  still select the same versions.
- Reproduce a cache miss without the network: copy the Gradle home, delete the artifact, build
  with `--offline`. It fails on exactly the hosted file before the fix and builds after it,
  also with the artifact's metadata removed. A fresh Gradle home that downloads everything is
  rate-limited itself and proves nothing.

### A Second Server Is a Contract: Run the Suite That Compares Them

The wiring view passed its unit tests, its end-to-end script and the MCP smoke test, and
failed CI on five pushes in a row, in the one step not run locally: `backend/bench/parity.py`
starts the legacy Kotlin server beside the Rust one, compares their OpenAPI documents, and
fails when the document declares a route the suite never calls. A route only the Rust server
has goes in `RUST_ONLY_PATHS` with behaviour checks of its own in `check_service`. Three more
things the review of that view found, all of one kind (a new surface that skipped what its
neighbours do): it ran outside the execution guard (every route that walks a graph takes a
permit, runs on a blocking thread, and counts its work against a budget and a deadline; an
output limit is not a work bound when the work is a pass over the graph), it kept the first
string of an annotation's array where the framework defines every element (`@Bean(name =
{...})` are aliases of one bean), and the service-level check was never run. Before pushing
a new route: build `:explore:shadowJar`, serve the same graphs from both servers, and run
`parity.py` and `mcp-smoke.py`. Pick the fixture jar by name: `ls core-*.jar | head -1`
found a javadoc jar a publication rehearsal had left in `build/libs`, and a graph of HTML
files answered `known: false` for every type.

A step's job status is also the status of everything after it: with the parity step red, the
CLI differentials and three end-to-end checks after it were skipped, not passed.

### One Definition Means Generated, and the Compiler Is the Checklist

The node record had five hand-written codecs in two languages, then one schema the five were
tested against. That turned a missed edit into a test failure and left the edits: a field was
still seven changes (JVM writer, reader, string collection, spill writer and reader, Rust
reader, importer writer), and the review did not accept "checked" as "defined once".
`backend/storage/schema/generate.py` writes all of them from `node-records.txt`. Lessons:

- Generate plain code shaped like the code it replaces (one function per kind, the same reads
  in the same order, the Rust reader `#[inline(always)]` into `Node::read`), check the output
  in, and fail CI when it is stale. A build-time generator in each build system would have
  been two generators to keep in step and nothing to review in a diff.
- Leave the models hand-written and let the generated code name every field in them: a model
  that has not taken a field does not compile, which is the complete list of what is left to
  edit. Where a model's name is not the schema's, that is data (a bindings file), not a
  template per kind.
- The schema has to say what the codecs disagree about. The spill writes a type by number and
  a string inline, so `type` became an encoding of its own (a `sid` on disk); the spill keeps
  two call-site fields the record leaves to a sidecar, so they are a `carried` line.
- Keep the independent oracle. Both test suites read the golden records with interpreters of
  their own; a generator checked only against its own output proves nothing.
- A generated name is linted like any other (`class_` failed detekt's `VariableNaming`), and a
  file `include!`d or declared `#[rustfmt::skip]` is still compiled under `-D warnings`.
- "Every codec" has to be counted from the code, not from memory. The first version generated
  seven and left two written by hand: the importer's string collection (its `match` used `..`,
  so a new string field compiled and then panicked in the generated writer looking up a string
  nobody collected) and a bounded decoder in `graph.rs`. Grep for every construction and
  destructuring of the model before saying the list is complete, give generated patterns
  every field by name (no `..`), and run the evolution for real: `rehearse-evolution.py` adds
  a field in a copy of the workspace, compiles it and round-trips an import, which is the
  check that would have caught it.
- A rehearsal covers the languages it compiles. The first one evolved the Rust side only and
  the Kotlin codecs it had just generated were never built; `--jvm` gives the field to the
  Kotlin model, builds every JVM module, and has each language read the graph the other
  wrote. Its mutation (the generator without the Kotlin string collection) then showed the
  JVM writer storing −1 for a string nobody collected and sealing the graph: a lookup a
  writer depends on must refuse at the write (`StringTable.idOf`), not hand back a sentinel
  a reader trips over later.

### A Status Needs a Real Input Behind It

Completeness had a unit test per status, each on a graph built in memory or with a faked
`JavaSootMethod`, and an end-to-end check over the three statuses the acme fixture happens to
hold. A jar with one call per status (`backend/bench/completeness-states-e2e.py`) found two
defects the same day: one method whose bytecode SootUp cannot convert ended the whole build,
on `main` too (`AsmMethodSource` reports it as a bare `RuntimeException("Failed to convert
...")`, and the method pass caught only `OutOfMemoryError`), and a method without a `Code`
attribute, which SootUp says has a body, came out as `RESOLUTION_FAILED` with a
`NullPointerException`'s text where the documented status is `NO_BODY`. A faked method
returns what the test tells it to; only a class file exercises what the frontend does
between the bytes and the status. For every value an enum of outcomes can take, either a real
input produces it in CI, or the document says which one does not and why. "No input produces
it" is a claim to test, not to reason out: `INCOMPLETE` (an out-of-memory error inside one
body) was written off twice, once on the argument that which allocation fails is the
allocator's choice, before a method that keeps 20,000 values on the operand stack across
15,000 jumps (300 million stack slots for SootUp to copy, in 65 KB of valid bytecode) ran a
512 MB frontend out of memory in that body every time, and converted normally in 6 GB. Find
what the consumer holds per unit of input and multiply two things the format lets you make
large; one large thing (4,000 handlers over 4,000 calls) had not been enough. Inputs no compiler emits are made from compiled ones
(a patched opcode, a class rewritten by the ASM of the frontend's own jar, a class replaced
after its caller was compiled), and the check fails when a status it exists to produce is no
longer among the answers. When catching a library's failure, take its exact shape (the bare
class and the message prefix): a `NullPointerException` of this frontend's own must still
fail the build.

### A Forked Child Holds Every Descriptor Until It Execs

Two flaky tests had one cause. `fork` copies the descriptor table, `O_CLOEXEC` closes the
copies only at `exec`, and tests of one binary run on threads of one process, so while one
test spawns a process another test's descriptors live on in the child for a moment: a freshly
written executable is still open for writing (`ETXTBSY` on the TCK probe), and an `flock`,
which belongs to the open file description, is still held after its owner dropped it
(`only_one_recoverer_repairs_a_killed_publishers_exact_files`: both racing recoverers found the
lock taken). Running the test alone never reproduces it (0 of 336); sixteen threads spawning
`/bin/true` beside it do (48 of 60). A test must not assume a lock, or a file's write access, is
released the instant its holder is dropped; wait for it with a deadline, and assert the
property that holds under interference (never two winners) separately from the one that needs
the resource free (one winner).

The executable case has a fix that needs no waiting: a test that writes a stub and runs it
writes it from a child process (`cli/src/test_stub.rs`, a shell that redirects into the file
and exits). The test process then never holds the stub open for writing, so no fork of it
can, and the run cannot be busy. A third occurrence (`build.rs`, once in CI) is what it took
to stop retrying per test and remove the descriptor from the process that forks.

### The Build JDK Must Not Shape a Baseline's Bytecode

`GraphParityRegressionTest` failed on JDK 21 with 41 facts missing, all of
`SwitchExample$1`: javac up to 20 lowers a switch over an enum through a synthetic
`$SwitchMap$` class, and javac 21 and later switch on `ordinal()` directly when the enum is
nested in the switching class, with any `--release`. The baseline records what the bytecode
holds, so it held only under CI's JDK. The sample's enum is now a compilation unit of its own,
which every javac lowers the same way (`javap` identical under 17 and 21). A corpus compiled
by the build's own JDK is an input the test does not control; give it shapes every supported
compiler lowers alike, and check a suspected compiler difference with `javap` under both.

### A File Outside the Required List Is Optional for Every Reader

`graph-files.txt` is the one list of required files, and both languages test their own
constant against it, yet the JVM loaders opened `graph.comparisons` unconditionally, so
`graphite.jar query` failed on every graph the Rust importer wrote. A list both sides agree on
proves nothing about the readers until one side reads what the other wrote:
`backend/storage/fixtures/importer-graph` is the importer's real output (a Rust test fails when
its bytes move), the JVM test loads it, and CI runs the CLI differential over it. Absent means
"none" only for a file the manifest does not list; a sealed directory that lists it and lost
it is refused by the size check.

### Graph IR Grows by Fields, Not by Chunk Kinds

The IR promises that a reader ignores unknown fields, and the reader refuses a chunk whose
`oneof` it cannot name ("IR chunk carries nothing"): a new chunk kind breaks every released
jar, a new field of an existing message does not. Completeness evidence therefore rides the
`Trailer`. The Swift bindings are checked in; regenerate them with the protoc the Gradle build
pins and `protoc-gen-swift` built from the `swift-protobuf` checkout of `Package.resolved`
(`--swift_opt=Visibility=Public`), and first confirm that pair reproduces the committed file
from the committed proto. The Apple frontend builds and tests on Linux with the swift.org
toolchain (`frontend/apple/swift.sh`), which is how its completeness was verified outside
macOS; an index role or relation the model already reads (`dynamic`, `overrideOf`) may be
unused downstream, so read the model before concluding a fact is unavailable.

### An Assertion About the Collector Holds Only for What the Test Still Holds

`ClosedGraphMappingsTest` expected one collection request per close after the first, and
failed once in a full check on a busy host with four of five. A close asks only on account of
graphs closed before it that are still counted, and a collection of the JVM's own between two
closes releases an unreachable graph first: the count was exact only while the collector did
nothing by itself. With a collection forced between the closes the old assertion got zero.
The test now holds each closed graph until the close after its own, so that close finds it
counted whatever ran in between, and waits for the files of every graph it has let go. A test
may assert what happens to an object it holds, or that an object it dropped is eventually
released; never how many collections it took.

### A Closed Mapping Is Released by the Collector, and Removed Garbage May Have Been What Ran It

The review of #229 measured the 64-graph construction fork's peak RSS 27% above the base in one
pair and 20% below it in the next. Both described their run: the fork's peak is G1's committed
heap, which differed by 40% between two runs of the base alone, and beneath that draw the
candidate carried a component the base did not have (Attempt327). The fork ends by opening and
closing every graph twice; a mapped graph's `close()` cannot unmap (JDK 17 has no supported
call, and unmapping by hand behind a live reader reads freed memory), so its files stay mapped
until a collection reaches the buffers. The base had been releasing them by accident: every
load allocated arrays sized by the process-wide largest node id, humongous garbage that started
a concurrent cycle per graph. #229 numbered each build from 1, the arrays shrank, the cycles
stopped, and up to 0.8 GiB of closed graphs stayed mapped beside a heap no remark shrank.
`ClosedGraphMappings` counts the mapped bytes of closed graphs and asks for a collection past a
budget, as `java.nio` does for direct buffers. Lessons:

- Split a peak RSS by phase and into anonymous and file-backed memory (`RssAnon` and `RssFile`
  of `/proc/<pid>/status`, sampled beside the GC log) before reading a pair's difference. The
  totals of base and candidate overlapped; the split showed a component only one of them had.
- A measurement that does not reproduce on another host is still a finding to explain. The
  first pair was set aside as noise on the strength of two Linux pairs whose totals happened to
  favour the candidate, and whose samples were never split by phase.
- Removing waste can remove a side effect something depended on: when a change deletes
  allocation, ask what the collections it caused were doing for everything else.
- Count the object that holds the resource. The first version watched the graph's context,
  which a young collection frees while it promotes the buffers, and asked for one collection in
  a read-back that needed several; watching the node-data buffer bounded the mappings in every
  run. A mutation that swaps the watched object must fail a test.
- Watch the host as well as the arms. The session's host slowed by 7% between the first and the
  last fork, and the fork leaves its spill directories in the temporary directory: fourteen
  forks filled the disk and one run died of it. Compare a candidate with the parent run nearest
  to it in time, and clean what the workload leaves behind between runs.
- A request to the collector needs a rate limit of its own: a caller that keeps its closed
  graphs reachable is asked once per budget it closes, never once per close.
- A request to the collector is a pause in everything the process is doing, and query latency
  outranks a batch job's RSS. The first pushed version asked whenever closed graphs passed the
  budget, so a server replacing a graph would have paused every request it was serving to
  release a file (review of #229). It asks only while no other mapped graph is open, and only
  on account of graphs closed before the one being closed: a serving process behaves as it did
  before the change, and a process that opens one graph and closes it is never asked. Decide
  who pays for a release before deciding how to trigger it.
- A guard decided under a lock and acted on after it is released is a guard on the past: the
  first version of that rule found no graph open, released the monitor and then asked, and a
  graph another thread had opened meanwhile was open at a third of the requests (review of
  #229). The condition, the action and everything that can falsify the condition share one
  critical section, and the test is the race itself, failing when either lock is removed.

### Why `buildGraph()` Is Not Parallelized

After reducing `SootUpAdapter.buildGraph()` from 6 passes to 2, parallel processing of classes within each pass was evaluated and rejected.

#### Where time is spent

| Phase | Per-class cost | Notes |
|-------|---------------|-------|
| `processTypeHierarchyForClass` | Trivial | A few map insertions per class |
| `extractEnumValues` | Moderate | `<clinit>` parsing, enum classes only |
| `processMethod` | **Heavy** | Statement graph traversal, node/edge creation — the bottleneck |
| `processClassFieldsForClass` | Light | Iterate declared fields |
| `processEndpointsForClass` | Light | Annotation reflection |
| `processJacksonAnnotationsForClass` | Light | Annotation reflection |

#### Why not parallel

1. **The bottleneck is upstream.** SootUp's `JavaView` construction (class resolution, body interception) dominates total load time. `buildGraph()` itself is a small fraction — parallelizing it yields marginal wall-clock improvement.

2. **Memory regression.** `DefaultGraph.Builder` uses fastutil `Int2ObjectOpenHashMap` for nodes and edges (51% memory savings over `HashMap`). There is no concurrent fastutil equivalent — parallelism would require falling back to `ConcurrentHashMap<Int, *>`, undoing the memory optimization that matters most for large applications.

3. **Shared mutable state.** Six adapter-level maps (`localNodes`, `fieldNodes`, `parameterNodes`, `constantNodes`, `methodReturnNodes`, `allocationNodes`) are written during method processing. `constantNodes` deduplication (`getOrPut` + `graphBuilder.addNode` side-effect) is particularly hard to make atomic without locking.

4. **Complexity vs. gain.** Thread-safe constant deduplication, concurrent edge list building, and race condition testing add significant complexity for a phase that processes ~200 filtered classes in under a second on typical workloads.

#### If revisited

If profiling reveals `buildGraph()` as a bottleneck on very large codebases, the preferred approach would be **per-class builders merged at end** (each class gets an independent builder, results merged sequentially after all classes are processed) rather than concurrent shared state. This avoids thread-safety issues but requires handling cross-class constant deduplication at merge time.

## Productivity Insights

### Claude vs Staff Engineer: Type Hierarchy Analysis Feature

The Type Hierarchy Analysis feature (commit `7869f98`) provides a real-world comparison:

| Metric | Staff Engineer | Claude |
|--------|----------------|--------|
| **Scope** | +4,267 lines, 23 files, 46 tests | Same |
| **Calendar time** | ~2 weeks | ~3-4 hours |
| **Pure coding time** | ~4-6 days | ~2-3 hours |
| **Speedup** | baseline | **10-20x** |

#### Staff Engineer Breakdown (8-14 days)
| Phase | Effort |
|-------|--------|
| Design & Planning | 0.5-1 day |
| Research (JVM signatures, ASM) | 0.5-1 day |
| Core Implementation | 2-3 days |
| Signature Parsing | 1-2 days |
| Test Fixtures | 0.5-1 day |
| Test Cases | 1-2 days |
| Debugging & Edge Cases | 1-2 days |
| Code Review & Refinement | 0.5-1 day |

#### Why Claude is Faster
1. **No context switching** - Uninterrupted focus on the task
2. **No meetings** - 100% of time spent coding
3. **Instant knowledge access** - No need to look up APIs or documentation
4. **Parallel exploration** - Can explore multiple approaches simultaneously
5. **No code review cycles** - Immediate iteration on feedback

#### When Staff Engineers Excel
1. **Ambiguous requirements** - Better at clarifying with stakeholders
2. **System design** - Broader architectural context
3. **Team coordination** - Cross-team dependencies
4. **Production incidents** - On-call and debugging live systems
5. **Long-term ownership** - Maintenance and evolution over years
