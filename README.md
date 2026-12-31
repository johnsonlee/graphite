# Graphite

[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE)

English · [简体中文](README.zh.md)

**Structured codebase context for LLMs.** Graphite builds queryable program graphs from JVM bytecode, Go executables, compiled JavaScript artifacts, and Swift/Objective-C projects — so AI agents can understand your codebase without reading every file.

[Production scale](#production-scale) · [Run the demo](docs/quickstart-demo.md) · [Quick start](#quick-start) · [Connect an AI agent](#mcp-integration) · [Kotlin API](#kotlin-api)

![Graphite Explorer: class relationships in a 64-graph, 19.4M-node workspace](docs/images/fixture64-explorer.png)

**64 graphs · 19.4M nodes · 20.4M edges.** Explore class relationships within a
loaded corpus of Android, Tika, Hive, and Kotlin compiler bytecode.
[Reproduce this view](docs/public-scale-demo.md).

## The Problem

LLMs working with code face a fundamental constraint: **a codebase can exceed
what fits in a single prompt.** Finding a method is only the beginning. To answer “which
constants reach this API?” or “what calls this method?”, an agent must connect
information spread across callers, fields, types, and dependencies.

Source files contain the evidence, but retrieving files still leaves the agent to
reconstruct those relationships. Graphite makes the relationships queryable so an
agent can retrieve focused context for the question it is trying to answer.

## The Solution

Graphite builds a **program graph**: nodes represent program elements and edges
represent relationships such as calls and dataflow. An agent can discover the
schema, query the graph with Cypher through MCP, and receive structured results.
The same graph is available through the CLI and web Explorer.

For example, to investigate a feature flag, query the constants that flow into the
flag API and the methods containing those call sites. The result gives the agent
specific evidence to inspect further. The walkthrough below demonstrates both
queries and their actual output.

## Why Not Just Tree-sitter?

**Program semantics are Graphite's foundation.** Its graph models values,
parameters, returns, fields, calls, and types so that code relationships become
queryable context for agents.

The JVM frontend starts from **compiled bytecode**: method descriptors, field
references, and instructions already carry information established by the
compiler. Graphite builds its program model from that foundation and can analyze
application artifacts and third-party dependencies **without their source code**.
Its JVM analysis API includes backward slicing across method parameters to find
which caller arguments supply a value.

[Tree-sitter](https://tree-sitter.github.io/tree-sitter/) supplies syntax trees.
Building comparable program analysis on top requires symbol and type resolution,
control-flow and dataflow models, argument/parameter mapping, and interprocedural
analysis. Those are substantial analysis layers beyond the parser. Graphite
provides a program-graph foundation, persistent storage, and Cypher/MCP access
in one system.

That foundation also operates at production scale: **120M nodes across 50
graphs in one process**, with 8 GB default memory and a 16 GB maximum in the
production deployment. A [reproducible public 64-graph demonstration](docs/public-scale-demo.md)
contains 19.4 million nodes.

| Question | Information beyond syntax | Graphite's queryable context |
|----------|---------------------------|-----------------------------|
| Which constants reach this argument? | Dataflow through assignments, fields, and calls | Constant nodes and dataflow relationships |
| Where is this method called? | Method identities and call targets | Call sites with caller and callee descriptors |
| Which types implement this interface? | Resolved type relationships | Indexed class and interface hierarchy |
| What does this lambda or method reference run? | Compiler-generated linkage | Implementations resolved from method handles and compiler-generated lambda classes |
| Where is this configuration key read? | Connections between code and packaged resources | Resource values and supported lookup relationships |

The graph is a static analysis of the supplied artifacts. Coverage depends on the
included classes, dependencies, and supported analysis patterns; reflection and
dynamic loading can leave relationships unresolved.

**Measured against CodeGraph 1.6.0:** Graphite identifies verified Kotlin-to-Java
property calls missing from its graph, exposes programmable aggregation through
MCP, and delivered **2.38–2.65× lower median latency** across five runs of the same
nine-caller lookup on Commons Lang. See the [comparison, raw results and reproduction steps](docs/codegraph-comparison.md)
for the exact versions, query scope and larger-project findings.

## Production Scale

**120M nodes across 50 graphs, served by one process with 8 GB default memory and a 16 GB maximum.**

The current production deployment uses `graphite serve` with the Rust backend
and memory-mapped graphs:

| | |
|---|---|
| Default memory | 8 GB |
| Maximum memory | 16 GB |
| Graphs served by one process | 50 |
| Nodes | 120M |

An earlier production snapshot with 40+ graphs and 100M+ nodes recorded the
following counts and latency. These measurements have not been refreshed for the
current 50-graph deployment:

| | |
|---|---|
| Edges | 100M+ |
| Methods | 10M+ |
| Call sites | 20M+ |
| Cypher latency, P50 | ~500 ms |
| Cypher latency, P95 | ~15 s |

Latency is over the mixed production query stream, most of it cross-graph. Narrow
queries (a class, a method, a constant) answer from the string indexes in
milliseconds; the P95 is the broad shapes that search every property of every
node. `--metrics` exposes the same figures for your own deployment as
`http_server_requests_seconds` and the Cypher families.

For reproducible local comparisons, the [benchmark runner](benchmark/README.md)
builds 64 distinct graphs from four public JAR corpora and compares two revisions
on the same machine. This is a public test workload, not a graph-count limit.
It measures cross-graph queries through the production Rust
server and reports p50/p95 for each query case. The
[CI benchmark gate](docs/benchmark-regression-gate.md) checks correctness,
complete execution and OOM failures; timing observations alone do not establish
performance acceptance.

## Try It Locally

Ask **“Which constant reaches `enableFeature`, and who calls it?”** The
[runnable Java example](docs/quickstart-demo.md) compiles a small JAR, builds its
graph, and returns `42` and `demo.Checkout.startCheckout()` from two queries.
No application server or AI subscription is needed.

After installing Graphite and JDK 17 or newer:

```bash
git clone https://github.com/johnsonlee/graphite.git
cd graphite
bash examples/quickstart/run.sh
```

See the walkthrough for the complete queries, expected JSON, and the command to
open the saved graph in the web Explorer.

## What the Graph Captures

| Relationship | Example | Question it helps answer |
|-------------|---------|-------------------------|
| **Dataflow** | `x = 42; foo(x)` → constant 42 flows to `foo` | Which constants can reach this argument? |
| **Class literals** | `registry.register(Payload.class)` → `ClassConstant {value: 'Lcom/example/Payload;'}` flows to `register` | Which classes are registered reflectively? (graphs built by v2.18.0 or earlier hold these as `IntConstant(0)`; rebuild them) |
| **Call graph** | `UserService.save()` calls `Repository.insert()` | Where is this method called? |
| **Type hierarchy** | `AdminUser extends User implements Auditable` | Which indexed types implement this interface? |
| **Annotations** | `@GetMapping("/api/users")` on `listUsers()` | Which endpoints are declared in this app? |
| **Lambda/method ref** | `items.stream().map(User::getName)` | Which method does this reference target? |
| **Resources** | `config/application.yml` inside a fat JAR | Where is a packaged configuration key read? |

## Cypher compatibility

Graphite queries saved program graphs with Cypher; these graphs remain read-only.
The native `graphite query`, `serve`, and `mcp` commands support two dialects:

- `graphite` (default) preserves Graphite's existing query and error behavior.
- `opencypher-m23` opts into standard openCypher M23 semantics.

```bash
graphite query app.graphite 'MATCH (n) RETURN count(n)' --dialect opencypher-m23
```

In both dialects and both engines, integer arithmetic stays integral (`7 / 2` is `3`,
`7 % -3` is `1`, `2 ^ 3` is the float `8.0`) and an integer result that does not fit a
64-bit long fails the query with `long overflow` rather than wrapping or turning into a
float. JSON output writes non-finite floats as the strings `"NaN"`, `"Infinity"` and
`"-Infinity"`.

For HTTP queries, set the JSON field `"dialect": "opencypher-m23"` or the
`dialect=opencypher-m23` URL parameter. The MCP `cypher` tool accepts the same
`dialect` argument. Selection also applies to cross-graph and fanout queries;
unknown dialects are rejected.

The production Rust engine passes all **3,897 scenarios** in the pinned official
openCypher M23 Technology Compatibility Kit (TCK) using `opencypher-m23`.
This covers that suite's cases, not every Cypher query, Neo4j extension, or
multi-graph performance. The Kotlin API's `graph.query(...)` uses a separate JVM
engine; the M23 result applies to the native Rust engine. See the
[TCK documentation](docs/cypher-tck.md) for compatibility details, scope and
instructions to reproduce the suite.

## Frontend Support

The JVM frontend reads JVM and Android artifacts. Building these graphs
requires Java; APK analysis also requires Android platform jars. These inputs
can be analyzed without their source checkout.

The **JavaScript artifact frontend** accepts emitted `.js`, `.mjs` and `.cjs`
files or a compiled artifact directory such as `.next`, `dist` or `build` via
`graphite build --lang js` (`ts` and `es` are aliases). A single-file entry follows
resolved JavaScript dependencies under its parent directory. Pass a directory
to include unrelated entries as well. Compile the target project first with its
own build tools. On macOS or Linux (x86-64 or ARM64), install the frontend
for your Graphite release and build the graph:

```sh
graphite frontend install js
graphite build --lang js ./dist -o project.graphite
graphite verify project.graphite
```

For JavaScript builds, the Web analyzer writes a temporary `graph.json`.
The Rust importer validates the JSON and saves the graph. See the
[graph construction paths](docs/universal-schema-logical-model.md).

`graphite frontend install ts` and `graphite frontend install es` install the same executable.
It includes the Bun runtime, TypeScript parser and standard library declarations,
so building a graph requires no separate Node.js, Bun or npm installation. Saved graphs use
the same Rust query/server and `.graphite` container commands. TS/TSX/JSX sources and `tsconfig.json` are rejected.
See [setup, artifact semantics and end-to-end validation](docs/typescript-frontend.md).

The **Apple frontend** supports Swift packages and Xcode projects/workspaces,
including mixed Swift and Objective-C applications. It reads compiler index stores
and source declarations, imports the graph through Graph IR, and supports the same
native query and server commands. Swift packages can be built with a compatible
Swift toolchain on macOS or Linux; Xcode and iOS application builds require macOS
and the application's Xcode toolchain. See [the Swift frontend guide](#the-apple-frontend-swift-and-objective-c)
and [the iOS application walkthrough](docs/ios-app-build.md).

The **built-in Go frontend** reads one Go 1.18+ executable (ELF, thin Mach-O or PE
for little-endian amd64 or arm64). It never runs the program and needs no source
tree, Go toolchain or JVM. Stripped builds (`-ldflags="-s -w"`) work when the
Go build info and PC/line table (`pclntab`) survive.

This example lists calls from `main.main` in a compiled program named `service`.

```sh
graphite build --lang go ./service -o service.graphite
graphite verify service.graphite
graphite query service.graphite \
  "UNWIND facts('go', 'call-site', 1) AS g
   UNWIND g.records AS c
   WITH g, c WHERE c.caller.key.symbol = 'main.main'
   RETURN g.graphId, c.pc, c.kind, c.callee.key.symbol AS callee, c.file, c.line
   LIMIT 20"
```

Go graphs expose versioned records through `facts()` in the Graphite dialect.
The node schema can be empty. Indirect calls have no resolved callee, and inlined
or removed code may have no separate function entry. See [Go binary analysis](docs/go-binaries.md)
for modules, functions, registers and optional runtime type information.

## Quick Start

```bash
# Install via Homebrew
brew tap johnsonlee/tap
brew install johnsonlee/tap/graphite
graphite --version

# Build app-graph.graphite and its .sha256 sidecar from your JAR
graphite build app.jar -o /data/app-graph --include com.example

# Build a graph from an Android APK
graphite build app.apk \
  -o /data/apk-graph \
  --include com.example

# Query with Cypher
graphite query /data/app-graph.graphite \
  "MATCH (c:IntConstant)-[:DATAFLOW*]->(cs:CallSiteNode)
   WHERE cs.callee_class =~ 'com.example.*'
   RETURN c.value, cs.callee_name"

# JSON output (for LLM consumption)
graphite query --format json /data/app-graph.graphite \
  "MATCH (n:CallSiteNode) RETURN n.callee_name LIMIT 10"

# Launch the web UI (graph id defaults to app-graph)
graphite serve /data/app-graph.graphite --port 8080

# Serve every .graphite file in a directory, each under its file name
# (/data/graphs/orders.graphite is served as `orders`).
graphite serve --data /data/graphs --port 8080

# Serve multiple graphs by id. Relative graph paths resolve under --data, and any
# .graphite file directly under --data is served too.
graphite serve --data /data/graphs \
  --graph orders:orders-graph \
  --graph billing:/data/billing-graph \
  --topology /rules/company-topology.cypher \
  --max-concurrent-cypher 4 \
  --cypher-max-timeout-ms 60000 \
  --port 8080

# Hot-load or replace a graph without restarting the server
curl -X PUT http://localhost:8080/api/graphs/orders \
  -H 'Content-Type: application/json' \
  -d '{"path":"/data/graphs/orders-graph-v2"}'
```

`graphite serve [OPTIONS] [GRAPH]` accepts a graph directory or a `.graphite` file.
For a positional graph, `--id` defaults to the directory's basename or the archive's
basename without `.graphite`: `graphite serve app.graphite` serves it as `app`.
Use `--id` to override the inferred name, including when the basename is not a valid
graph ID. The same positional-graph default applies to `graphite mcp`.

`graphite serve` now listens on `127.0.0.1` by default, allowing connections only
from the same host. **Migration:** earlier versions listened on all IPv4 interfaces;
remote deployments must now explicitly set `--bind-address`. For example:

```bash
graphite serve --bind-address 0.0.0.0 --id app /data/app-graph --port 8080
```

Use a specific local interface IP to limit listening to that interface, or `::1`
for IPv6 loopback. Binding to `0.0.0.0` permits connections on all IPv4 interfaces;
it does not authenticate clients. `::` listens on all IPv6 interfaces and may also
accept IPv4 connections, depending on the operating system's dual-stack settings.
The Docker image explicitly binds `0.0.0.0` inside the container; publish with
`-p 127.0.0.1:8080:8080` for host-local access. This default change applies to the
native CLI; legacy `graphite.jar serve` still listens on all interfaces.
Remote HTTP access requires external access
controls, such as a firewall restricting trusted clients or an authenticated reverse
proxy with direct access to Graphite blocked. For local MCP clients, prefer
`graphite mcp` over stdio, which opens no HTTP listener.

### What the formula installs

The native Rust CLI includes `query`, `serve` and the Go frontend for `build`.
The formula installs the JVM frontend, `graphite.jar`,
next to the CLI together with `openjdk@17`, and installs `graphite-frontend-apple`
on macOS and Linux x86_64. The JavaScript frontend is available through
`graphite frontend install js`. Use `JAVA_OPTS` or `JAVA_TOOL_OPTIONS` to configure
the JVM heap. To profile a JVM build, put `--profile` before the `--` separator,
for example `graphite build --profile -o app.graphite -- app.jar`. The shell forwards
arguments after `--` to the frontend as positional inputs. Run `graphite help build`
for shell options. For frontend options, run `graphite build --help` (JVM),
`graphite build --lang go --help` or `graphite build --lang js --help`.

When no JVM options are supplied, `graphite build` automatically sizes the JVM
frontend's maximum heap from the input's class count. It budgets 112 KiB per
class, rounded up to 2 GiB, then clamps the result to **8 GiB through the smaller
of 31 GiB and physical memory minus 8 GiB**. Container memory limits further
restrict this budget. This reserves 8 GiB outside the Java heap; it does not set
`-Xms` or preallocate the maximum heap. Current free memory does not change the
chosen range. Unknown capacity or less than 16 GiB of physical/container memory
stops automatic sizing with an explanation; configure Java options explicitly
on these systems.

APK sizing validates DEX headers and class-table bounds. Malformed or encrypted
assets do not discard counts from valid DEX entries. JAR/WAR sizing counts class
entries and, with `--include-libs`, enabled nested library archives. Directory
inputs include their JARs. Nested archive inspection uses bounded temporary-file
storage; when a library cannot be inspected, a warning and conservative archive
bound replace an unbounded extraction. Filters may reduce what is analyzed, so
library counts are conservative. Android platform classes remain outside the
estimate.

This is a conservative heuristic, not a guarantee that every input will fit or
that future system memory pressure cannot occur. Explicit JVM options remain
available to adjust it. Automatic build sizing may exceed 8 GiB; benchmark
workloads keep their explicit fixed heap limits.

The CLI checks whether the selected JVM supports this G1 configuration, using
the estimated heap (shown here for an 8 GiB input):

```text
-Xmx8g -XX:+UseG1GC -XX:+UnlockExperimentalVMOptions -XX:G1MaxNewSizePercent=30 -XX:MinHeapFreeRatio=20 -XX:GCTimeRatio=4
```

The check runs once per build command, including a two-pass fold build. A JVM
that does not confirm G1 support receives only the estimated `-Xmx` option.
Executable frontend launchers manage their own settings.

Explicit nonempty `JAVA_TOOL_OPTIONS`, `JAVA_OPTS`, `JDK_JAVA_OPTIONS` or
`_JAVA_OPTIONS` bypass automatic heap sizing and GC tuning. The CLI preserves
`JAVA_TOOL_OPTIONS` precedence over `JAVA_OPTS`; the JVM handles its own
`JDK_JAVA_OPTIONS` and `_JAVA_OPTIONS`. With either native option variable alone,
the CLI retains its legacy `-Xmx8g` fallback: a non-heap property does not shrink
the heap to JVM ergonomics, while an explicit heap setting in either variable
takes precedence in HotSpot. For example, use `JAVA_OPTS='-Xmx16g'`
when `JAVA_TOOL_OPTIONS` is unset. These settings do not tune native `query`
or `serve`. Maximum heap is separate from peak process RSS.

The matched performance evidence for this G1 configuration uses HotSpot 17 on
macOS ARM64 with Kotlin compiler 2.0.21 and Tika 2.9.2 JARs. See the
[experiment history](docs/webgraph-optimization-attempts.md) for results,
measurement boundaries and limitations; capability detection does not imply
identical performance on every JVM or workload.

```bash
graphite frontend list           # which frontends `build` will run, and where each came from
graphite frontend describe jvm   # version and accepted inputs as JSON
graphite frontend describe go    # built into the CLI
graphite frontend install jvm    # fetch the jar for this CLI's version into ~/.graphite/frontends
graphite frontend install apple  # fetch the Swift frontend for this machine, checksum verified
```

Outside Homebrew, `graphite build` first looks for the JVM frontend at
`GRAPHITE_FRONTEND_JVM` (a JAR or launcher). It then checks for `graphite.jar` next
to the binary or in a sibling `libexec/`, `graphite-frontend-jvm` on `PATH`, and
finally `~/.graphite/frontends/jvm/`.
It finds `java` through `GRAPHITE_JAVA`, `JAVA_HOME`, then `PATH`. The release also ships
`graphite.jar` on its own; `java -jar graphite.jar build|query|serve` still works.

### Inputs by language

`graphite build` checks the first input for a Swift package or Xcode project/workspace,
then probes executable files for Go build info. Other inputs default to the JVM frontend.
Override detection with `--lang jvm|apple|js|go`. Aliases include `swift`, `ios` and
`macos` for `apple`, `ts` and `es` for `js`, and `golang` for `go`.
Use `--lang apple` for an existing `--index-store` without a project and `--lang js`
for JavaScript artifacts. `--frontend <path>` selects an Apple executable or, with
`--lang jvm`, a JVM JAR or launcher.

| Language / platform | Input | Frontend | Notes |
|---|---|---|---|
| Java, Kotlin (JVM) | `.jar`, `.war`, a class directory | jvm | `--include com.example` limits the packages; build the artifact first (`./gradlew assemble`, `mvn package`) |
| Android | `.apk`, `.aar` | jvm | `--android-sdk`, or the SDK lookup below |
| Go | One compiled executable | go (built in) | Use `--lang go` for explicit diagnostics. Source directories, `.go` files and `go.mod` are unsupported. |
| JavaScript artifacts | `.js`, `.mjs`, `.cjs`, or an artifact directory | js | explicitly select `--lang js`; compile TypeScript/JSX inputs first |
| Swift package | `Package.swift`, or a directory holding one | apple | runs `swift build`, graphs every built target the manifest lists (custom `path:` included) from its index store; `--skip-build` when it is already built |
| Swift app (Xcode) | `.xcodeproj`, `.xcworkspace` | apple | runs `xcodebuild` on the project's only scheme (`--scheme` otherwise), with `--destination`, `--configuration`, `--derived-data`; or `--index-store` + `--sources` for a store Xcode already wrote |

For APK inputs, Graphite uses Android platform jars to resolve the APK's target
API level. Pass `--android-sdk` with the Android SDK root. If omitted,
Graphite searches in this order:

1. `ANDROID_HOME`, then `ANDROID_SDK_ROOT`.
2. Default SDK roots for the current OS:
   - macOS: `~/Library/Android/sdk`,
     `/opt/homebrew/share/android-commandlinetools`,
     `/usr/local/share/android-commandlinetools`
   - Linux: `~/Android/Sdk`, `~/android-sdk`, `/opt/android-sdk`,
     `/usr/local/android-sdk`, `/usr/lib/android-sdk`
   - Windows: `%USERPROFILE%\AppData\Local\Android\Sdk`
3. SDK roots inferred from `adb`, `emulator`, or `sdkmanager` on `PATH`.

#### Obfuscated release APKs

Pass the R8 or ProGuard `mapping.txt` from the **same build** as the APK.
Use the original package name for `--include`.

```bash
graphite build app-release.apk --mapping app/build/outputs/mapping/release/mapping.txt \
  --include com.example -o app-release.graphite
```

Graphite restores class, method and field names before applying `--include`,
`--exclude` and `--fold`. The CLI reruns cached `select` rules if the mapping
content changes or you omit the file. The saved graph contains the restored names, so queries
need no mapping file. Unmapped names stay as they appear in the DEX.
Method parameters and return types follow the surviving DEX prototypes.
Mapping cannot reconstruct code removed or inlined by the optimizer.

### The Apple frontend: Swift and Objective-C

Swift inputs go to the **Apple frontend**, `graphite-frontend-apple`, a Swift binary
that indexes the package with the compiler's index store, SwiftSyntax and
`swift-demangle`. It needs the Swift toolchain that builds the package (Xcode, or
swift.org's on Linux). The Homebrew formula installs it next to the CLI; elsewhere, one
command fetches it from the release:

```bash
graphite frontend install apple      # ~/.graphite/frontends/apple/<version>/, checksum verified
graphite frontend list               # available frontends, versions and locations

# Index a Swift package, or auto-select the Xcode workspace/project in an app directory
graphite build ~/src/MyApp -o myapp.graphite
graphite build ~/src/MyApp -o myapp.graphite --skip-build     # the package is already built

# Index an Xcode project or workspace: runs xcodebuild (index store on, signing off),
# reads the derived data's index store, writes the graph
graphite build ~/src/MyApp/MyApp.xcworkspace -o myapp.graphite
graphite build ~/src/MyApp/MyApp.xcworkspace -o myapp.graphite --scheme MyApp \
  --destination 'generic/platform=iOS Simulator' --configuration Release
# Or an index store Xcode already wrote, without building
graphite build --lang swift --index-store ~/Library/Developer/Xcode/DerivedData/MyApp-*/Index.noindex/DataStore \
  --sources ~/src/MyApp -o myapp.graphite

# Then as any other graph
graphite query myapp.graphite "MATCH (s:Constant)-[:DATAFLOW]->(c:CallSite) WHERE c.callee_name = 'isEnabled(_:default:)' RETURN s.value"
graphite serve --graph myapp:myapp.graphite
```

`graphite build` finds the Apple frontend through `GRAPHITE_FRONTEND_APPLE`,
`graphite-frontend-apple` next to the binary or in a sibling `libexec/`, on `PATH`, then
`~/.graphite/frontends/apple/`.

For toolchain setup, directory selection, existing DerivedData and correctness
checks on an iOS app, see [Build an iOS application graph](docs/ios-app-build.md).

The Apple frontend writes **Graph IR** as a stream of Protobuf chunks
(`ir/graphite_ir.proto`). `graphite build` passes that stream to the JVM importer
and writer, then removes the temporary IR. To import an existing stream, run
`graphite import <ir> -o <graph>`.

The Apple frontend speaks a three-command protocol (`describe`, `build --out`, `version`) and can be run on
its own, or built from source with `frontend/apple/swift.sh build -c release`.

For a project or workspace the frontend picks the scheme when there is exactly one
(shared schemes, as `xcodebuild -list` reports them) and asks for `--scheme` otherwise; it
builds with `COMPILER_INDEX_STORE_ENABLE=YES` and code signing off, into a per-project
derived data directory under the temporary directory (`--derived-data` names another,
Xcode's own included, and `--skip-build` reads it without building), and walks every
`.swift` file under the project's directory unless `--sources` says which.

What the Swift graph holds today: every type with its module (`Module.Outer.Inner`
names), supertypes and protocol conformances as `EXTENDS`/`IMPLEMENTS`, methods with
demangled signatures (`checkout(order:method:)`, parameter and return types as Swift
prints them), stored and computed properties as fields, enum cases, attributes as
annotations, and every call site with its caller and callee; literal arguments (strings,
numbers, booleans, `nil`) are `Constant` nodes flowing into the call with
`PARAMETER_PASS`, other arguments keep their position as `LocalVariable` nodes named by
their source text. When a type method and an instance method have identical
owners, names, parameter types and return types, the type method gets a `static `
prefix in the graph (for example, `static ping(_:)`). Other names stay unchanged.
Declarations exposed to Objective-C (`@objc` members, UIKit delegate
and action methods, `NSObject` subclasses' overrides) are keyed by Clang USRs that
`swift-demangle` cannot read; their declaring type comes from the USR and their parameter
and return types from the source, qualified where the name is known (`Bool` → `Swift.Bool`,
the project's own types with their module, UIKit types bare). Objective-C sources are in the
graph too: the frontend indexes every `.m`/`.mm` file and the `.h` files under the source
roots along with the Swift files, so an Objective-C class, its methods (named by selector,
`storeValue:forKey:`), its properties and instance variables, and every call it makes, to
Objective-C or, through the generated `-Swift.h`, to Swift, come from the same index store,
and Swift calls into Objective-C through a bridging header are attributed to the same
class. Their types are read from the source (the `@interface`, `@implementation` and
`@protocol` blocks, the C functions, globals and `struct` fields around them, the
accessors a property names with `getter=`/`setter=`, the instance variables `@synthesize`
creates) and spelled as Clang spells them, nullability included (`NSString * _Nonnull`,
`instancetype _Nullable`, `void (^ _Nonnull)(BOOL)`, `NSDictionary<NSString *, id> *`,
`char *const`; under `NS_ASSUME_NONNULL_BEGIN` an unannotated pointer is `_Nonnull`), the
header's declaration before the `.m`'s definition, and a call site into Objective-C
carries the same descriptor as the declaration.

For supported Swift function bodies, a bare, lexically bound formal parameter used
as a call argument has an `ASSIGN` edge from its `Parameter` node to the argument
reference, followed by `PARAMETER_PASS` to the call site. An explicit return of a
direct call has a `RETURN_VALUE` edge when both signatures establish a value result.
Assignments through local variables, field flow and complete interprocedural
propagation remain unsupported; Objective-C call sites do not yet carry expression
literals. These boundaries are detailed in the [iOS application guide](docs/ios-app-build.md#current-analysis-boundary).

Type enrichment uses a lightweight source parser, including C++ language-linkage
blocks, rather than a complete preprocessor. Indexed explicit Objective-C method
signatures can be recovered at verified source anchors when conditional bodies
prevent a whole-file parse; macro-dependent or split signatures can remain unknown.
Validation against Signal and Swift Package Manager is recorded in
[the Apple frontend validation report](docs/apple-frontend-validation.md).

Use `--resource-bundle` to inventory an explicitly selected built `.app` or `.appex`
product's supported `Info.plist` and localized `.strings` values. Unsupported values
produce partial-graph status; resource-to-code lookup edges are not inferred. See
[resource inventory and its limits](docs/ios-app-build.md#inventory-a-selected-built-applications-resources).

### Upgrading a legacy installation

An older installer may have placed `~/.graphite/bin/graphite` before Homebrew in `PATH`. In that case, installing or
upgrading the formula does not change the executable invoked by `graphite`. Move the legacy installation aside,
refresh command lookup, and rebuild saved graphs so they contain the current resource store:

```bash
type -a graphite
mv ~/.graphite ~/.graphite.legacy
hash -r
brew upgrade johnsonlee/tap/graphite
graphite --version
graphite build app.jar -o /data/app-graph --include com.example
```

### Folding gates while the graph is built

A PR that puts new code behind a feature flag or experiment changes the graph even when the
flag is off. `--fold` names call sites whose every match becomes a constant while the graph is
built, before any node exists: the branches that test the value fold, the side they rule out
is removed, and a gated block whose gate folds to `false` leaves nothing in the graph whatever
its shape (`if (gate) { ... }`, `if (!gate) return;`, `x = a && gate()`). Build base and head
with the same file and the gated code is invisible to a diff of the two graphs.

```bash
graphite build app.jar -o /data/app-graph --include com.example --fold folds.yml
```

#### The fold file

A rule is written the way a Cypher `MATCH` names a node, in the graph's own vocabulary: the
`CallSite` properties to match, the constant that must flow into each argument, and the
constant the call becomes. Where the properties and the argument constants cannot say which
calls to fold, a rule is a Cypher query instead (`select`, below). JSON and YAML carry the
same keys.

```yaml
# folds.yml
version: 1
folds:
  # Flags.isEnabled("new_checkout") is false everywhere
  - match:
      CallSite: { callee_class: com.example.Flags, callee_name: isEnabled }
    args:
      0: new_checkout
    value: false

  # Flags.isEnabled(Flag.DARK_MODE) is true, but only in the checkout package
  - match:
      CallSite: { callee_class: com.example.Flags, callee_name: isEnabled, caller_class: "com.example.checkout.*" }
    args:
      0: { EnumConstant: { enum_type: com.example.Flag, name: DARK_MODE } }
    value: true

  # Experiments.variant(<any string>, 7L) is 0; the labels pin the kinds
  - match:
      CallSite: { callee_signature: com.example.Experiments.variant(java.lang.String,long) }
    args:
      0: { StringConstant: {} }
      1: { LongConstant: { value: 7 } }
    value: { IntConstant: { value: 0 } }

  # every call of Flags.limit(), whatever its arguments
  - match:
      CallSite: { callee_class: com.example.Flags, callee_name: limit }
    value: 3
```

| Key | Meaning |
|---|---|
| `version` | `1` |
| `folds` | The rules, in order. The first rule a call matches is the one applied |
| `match` | The one label `CallSite` with the properties the call site must have. Every listed property must match; `*` in a value matches any run of characters |
| `args` | Optional. Argument index (`0` is the first) to the constant node that must flow into that argument. An index the call does not have never matches |
| `select` | Instead of `match`: a Cypher query over a graph built without rules, returning the `CallSite` nodes to fold. Every selected call folds, whoever calls the method around it; `args` (as on `match`) and `receiver_args` (the constants the call that produced the receiver must pass: `Box a = boxed(1234); if (a.isOn())` with `receiver_args: {0: 1234}`) are extra conditions, and a call they cannot be shown to hold on is reported and left alone |
| `value` | The constant the call becomes |
| `frontend` | Optional. A rule naming another frontend (`jvm`, `swift`, `js`) is skipped by the others |

`CallSite` properties are the ones queries use: `callee_class`, `callee_name`,
`callee_signature` (`pkg.Cls.name(p1,p2)`, which picks one overload), `callee_descriptor` (the
JVM descriptor, `(Ljava/lang/String;)Z`, return type included), `caller_class`, `caller_name`,
`caller_signature`, `caller_descriptor` and `ordinal`. At least one `callee_*` property is required.
As in the graph, `callee_class` is the class that declares the method: a call spelled
`Sub.isEnabled()` for a method `Base` declares is `callee_class: Base`. `ordinal` counts the
invokes of that callee in the calling method's bytecode, in statement order from `0`, every
invoke, including the boxing and unboxing calls the graph shows as dataflow rather than as
call sites, so
`{caller_signature, caller_descriptor, callee_signature, callee_descriptor, ordinal}` names one
call site, and the key a `select` query reads off a graph built without rules folds exactly
that call on the same input.

A constant node is a scalar or `{Label: {properties}}`:

| Written as | Matches |
|---|---|
| `new_checkout`, `7`, `true`, `0.5` | A constant of any label with that value; numbers compare as numbers whatever their width, so `7` matches `7L`, integers exactly (every bit of a `long`), floating-point as IEEE 754 does (`-0.0` matches `0.0`, `NaN` matches nothing) |
| `null` | `NullConstant` |
| `{StringConstant: {value: "checkout_*"}}` | A string constant; the value is a glob too |
| `{BooleanConstant: {value: true}}`, `{IntConstant: {value: 7}}`, `{LongConstant: {value: 7}}`, `{FloatConstant: {value: 1.5}}`, `{DoubleConstant: {value: 0.5}}` | A constant of exactly that kind and value |
| `{StringConstant: {}}`, `{LongConstant: {}}`, ... | Any constant of that kind |
| `{EnumConstant: {enum_type: com.example.Flag, name: DARK_MODE}}` | The enum constant, a field the enum declares as one (`ACC_ENUM`; an enum's other static fields are `FieldNode`s). As a `value`, the call becomes that constant (the method must return the enum), and `==`/`!=` against enum constants fold, as does `equals(Object)` with known operands and a nonnull enum receiver |
| `{FieldNode: {class: com.example.Flags, name: MARKER}}` | Any other static field read |

After a rule replaces a lookup, known String and primitive-wrapper `equals(Object)` comparisons
also fold. `Objects.equals(Object, Object)` and Kotlin's object `Intrinsics.areEqual` handle
known values and nulls. Runtime scope conditions remain intact; unknown values and custom
`equals` implementations remain calls.

An argument matches where it is a constant: a literal, a `static final` the compiler inlined,
or an enum constant. A key that reaches the call through a parameter, a field or a computation
is not one; the call is reported, not folded. `value` as a scalar is carried by whatever the
return type is (`false` on a `boolean`, `3` on an `int`, `long`, `float` or `double`, `null` on
any reference); as a labelled constant it must fit the return type exactly. A call whose
return type cannot carry the value is reported, not changed.

YAML 1.1 reads a bare `on`, `off`, `yes` or `no` as a boolean: quote a method or key of that name.

#### Selecting call sites with Cypher

A `match` sees one call: its properties and the constants that reach its arguments. A gate
whose key is built elsewhere (`getAbTestOption(fn)` where `fn` returns
`ABTest.of(ImmutableList.of(ABKey.of(1234)))` from a helper) is not one call's business; it
is a path through the graph, and Cypher already says it. A `select` rule is that query:

```yaml
version: 1
folds:
  # every getAbTestOption(...) call that the constant 1234 reaches, through any helpers
  - select: >
      MATCH (k:IntConstant {value: 1234})-[:DATAFLOW*1..8]->(cs:CallSite {callee_name: 'getAbTestOption'})
      RETURN cs
    value: { EnumConstant: { enum_type: com.example.ABTestOption, name: CONTROL } }
```

Strings inside the query are Cypher strings and take quotes, unlike the bare scalars of a
`match`. `graphite build` resolves it: it builds the graph without rules into a staging directory
next to the output, runs every `select` on that graph with the Rust engine, reads the stable
key of each `CallSite` row (`caller_signature`, `callee_signature`, `ordinal`), and builds
again with those call sites folded. The query must return one column of `CallSite` nodes
(`RETURN cs`); a query that returns a property, several columns or another node is refused
with the row and what it held. A rule whose query selected nothing is reported like a `match`
that matched nothing, and `--fold-strict` fails on it. The report repeats the query under
`select` and the keys under `selected`; a file with `selected` already filled in (the report's
own `folds`, or keys written by hand from `RETURN cs.caller_signature, cs.callee_signature,
cs.ordinal`) builds in one pass, on the CLI and on `graphite.jar build` alike. `graphite.jar
build` alone refuses an unresolved `select`, since it has no graph to run it on.

Keys are stable because `ordinal` ranks the call among the caller's invokes of that callee in
statement order (the graph and the fold pass count them with one function over the same body),
which moves only when a call of the same callee is added or removed earlier in the same method; a call the fold pass removes leaves a gap, the calls that survive it keep the ordinal the bytecode gave them, so a key read off a folded graph names the same call; a derived call (a lambda body reached through a function value) counts
from `-1` downwards and is never a gate: a query that returns one is refused, select the call
on the function value instead. The selection is made on the graph built without
rules and applied to the same bytecode, so it names the same calls.

#### What the build tells you

The file is validated before any bytecode is read. Every error names the file, the rule, the
key and what to write instead:

```
folds.yml: folds[0]: unknown CallSite property 'callee_clas' (did you mean 'callee_class'?); use callee_class, callee_name, callee_signature, caller_class, caller_name, caller_signature or ordinal
folds.yml: folds[1]: 'args.0': unknown constant label 'String' (did you mean 'StringConstant'?); use BooleanConstant, Constant, DoubleConstant, EnumConstant, FieldNode, FloatConstant, IntConstant, LongConstant, NullConstant or StringConstant
folds.yml: folds[2]: 'match.CallSite.callee_name' must be a string, got boolean true (YAML reads a bare on, off, yes or no as a boolean: quote it)
```

The build prints one line per rule. A rule that folded nothing gets a warning with the nearest
calls, so a wrong class, a wrong key or a gate scoped to the wrong callers is visible at once,
and the Cypher query that previews the rule on a graph built without it:

```
fold CallSite {callee_class: com.example.Flags, callee_name: isEnabled} [0: "new_checkout"] = false: 0 call(s) in 0 method(s), 0 statement(s) removed, 1 unsupported
  warning: this rule folded nothing, no call matched; the nearest are:
    com.example.Flags.isEnabled(java.lang.String) is called with argument 0 = StringConstant {value: "new-checkout"} (12 call(s))
    com.example.Flags.isEnabled(java.lang.String) is called with argument 0 = not a constant (1 call(s))
    preview on a built graph: MATCH (cs:CallSite {callee_class: "com.example.Flags", callee_name: "isEnabled"}), (a0:Constant {value: "new_checkout"})-[:DATAFLOW*1..2]->(cs) RETURN cs.caller_signature AS caller, count(cs) AS calls
Warning: no fold rule folded any call; the graph is the same as a build without --fold
```

`--fold-strict` turns a rule that matched no call into a build failure. `graph.folds.json` in
the output archive (extract it with `graphite unpack`) repeats every rule in the file's own shape and adds, per rule, the
preview query, the calls folded, the calling methods with their statement counts before and
after, the calls it matched but could not fold with the reason, and the near misses; it is
itself a fold file (`--fold graph.folds.json` reads the rules and drops the rest). Methods
no rule touches go through the frontend's default passes unchanged, so a fold changes only
the methods that call a folded method. See `docs/constant-folding.md` for what the passes do.

`--dependency-artifacts` and `--dependency-packages` (with `--include-libs`) name the library
jars and packages whose method bodies the graph holds beside the application's, without making
them application code; a nested jar the scope names is loaded even when no application package
is in it. `--dependency-reachable N` instead loads every library and reads only the classes the
application's calls reach, and the classes those reach, up to N classes; a class reached past the
budget is `NOT_EXPANDED`. Every build records what it did with each class and method as `graph.completeness`,
read back through `Graph.analysisCompleteness()` and `Graph.analysisStatus(callee)`: a callee is
`ANALYZED`, `ABSTRACT`, `NATIVE`, `INCOMPLETE`, `EXCLUDED_BY_SCOPE`, `EXTERNAL` and so on, so a proof
over the graph can tell a body with no effect from a body that was never read. See
[docs/analysis-completeness.md](docs/analysis-completeness.md).

## Kotlin API

### Build & Query

```kotlin
// Build graph from bytecode
val graph = JavaProjectLoader(LoaderConfig(
    includePackages = listOf("com.example")
)).load(Path.of("/path/to/app.jar"))

// Cypher query
val result = graph.query("""
    MATCH (c:IntConstant)-[:DATAFLOW*]->(cs:CallSiteNode)
    WHERE cs.callee_class =~ 'com.example.*'
    RETURN c.value, cs.callee_name
""")
result.rows.forEach { row ->
    println("${row["c.value"]} -> ${row["cs.callee_name"]}")
}

// Bind values without interpolating them into the query text
val selected = graph.query(
    "MATCH (c:IntConstant) WHERE c.value = \$value RETURN c",
    mapOf("value" to 42)
)

// Programmatic query DSL
val results = Graphite.from(graph).query {
    findArgumentConstants {
        method {
            declaringClass = "com.example.ab.AbClient"
            name = "getOption"
        }
        argumentIndex = 0
    }
}

// Annotations, dataflow analysis
val annotations = graph.memberAnnotations("com.example.User", "name")
val slice = DataFlowAnalysis(graph).backwardSlice(nodeId)
slice.constants()  // all constant values that reach this node
```

### Persist & Load

```kotlin
// Save to disk (WebGraph compressed format)
GraphStore.save(graph, Path.of("/data/app-graph"))

// Load — auto-adaptive based on graph size:
//   < 1M nodes → eager (all in heap, fastest queries)
//   >= 1M nodes → mmap (nodes off heap, 75% less memory)
val graph = GraphStore.load(Path.of("/data/app-graph"))

// Or force a specific strategy
val graph = GraphStore.load(dir, GraphStore.LoadMode.EAGER)   // always in-heap
val graph = GraphStore.load(dir, GraphStore.LoadMode.MAPPED)  // always mmap
```

### Access Resources

```kotlin
graph.resources.list("**/*.xml").forEach { entry ->
    println(entry.path)  // e.g., "config/application.xml"
}
```

### Query Resources With Cypher

**JVM.** The JVM frontend indexes resource files and links them to call sites.
It does not turn file contents into `ResourceValue` nodes. For example, package
`application.properties` at the root of a JAR and load it with
`ClassLoader.getResourceAsStream` and `Properties.load`. To find a subsequent
`getProperty` call linked to that file, run this query.

```cypher
MATCH (f:ResourceFile {path: "application.properties"})-[e:RESOURCE_LOOKUP]->(cs:CallSite)
RETURN f.path AS path, type(e) AS relation, cs.callee_name AS method
```

The link identifies the file. It cannot tell you which key was read or its value.

**Apple.** Pass a built `.app` or `.appex` to [`--resource-bundle`](docs/ios-app-build.md#inventory-a-selected-built-applications-resources).
The Apple frontend emits `ResourceValue` nodes for supported `Info.plist` entries
and localized `.strings` entries. For a table containing `"welcome" = "Hello";`,
the query below returns the bundle-qualified path and `Hello`.

```cypher
MATCH (r:ResourceValue {key: "welcome"})
RETURN r.path AS path, r.value AS value
```

The inventory does not infer code lookups. File and value nodes share a path.
The current schema has no `RESOURCE_CONTAINS` relationship.

The JVM frontend can link a `ResourceFile` to a `CallSite` with these relationships.

| Type | Meaning |
|------|---------|
| `RESOURCE_OPEN` | Code opens the file |
| `RESOURCE_LOAD` | A parser or bundle loads the file |
| `RESOURCE_BUNDLE_CANDIDATE` | Candidate for `ResourceBundle.getBundle(...)` |
| `RESOURCE_LOOKUP` | File associated with `getProperty`, `getString` or `getObject` |
| `RESOURCE_KEYS` | File associated with `getKeys` |

The JVM frontend indexes paths for these resources.

- `.properties`
- `.yml` / `.yaml`
- Java properties XML (`Properties.loadFromXML`)
- `.json`
- generic `.xml`
- `ListResourceBundle` / provider-backed class bundles via path-level class indexing

Generic JDK resource linking currently covers:
- `ClassLoader.getResource*`
- `Properties.load(...)`
- `Properties.loadFromXML(...)`
- `PropertyResourceBundle(...)`
- `ResourceBundle.getString/getObject/getKeys`
- `ResourceBundle.getBundle(...)` with locale-aware candidate resolution
- common `ResourceBundle.Control` cases including `FORMAT_*`, no-fallback controls, and simple custom `getFormats/getCandidateLocales` overrides

### Explore Resource APIs

`graphite serve` exposes resource-aware HTTP APIs for agents and tooling:

| Endpoint | Description |
|----------|-------------|
| `/api/graphs` | List loaded webgraphs with cached per-graph statistics and aggregate totals |
| `/api/graphs/{graphId}` | Get, load, replace, or unload a webgraph by id |
| `/api/graphs/{graphId}/...` | Query one explicit webgraph with the direct single-graph response shape |
| `/api/topology` | Get the graph-to-graph call topology derived at startup from the `--topology` rules |
| `/api/cypher` | Run one Cypher query over the union of every loaded graph |
| `/api/cypher/graphs` | Run one query over an explicit graph set, or explicitly fan out per graph |
| `/api/resources` | List indexed resources in every graph, grouped by `graphId` |
| `/api/resources/{path}` | Read every matching resource without path collisions, grouped by `graphId` |
| `/api/endpoints` | Extract framework HTTP endpoints from every graph, grouped by `graphId` |
| `/metrics` | Prometheus performance metrics when the server starts with `--metrics` |
| `/openapi.json` | Machine-readable OpenAPI document for the explore server |
| `/swagger.json` | Swagger-compatible alias of the same API document |

Graph-local node IDs are accepted only by graph-scoped routes such as
`/api/graphs/{graphId}/node/{id}` and
`/api/graphs/{graphId}/subgraph?center={id}`. The corresponding root routes do
not exist because the same local ID can identify unrelated nodes in different
graphs.

There is no default graph and no automatic graph selection. Root graph APIs
always mean all loaded graphs; `/api/graphs/{graphId}/...` always means exactly
one graph. Every root non-Cypher result is grouped by `graphId`, while every
cross-graph Cypher row includes `$metadata.graphIds` and returned graph elements include
qualified identities such as `elementId = "orders:42"`.

The legacy `/api/nodes`, `/api/call-sites`, and `/api/methods` search routes and
the MCP `methods` tool are gone (removed during 2.x). Use Cypher for
agent-driven node, call-site, and method discovery. `/openapi.json` describes
the complete supported surface.

Declared method metadata, including indexed methods without graph nodes, is
available through the virtual `Method` source:

```cypher
MATCH (method:Method)
RETURN method.signature, method.class, method.name,
       method.parameter_types, method.return_type
LIMIT 50
```

`Method` values are virtual metadata records rather than stored graph nodes.
Their stable string identity is available through `elementId(method)`;
`id(method)` returns `null` because no numeric graph-node id exists.

JVM declaration generics are available through `Method.generic_return_type`,
`Method.generic_parameter_types`, and `generic_type` on fields, parameters and
return nodes. Structured `type_info` projections preserve nested types, scoped
variables and wildcards. See [declared JVM types](docs/declared-types.md) for the
query schema, deduplicated type table and legacy-graph behavior.

Every Cypher response says whether the rows it returned are all there are. Next
to `rowCount` (the rows in the response) there is `total`, in the shape
Elasticsearch gives `hits.total`:

```json
{ "columns": ["n.callee_name"], "rows": [ … ], "rowCount": 1000,
  "total": { "value": 1001, "relation": "gte" } }
```

`relation` is `eq` when `value` is the exact number of rows the query has, and
`gte` when at least `value` rows exist and the response was cut by a `LIMIT`, the
`limit` parameter (default 1000, at most 5000), or a fan-out `perGraphLimit`. The
engine learns this by matching one row past the limit, so nothing is counted;
`LIMIT 0` therefore answers "does any row exist". On `/api/cypher/graphs` every
per-graph entry carries its own `total` as well.

In fanout mode, `truncated` is true when a probe finds another row or the global
limit leaves graphs unqueried. A graph's `total.relation` of `gte` identifies a
positive probe. If `queriedGraphCount` is below `graphCount`, some graphs were
skipped. An exact fit across all graphs returns `truncated: false`.

A global discovery query belongs on `/api/cypher`. Enumerating `/api/graphs`
and then calling `/api/graphs/{graphId}/cypher` for each entry performs
client-side fan-out and repeats HTTP and Cypher parsing overhead.

Cypher endpoints admit at most four executing queries by default and enforce a
60-second maximum request timeout. Configure these bounds with
`--max-concurrent-cypher` and `--cypher-max-timeout-ms`. Clients may request a
shorter positive `timeoutMs` in the query string or JSON body; the effective
timeout is the smaller of the client value and the server maximum. A timeout
automatically cancels and interrupts the corresponding query, returning HTTP
504 with `code` set to `cypher_query_timeout`. Concurrency rejection returns
HTTP 429 with `code` set to `cypher_concurrency_limit`.

`--cypher-work-budget` is deprecated and ignored. It remains accepted for
command-line compatibility but no longer constrains server requests. Core
library callers may still use `CypherExecutionBudget` directly.
The `=~` operator in the `graphite` binary accepts the syntax of Rust's `regex` crate:
linear-time matching, no backreferences, look-around or possessive quantifiers. A pattern
that uses such a construct fails the query with `Unsupported regex construct in pattern`
rather than matching nothing. The Kotlin engine (`graph.query(...)` and the legacy
`graphite.jar serve`) keeps Java `Pattern` syntax in full.
A query that stops for any reason other than its timeout returns HTTP 503 with `code`
set to `cypher_query_cancelled`; it is never reported as an empty HTTP 200 response. The
legacy `graphite.jar serve` additionally cancels a query when it observes a connection
close, TCP reset or socket error, and suspends Jetty's idle clock while Cypher executes;
see [docs/cypher-client-cancellation-attempts.md](docs/cypher-client-cancellation-attempts.md).

Start the server with `--metrics` to expose Prometheus output at `/metrics`.
Metrics are opt-in, so the default request path carries no instrumentation cost.
The `graphite` binary exports what a native process knows about itself: `process_*`
(CPU seconds, resident and virtual memory, threads, open and maximum file
descriptors, start time, uptime), `system_load_average_1m` and `system_cpu_count`;
`http_server_requests_seconds`, a latency histogram by HTTP method, route template,
status and outcome, plus `http_server_requests_active`; and the graphs it serves,
`graphite_graphs_loaded`, `graphite_graph_nodes`, `graphite_graph_edges` and
`graphite_graph_mapped_bytes`. Two `_info` gauges carry identity for a fleet:
`graphite_build_info{version,commit}` (the commit when the release build set it,
`unknown` otherwise) and `graphite_graph_info{graph,fingerprint}`, one per served
graph, where the fingerprint is the SHA-256 of the graph's manifest, the same for a
directory and for the `.graphite` file packed from it, so a rollout can check that
every instance serves the same build and the same graphs. Which instance a scrape
came from is the scraper's `instance` label, as usual; no series carries a host
name. Cypher metrics cover active queries, concurrency
limit, rejections and duration by fixed outcome. MCP over `POST /mcp` is covered
too: `graphite_mcp_requests_total` counts JSON-RPC requests by method
(`initialize`, `ping`, `tools/list`, `tools/call`, anything else as `other`) and
`graphite_mcp_tool_duration_seconds` is a latency histogram by `tool` (the names
`tools/list` returns) and `outcome` (`ok`, or `error` when the tool answered
`isError`), with the same buckets as the Cypher histogram. A tool call is one
`/mcp` request in `http_server_requests_seconds`; the API hop it makes inside the
process is not counted again. `graphite mcp` over stdio has no `/metrics` and
records nothing. (The legacy `graphite.jar serve`
exports JVM heap, GC and thread metrics and Jetty's request timer instead.)
Graph ids, query text, keywords, classes and methods are never used as metric
labels. HTTP URI labels are route templates and are capped at 64 distinct values;
a request that would create a 65th template is not recorded.

For label discovery, use the metadata-backed histogram shape below. Graphite
answers it from node type counts without visiting graph nodes:

```cypher
MATCH (n)
UNWIND labels(n) AS label
RETURN label, count(*) AS count
ORDER BY count DESC
LIMIT 50
```

For multi-graph startup, `--topology` accepts one Cypher file (or a directory
of `.cypher` files). The configured `--graph` entries are the catalog: Graphite
loads them once, runs the topology query over those loaded graph instances,
and aggregates the returned rows into an in-process topology graph that is
rebuilt whenever a graph is loaded, replaced or unloaded. Nothing is written
beside the service graphs. The query must return `source` and `target`; it may also return `protocol`,
`operation`, `weight`, and `evidence`. For example, a generated RPC adapter can
encode its provider in a package segment:

```cypher
MATCH (call:CallSiteNode)
WHERE call.callee_class =~ 'com\\.company\\.rpc\\..*\\.Adapter'
RETURN graphId(call) AS source,
       split(call.callee_class, '.')[3] AS target,
       'company-rpc' AS protocol,
       call.callee_name AS operation,
       call.callee_class AS evidence
```

The Explorer homepage displays this topology by default when more than one
graph is loaded. Isolated graphs remain visible, and double-clicking a graph
drills down to its class overview.

## Architecture

Graphite is split into per-language *frontends*, which turn compiled artifacts into a
graph, one Rust *backend*, which stores, serves, and queries those graphs, and one Rust
*CLI* (`graphite`) that drives both. See
[docs/architecture-frontend-backend.md](docs/architecture-frontend-backend.md).

For the proposed scope of analysis across artifacts and services, see
[Universal schema goals and non-goals](docs/universal-schema-scope.md).

```
graphite/
├── ir/                     # graphite_ir.proto: Protobuf Graph IR for Apple builds and explicit imports
├── frontend/
│   ├── native/             # Built-in Go executable frontend (Rust → FactInventory)
│   ├── web/                # JavaScript artifact frontend (graph.json → Rust importer)
│   ├── jvm/                # JVM frontend (Kotlin, Gradle projects keep their short names)
│   │   ├── core/           # Graph interface, nodes, edges, analysis
│   │   ├── ir/             # Graph IR reader (protobuf bindings + DefaultGraph builder)
│   │   ├── cypher/         # Cypher query engine (ANTLR parser + executor)
│   │   ├── sootup/         # SootUp bytecode → graph builder
│   │   ├── webgraph/       # WebGraph disk persistence (BVGraph + LAW tools)
│   │   ├── query/          # `graphite.jar`: build and import, plus legacy query/serve
│   │   └── explore/        # Legacy Kotlin Explorer server
│   └── apple/              # Swift/Objective-C frontend: compiler index store + source analysis → Graph IR
├── backend/                # Rust backend
│   ├── storage/            # mmap reader of the persisted graph, indexes, columns
│   ├── cypher/             # Cypher parser, planner, executor
│   ├── explore/            # HTTP server, UI, C4, topology
│   └── bench/              # Kotlin-vs-Rust differential harness and benchmarks
├── cli/                    # `graphite` CLI (Rust): build, import, query, serve, mcp, frontend
├── benchmark/              # Rust benchmark runner and shared JVM validation
├── tck/                    # openCypher compatibility test runner
├── Cargo.toml              # Cargo workspace: storage, cypher, explore, native, cli, benchmark, tck
└── docs/
```

### Storage Format

Graphs are persisted using the [WebGraph](https://webgraph.di.unimi.it/) ecosystem:

| Data | Format |
|------|--------|
| Adjacency | BVGraph (2-4 bits/edge) |
| Edge labels | Byte array in BVGraph order |
| Strings | FrontCodedStringList (prefix compression) |
| Node data | Compact binary with string table indices |
| Metadata | Compact binary with string table indices |

A saved graph is a directory of these files, or the same files packed into **one
`.graphite` file**: `graphite build app.jar -o app.graphite` writes the file, and
`graphite query`, `serve` and `mcp` open either form. The file is a plain uncompressed
(STORED) zip, so `unzip -l` and `jar tf` list it, with every entry page-aligned so the
server serves it from one memory map exactly as it serves a directory, and a
`META-INF/graphite.manifest` entry carrying each file's size and SHA-256; `pack` refuses a
set of files that is not a whole graph, and `verify` reports a missing required entry. Because the
central directory is written last, a truncated file does not open at all, and packing is
deterministic: the manifest's SHA-256 is the graph's fingerprint. A `.sha256` file in
`sha256sum -c` format is written next to the container, so a copy or download is checked
with standard tools; the fingerprint says what the graph is, the file digest whether these
are the bytes that were built.

`graphite build` always produces a `.graphite` archive after a successful build.
The output path gains `.graphite` unless it already has that extension:
`-o app` writes `app.graphite`, `-o app.v1` writes `app.v1.graphite`, and
`-o app.graphite` writes `app.graphite`. This applies to all build frontends;
no packing flag is needed. An existing verified archive and its sidecar are rebuilt
in place. The build uses a temporary staging directory; no `app/` output directory
is created. Ambiguous output filenames such as `.graphite` or names ending in `.`
and paths ending in a directory separator are rejected. When the suffix is appended,
build prints the archive path and warns if a directory still exists at the original
path: that directory is no longer updated. Point query, serve and MCP readers at
the new archive. To obtain a graph directory, run `graphite unpack app.graphite app/`.
Direct frontend commands and `graphite import` retain their existing output behavior.

A container moved without its sidecar can be rebuilt after its internal manifest and
entry checksums verify. If a sidecar exists, it must match. On rebuild, the CLI claims
`app.graphite.lock`, publish the new SHA-256 sidecar, then replace the container. If container publication
fails, it restores the previous sidecar. An unlocked reader can observe the old
container with the new checksum between the two renames. On Linux and macOS the
next rebuild can recover an interrupted publication if the recorded publisher
exited in this boot and PID namespace. Under an exclusive lock it verifies the
container and identifies the recorded checksum before restoring the previous
sidecar state. A live publisher, older or incomplete records, changed files, or
an unconfirmed process scope require manual inspection. In that case,
check `app.graphite.lock/owner.pid` if present and confirm all publishers have
exited. The recorded PID is a hint and may have been reused. If the container
exists, run `graphite verify app.graphite` and inspect `app.graphite.lock/previous.sha256`
to restore the matching sidecar if needed. Remove only the confirmed abandoned
Graphite lock directory, then retry.

```bash
graphite verify app.graphite              # CRC-32 per entry, SHA-256 against the manifest and app.graphite.sha256
sha256sum -c app.graphite.sha256          # the same file check without graphite
graphite info app.graphite                # entries, sizes, fingerprint, file digest as JSON
graphite pack saved-graph/ -o app.graphite
graphite unpack app.graphite saved-graph/ # for graphite.jar or the Kotlin API (default: current directory)
```

Replacing a served graph is then one atomic `rename` of a new file over the old: the
server's mapping stays bound to the old inode until the last in-flight query finishes.

#### Graph directories: manifest, producer and integrity

Every writer (the JVM saver, `graphite.jar build`/`import`, and the JSON importer) seals
a graph directory with `graph.manifest`, written last: the container manifest's
`sha256  size  name` line per file, preceded by `@producer graphite-jvm 2.x.y` (or
`graphite-rust …`) and `@storage-format 1`, and closed by `@seal <sha256>`, the SHA-256 of
every line before it. A reader that meets a later storage format refuses it by name instead
of misreading it, and a manifest that is cut short or edited, or that does not list every
file a graph needs, is refused rather than taken as the inventory of fewer files.

- **JVM directory publication.** `GraphStore.save` writes and seals a sibling staging
  directory. This keeps mapped source files intact during `save(loadMapped(dir), dir)`.
  Replacing an existing directory requires atomic directory exchange on Linux or macOS.
  If the system or filesystem lacks that operation, save to a fresh path. An interrupted
  writer leaves the old or new graph at the published name and may leave a staging
  directory beside it. Coordinate saves with readers that open multiple files, since
  separate opens can span an exchange.
- **What is detected, and when.** By default both readers check the manifest's seal and
  every listed file's size before decoding anything, so a truncated, partially copied,
  extended or replaced file fails the load with
  `corrupt graph: <file>: N bytes, but graph.manifest lists M`. Damage that keeps a file's
  size (a flipped bit) is **not** detected by default: the load succeeds, a damaged record
  that does not decode fails the query that reads it with an error naming the graph (the
  process does not abort), and one that does decode can answer wrongly. Detecting it needs
  every byte hashed: `graphite verify <dir>` does that, `GRAPHITE_VERIFY_GRAPHS=1` makes
  `query`, `serve` and `mcp` do it on load, and `graphite pack` refuses a sealed directory
  whose files no longer match. A directory without a manifest (written before it existed,
  or whose manifest was deleted) loads as before, without any of these checks.

```bash
graphite verify saved-graph/              # SHA-256 of every file against graph.manifest; prints the producer
GRAPHITE_VERIFY_GRAPHS=1 graphite serve saved-graph/
```

## Analysis Capabilities

| Capability | Description |
|-----------|-------------|
| Constant tracking | Direct, local variable, field, cross-class, enum |
| Auto-boxing | `Integer.valueOf()` transparent handling |
| Lambda / method ref | Java and Kotlin lambdas, method and callable references, `suspend` lambdas, anonymous classes, SAM conversions and D8/R8 desugared lambdas → actual target |
| Functional dispatch | Callbacks (also forwarded), return values, fields, constructor injection, captures, varargs, conditionals, interface and override boundaries; a value that more than 64 function values reach resolves to none of them |
| Controller inheritance | Endpoint discovery follows class hierarchy |
| Generic type analysis | `ApiResponse<PageData<User>>` nested structure |
| Branch reachability | Dead code via condition constant analysis |
| Annotations | Generic `memberAnnotations()` for any framework |
| Cypher queries | `graph.query("MATCH ...")` -- read-oriented Cypher subset |
| Resource access | Files inside JAR/WAR/fat JAR (nested JARs) |

## Absent facts versus unrecorded facts

The graph is a projection of the bytecode the build read: a method without outgoing
calls may call nothing, or its body may never have been read (outside the scope, never
loaded, failed to resolve). Graphs the JVM frontend builds record which, and both query
engines answer it:

```cypher
MATCH (c:CallSite {caller_class: 'com.acme.Checkout'})
RETURN c.callee_class, c.callee_name, analysisStatus(c) AS status, dispatchGap(c) AS gap
```

`analysisStatus(x)` takes a `Method` or a `CallSite` (its callee) and returns `ANALYZED`,
`ANALYZED_WITHOUT_CONTROL_FLOW`, `ABSTRACT`, `NATIVE`, `NO_BODY`, `INCOMPLETE`,
`RESOLUTION_FAILED`, `EXCLUDED_BY_SCOPE`, `NOT_EXPANDED`, `EXTERNAL` or `UNKNOWN_MEMBER`;
`dispatchGap(c)` says why a call on a function value is not fully resolved. Both are
`null` for a graph without completeness evidence, which `GET /api/capabilities` reports
per graph (`facts.completeness`), so a client never reads `null` as "complete". JVM and
JavaScript builds record this evidence; for JavaScript, a call whose callee resolves to no
body in the artifacts is `DISPATCH_UNRESOLVED` and an artifact that does not parse is on
record as `RESOLUTION_FAILED`. Swift and Objective-C builds record evidence from the
[compiler index](docs/analysis-completeness.md#the-apple-frontend).

Query a named fact family in the Graphite dialect with `facts(namespace, name, version)`.
For example, this returns the recorded analysis scope for each selected graph:

```cypher
UNWIND facts('graphite', 'analysis-scope', 1) AS g
RETURN g.graphId, g.coverage, g.records
```

`COMPLETE` means the records cover the family's declared scope, `UNKNOWN` leaves coverage
unproven, and `ABSENT` means the graph does not hold the family. See the
[fact inventory format](docs/webgraph-storage.md#the-fact-inventory-metadata-version-4)
and [shared definitions](backend/storage/schema/fact-definitions.txt).

## Query service: paging, hierarchy and capabilities

- **Paging.** `/api/cypher`, `/api/graphs/{id}/cypher` and `/api/cypher/graphs` (cross-graph
  mode) take `offset` beside `limit`. A truncated page answers
  `"total": {"relation": "gte"}` and `"nextOffset"`, the offset of the next page; the last
  page answers `"nextOffset": null`, and a query's own `LIMIT` (a literal, a parameter or
  arithmetic of them) ends the pages. A `UNION` pages over its combined, deduplicated rows, however often a
  branch repeats a row; a `UNION ALL` branch after the last `UNION` keeps every row. The exception is a branch with its own `ORDER BY`, `SKIP`, `LIMIT` or
  `WITH DISTINCT`: it is read by row count, and one that repeats its rows so often that 50,000
  of them (or 8 pages' worth) cannot complete a page fails the query rather than answer a page
  that lacks rows. A page must
  end within the first 50,000 rows of a result (`offset + limit`), since the rows before a
  page are matched to be skipped; beyond that, narrow the query (`ORDER BY` a key and
  `WHERE key > last`). Use `ORDER BY` for pages that do not depend on the engine's row order.
  The MCP `cypher` tool takes `offset` too.
- **Hierarchy.** `GET /api/graphs/{id}/hierarchy?type=T&direction=subtypes|supertypes&depth=N&limit=M&offset=K`
  (and `/api/hierarchy` for every graph, the MCP `hierarchy` tool) walks the type
  hierarchy breadth first in a fixed order and stops at the page, so every subtype of
  `java.lang.Object` is a series of pages rather than a path query that runs into the
  timeout. `known: false` says the hierarchy does not name the type. A walk runs as a Cypher
  query does, under the concurrency limit, deadline and cancellation, and examines at most
  100,000 hierarchy entries per request.
- **Capabilities.** `GET /api/capabilities` (MCP `capabilities`) names the dialects,
  paging bounds, Graphite functions and hierarchy bounds the server supports, and for
  every loaded graph its producer, storage format and which facts it recorded.

## Extension Mechanism

Graphite deliberately has no layer that encodes framework semantics (Spring, Dagger,
Android lifecycles, …) into the graph model: the model stays language- and
framework-neutral, and framework knowledge enters as data and is applied when a graph is
read. The service has two such views over what a graph persists: HTTP endpoints from mapping
annotations (`/api/graphs/{id}/endpoints`) and dependency-injection wiring
(`/api/graphs/{id}/injections`, MCP tool `injections`): the beans a build declares, each
injection point, and the beans that fill it (`unique`, `qualified`, `preferred`, `ambiguous`,
`unresolved` or `external`), for Spring, JSR-330, CDI, Guice and Dagger. What a container
means is a table of annotation names (`backend/explore/src/wiring.rs`), so a graph built
before a view existed answers it, and an annotation an extension records takes part like one
the bytecode carries. `GET /api/capabilities` lists the views.

There are three places for framework knowledge to enter:
a JVM `GraphiteExtension` adds annotations and metadata while the graph is built (below);
a frontend that emits the JSON interchange (`graphite import`) can record any nodes,
edges and `supertypes`; and queries combine that data at read time (the C4 architecture
view is inferred this way). A framework rule that needs new node kinds or new
edge semantics is a change to the model, made in the frontends and both engines.

Pluggable via `GraphiteExtension` SPI (ServiceLoader):

```kotlin
class RouterExtension : GraphiteExtension {
    override fun visit(sootClass: SootClass, context: GraphiteContext) {
        // State what the framework knows and the bytecode does not say.
        val className = sootClass.type.fullyQualifiedName
        if (className.endsWith("Routes")) {
            context.addMemberAnnotation(className, GraphiteContext.CLASS_MEMBER, "acme.Router", mapOf("prefix" to "/api"))
        }
    }
}
```

Register in `META-INF/services/io.johnsonlee.graphite.sootup.GraphiteExtension`.

`addMemberAnnotation(className, memberName, annotationFqn, values)` records the fact exactly
as an annotation the bytecode carries: it is persisted with the graph, read by
`Graph.memberAnnotations`, matched in Cypher as an `Annotation` node
(`MATCH (a:Annotation) WHERE a.name = 'acme.Router' RETURN a.class, a.member`), and seen by
every view derived from annotations, such as the endpoints view when the name is one of the
Spring mapping annotations. `annotationFqn` is the name queries match and need not be a class
that exists. An extension is called once per application class, after the class's methods and
fields; it cannot add node kinds or edges.

A member holds one annotation of a name. Recording a name the member already has, from the
bytecode or from an earlier call by any extension, throws `IllegalArgumentException` and writes
nothing; a class named before the build has read it is checked again once every class is
read, and a name its bytecode carries fails the build. To add to what an annotation says (a
route with its placeholders resolved), record the result under a name of your own on the same
member. An extension module compiles against `io.johnsonlee.graphite:sootup`, which exposes the
SootUp types of the SPI (`SootClass`, `SootMethod`).

## Kotlin Dependencies

The JVM modules are published to Maven Central under `io.johnsonlee.graphite` with
prefix-free artifact ids. The existing libraries retain the names `core`, `sootup`,
`cypher`, and `webgraph`. The IR importer uses `ir` in releases that include that module;
do not assume it is available in every older release.

```kotlin
repositories {
    mavenCentral()
}

dependencies {
    implementation("io.johnsonlee.graphite:core:2.8.0")
    implementation("io.johnsonlee.graphite:sootup:2.8.0")
    // Optional: Cypher query support (graph.query("MATCH ..."))
    implementation("io.johnsonlee.graphite:cypher:2.8.0")
    // Optional: disk persistence (WebGraph format)
    implementation("io.johnsonlee.graphite:webgraph:2.8.0")
}
```

GitHub Packages is an independent Maven distribution channel for releases published
with this workflow. It uses the same `io.johnsonlee.graphite` group, artifact names
and versions; older versions are not automatically backfilled. To consume a version
available there, add the repository below and keep the dependency coordinates above
(with your chosen version). Maven Central remains useful for transitive dependencies.

Even public GitHub Maven packages require authentication. Use a personal access token
(classic) with `read:packages`, or a GitHub Actions `GITHUB_TOKEN` with read access to
these packages. Set `GITHUB_ACTOR` to your GitHub username and `GITHUB_TOKEN` to that
token; do not commit credentials. See [GitHub's Gradle registry documentation](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-gradle-registry).

```kotlin
repositories {
    mavenCentral()
    maven {
        url = uri("https://maven.pkg.github.com/johnsonlee/graphite")
        credentials {
            username = providers.environmentVariable("GITHUB_ACTOR").orNull
            password = providers.environmentVariable("GITHUB_TOKEN").orNull
        }
        content { includeGroup("io.johnsonlee.graphite") }
    }
}
```

## MCP Integration

Choose the command by how the client connects:

| Command | How it runs | Interfaces |
|---|---|---|
| `graphite serve app.graphite` | Start a persistent HTTP server; clients connect by URL | Web UI at `/`, REST at `/api`, MCP at `/mcp` (default port 8080) |
| `graphite mcp app.graphite` | An MCP client launches it as a subprocess and exchanges messages over stdin/stdout | MCP over stdio; no HTTP listener or web UI |

Both commands load the graphs themselves. Configure a client for either stdio or
HTTP; a stdio client does not need a separate `serve` process. Both accept graph
directories and `.graphite` files, and default the positional graph's ID to its basename.

On stdio, send `notifications/cancelled` with the original `params.requestId`
to cancel an active tool call in that session. Numeric and string IDs are
distinct. The notification gets no reply. A cancelled query holds its slot
until the worker exits. Unknown and completed IDs are ignored.

The `graphite` binary is a [Model Context Protocol](https://modelcontextprotocol.io)
server: the thirteen tools the `graphite-mcp` npm package used to expose (`graphs`,
`cypher`, `node`, `outgoing`, `incoming`, `annotations`, `endpoints`, `resources`,
`resource`, `subgraph`, `overview`, `c4`, `openapi`) plus `schema`, served in-process by
the same code as the REST API. `schema` (`GET /api/schema`, `GET /api/graphs/{id}/schema`)
describes what a graph holds -- every label set with its node count and property keys,
every relationship type with its count, the most frequent `(labels)-[type]->(labels)`
patterns -- in milliseconds, so an agent reads it before writing Cypher instead of
discovering the graph with `MATCH (n) RETURN labels(n), keys(n), count(*)` probes. Those
probes are answered per type as well (see the partitioned evaluation in
`backend/cypher/src/engine/partition.rs`), but one call is cheaper than a conversation.
HTTP clients use `POST /mcp` (Streamable HTTP).

For local clients, prefer stdio. The HTTP listener defaults to `127.0.0.1`;
remote access requires an explicit `--bind-address` and external access controls.

For **Claude Code**, run this from your project directory after building a graph.
Replace `/data/app-graph.graphite` with the absolute path to your saved graph:

```bash
claude mcp add --transport stdio --scope project graphite -- \
  graphite mcp --graph app:/data/app-graph.graphite
```

This creates or updates `.mcp.json` at the project root. Open Claude Code, approve
the project server when prompted, and use `/mcp` to check its connection. See the
[Claude Code MCP documentation](https://code.claude.com/docs/en/mcp#project-scope)
for configuration scopes. The `graphite` executable must be on the client's
`PATH`; otherwise use its absolute path as the command.

For clients that accept an `mcpServers` JSON configuration, use the following
entry in the client's MCP configuration file. Repeat `--graph` to load more graphs:

```json
{
  "mcpServers": {
    "graphite": {
      "command": "graphite",
      "args": ["mcp", "--graph", "app:/data/app-graph.graphite", "--graph", "billing:/data/billing-graph.graphite"]
    }
  }
}
```

Alternatively, start `graphite serve --id app /data/app-graph.graphite` and connect Claude
Code over HTTP:

```bash
claude mcp add --transport http --scope project graphite http://localhost:8080/mcp
```

Choose either stdio or HTTP for the `graphite` entry. Other HTTP-capable clients
can connect to `http://localhost:8080/mcp` using their Streamable HTTP settings.
`/mcp` validates the `Origin` header (DNS-rebinding protection): requests without one are
accepted, loopback origins are accepted, any other origin is refused with 403 unless listed
with `graphite serve --mcp-allowed-origin https://tools.example.com` (repeatable; `*` allows
all). This check is not authentication or a restriction on client network addresses:
other hosts can send requests without `Origin`. It does not replace external network
access controls when remote access is enabled, and the REST API is not protected by
this check.

For query dialect selection, see [Cypher compatibility](#cypher-compatibility).

Migrating from `npx graphite-mcp`: the tools, their arguments and their outputs are
unchanged, and every protocol revision the npm package negotiated (`2024-11-05` through
`2025-11-25`) is still accepted; replace the `command`/`args` with `graphite mcp` and the
graphs it should open, and drop `GRAPHITE_URL`. The one argument change is that `node`,
`outgoing` and `incoming` require `graph_id` (the package advertised it as optional and
answered a 404 without it). The npm package is not published from v2.5.0 on; its last
version, 2.4.8, keeps working against 2.5.0 and later servers because it only calls the
REST routes above.

For HTTP connections, start the Explorer first; stdio opens the graph directly:

```bash
# Start Explorer
graphite serve --id app /path/to/saved-graph

# --load-mode is a compatibility label; all values use the same native file reader.
```

You can also start with no initial graph and hot-load services later (a `.graphite`
file placed in `--data` before the next start is picked up by itself):

```bash
graphite serve --data /data/graphs
curl -X PUT http://localhost:8080/api/graphs/orders \
  -H 'Content-Type: application/json' \
  -d '{"path":"orders-graph"}'
```

Graph replacement is atomic for readers. Requests that already acquired the
previous graph finish against that snapshot, requests acquired after the swap
use the replacement, and the previous graph is closed only after its last
request releases it. A replacement that fails to load leaves the current graph
unchanged.

To run one query across an explicit graph set:

```bash
curl -X POST http://localhost:8080/api/cypher/graphs \
  -H 'Content-Type: application/json' \
  -d '{"query":"MATCH (n:IntConstant) RETURN n.value","graphs":["orders","billing"],"limit":100}'
```

The default mode is `cross-graph`: patterns, joins, filters, and aggregations
operate once over the selected graph union. Every row reports all contributing
graphs in `$metadata.graphIds`. To preserve independent per-graph execution, explicitly
send `"mode":"fanout"`; only this mode accepts `perGraphLimit` and
`includeGraphRows`. In both modes, `limit` caps the total response row count.

Fanout reserves `graphId` for the source graph. If a query runs on any graph,
an explicit `graphId` output column in any branch returns HTTP 400. Use an alias
such as `AS businessId`. The same rule applies when `RETURN *` expands to include
`graphId`, even with Cypher `LIMIT 0`. An empty input such as
`UNWIND [] AS graphId RETURN *` expands to no columns and returns HTTP 200.
A request with `limit: 0` or `allGraphs: true` on an empty registry executes
no graphs and returns HTTP 200 with no rows.

The MCP tools follow the same rule: omitting `graph_id` queries all graphs;
providing `graph_id` selects exactly one graph. The exceptions are `node`,
`outgoing` and `incoming`, whose node IDs are local to a graph: they require
`graph_id`. The `cypher` tool can also use
`graphs: ["orders", "billing"]` for an explicit subset or `all_graphs: true`
with `mode: "cross-graph"` or `mode: "fanout"`.

LLMs can use tools such as openapi, graphs, cypher, resources, resource,
endpoints, c4, and annotations. Node, call-site, and method discovery goes
through the `cypher` tool.

The explore server also exposes a single C4 architecture endpoint:

```text
GET /api/architecture/c4?level=context|container|component|all
GET /api/architecture/c4?level=context|container|component|all&format=dsl
GET /api/architecture/c4?level=context|container|component|all&format=mermaid
GET /api/architecture/c4?level=context|container|component|all&format=plantuml
```

Agents can use it to retrieve code graph-derived C4 architecture views without
guessing multiple endpoints. The default response is a Structurizr workspace
JSON document. For text rendering, use `format=dsl`, `format=mermaid`, or
`format=plantuml`.

### Agent skill

[`skills/graphite`](skills/graphite/SKILL.md) is an [Agent Skill](https://code.claude.com/docs/en/skills)
that teaches an agent how to answer code questions with these tools: identify entry
points and boundaries, trace control flow, data flow and configuration, find A/B test
and feature flag touch points, and assess the blast radius of a change. It covers
JVM signature joins, dataflow boundaries and branch polarity, as well as queries
for Go binary facts. Install it with the [`skills` CLI](https://github.com/vercel-labs/skills),
which fetches it from this repository:

```bash
npx skills add johnsonlee/graphite --skill graphite -a claude-code      # this project
npx skills add johnsonlee/graphite --skill graphite -a claude-code -g   # every project
```

Omit `-a` to choose among the other supported agents. Without Node.js, copy it from a
Graphite checkout into every project, or into one project (replace `/path/to/project`):

```bash
mkdir -p ~/.claude/skills && cp -r skills/graphite ~/.claude/skills/
mkdir -p /path/to/project/.claude/skills && cp -r skills/graphite /path/to/project/.claude/skills/
```

## License

```
Copyright 2026 Johnson Lee

Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0
```
