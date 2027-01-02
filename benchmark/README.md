# Graphite benchmark controller

English · [简体中文](README.zh.md)

`graphite-benchmark` is a development-only Cargo workspace binary. It runs the same
base/head workload on one machine and emits one result model as JSON, Markdown and HTML.
The hosted run gates correctness, complete coverage and OOM. Its timings are informational.
Changes affecting construction, loading or queries also need [local evidence](#submit-local-evidence).
There are no CLI/environment overrides for fixture identities, heap ceilings, sample counts,
concurrency or acceptance rules; change the reviewed Rust/JMH source to change the protocol.

The [bilingual Pages reports](pages/README.md) show separate multi-graph experiments.
Those measurements cannot qualify a PR.

## Pipeline

`run` owns the complete pipeline; the workflow does not assemble phase inputs or pass source
SHAs between commands. The controller reads both committed identities before installing the
trusted harness. Its internal phases are:

1. Preparation builds the product merge-base and exact PR head with one trusted frontend harness.
   Gradle resolves the four pinned real JARs; the controller verifies their SHA256 and sizes.
   Compiler/build-tool time is preparation overhead, not graph construction performance.
2. JVM execution runs `Fixture64BuildBenchmark` through real JMH: one fork, zero warmups, one
   single-shot invocation per revision. The invocation partitions the four JARs into 16
   shards each, builds and saves 64 distinct graphs, and retains the original resource,
   semantic, persisted-index and readback assertions. It never restores a saved-graph cache.
   Separate JMH forks also build and save the complete Tika, Hive and Kotlin compiler JARs,
   preserving the historical node/edge/method/call-site counts and mapped readback assertions.
   These whole-JAR cases gate correctness and OOM only; their single-graph durations are not
   performance evidence and do not appear in the comparison table.
3. Native execution starts each revision's production Rust server with that revision's saved graphs.
   It checks identical source/shard identities, completely consumes and checks responses,
   then runs the fixed real64 pressure plan. Queries and complete results must match unless
   an exact semantic transition was approved in the trusted controller beforehand. JVM query benchmarks are not used
   as a proxy for the Rust server. A separate real64 server checks four concurrent constant
   queries, complete results, metrics counters, invalid inputs and exact recovery results on
   both revisions. Required head-revision Rust route tests check rejection, timeout caps and
   permit release deterministically. These correctness checks never contribute timing samples.
4. Reporting requires exactly one frontend and one native result for the same base/head pair.
   Missing, cancelled or failed work is not PASS. Timing rows are always `REPORT_ONLY`.

The JMH launcher and forks explicitly use G1 and 4 GiB for JAR fixtures. The Java agent checks actual
`MemoryMXBean.getHeapMemoryUsage().getMax()`, not just command-line text. The fixed APK policy is 8 GiB; the current
real64 workload consists of Android-all, Tika, Hive and Kotlin compiler **JARs**, not APKs.
APK fixture publication and APK workload integration are not part of this change.
Linux cgroup OOM counters and process exit status supplement the JVM heap checks. A host OOM
is a failed run, not evidence that the configured Java heap was exceeded. There is no retry
with a larger heap. `-XX:+ExitOnOutOfMemoryError` deliberately makes the benchmark stricter
than production's SootUp recovery handlers: an OOM that production could catch and skip still
terminates the benchmark and fails the gate. Fixing G1 makes the effective heap check
consistent across the launcher and forks.

## Running

Use three dedicated checkouts: product base, product head and trusted controller/harness.
`run` overlays the trusted JMH sources and shared whole-JAR assertions into both product
checkouts. The product implementation remains revision-specific. Source commit/tree and product content identities,
trusted harness revision and installed file hashes are recorded in `<output>/prepared/preparation.json`.
Build the CLI from the trusted checkout; run preparation in its parent so outputs never
modify that trusted tree.

Each product checkout must have its own physical `target` directory. Preparation sets
`CARGO_TARGET_DIR` to that checkout's `target`, overriding an inherited value. Existing
private target caches are allowed; shared or symlinked target roots (including aliases
through parent directories) are rejected before any preparation commands or writes.
Cargo fingerprint reuse across revisions can silently copy the baseline executable as
the candidate. Share downloaded dependencies if needed, never the target directory.
Resolved target paths are recorded as `nativeTargetDirectories` in preparation evidence.

```sh
cd /work
cargo build --release --locked --manifest-path trusted/Cargo.toml -p graphite-benchmark
/work/trusted/target/release/graphite-benchmark run \
  --base-source /work/base --head-source /work/head --harness-source /work/trusted \
  --output /work/benchmark-run

# Re-render the same retained evidence, including after an interrupted run.
/work/trusted/target/release/graphite-benchmark report --run /work/benchmark-run
```

The hosted acceptance environment is Linux with cgroup v2, JDK 17 and Rust. Diagnostic local
runs on other platforms do not provide Linux host-OOM evidence. Outputs are retained on failure;
use a fresh output directory for another run. It contains `prepared/`, `results/`, and
`report/`; `execution.json` records completion and orchestration errors. Preparation failure,
missing completion evidence or a failed suite makes the final report fail. The workflow
always re-renders retained evidence in a separate step, so a killed controller cannot
accidentally produce a passing report. No signing key, service or separate
benchmark machine is required.

## Hosted timing protocol

The current main-branch catalog contains 73 multi-graph cases. Each revision uses a fresh server,
one complete oracle pass, two warmups per case and twenty measured requests per case at four
workers. Requests are interleaved by round. Cases whose pressure p50 is below 100 ms receive
forty additional isolated requests; this is a fixed sampling rule, not a pass threshold.
Isolated and concurrent results remain separate. If only one revision qualifies for isolated
sampling, the report does not invent a paired delta.

Report each case's nearest-rank p50/p95 separately. Do not pool different query cases. Latency
ends after the complete HTTP body is read; response validation, hashing and artifact writes
are retained as client-cycle diagnostics outside that latency. Report registry-ready time and
startup through the first complete oracle pass separately so deferred initialization stays visible.
The JMH construction result includes its complete usable-save/readback boundary.

Every comparison shows base/head milliseconds, absolute difference, percentage, method and
sample count. A zero baseline has no defined percentage change. Missing or incomparable values
are `UNAVAILABLE`, never zero. Hosted-runner timings are observations affected by environment
noise; they do not establish performance regression acceptance or recovery.

### Linux stage resource receipts

The paired controller records each arm’s own 64-graph construction/save, launch to verified registry, first complete oracle pass and mixed four-worker pressure stage in the suite’s `phaseResources`. The existing wall times, correctness, heap and host-OOM checks retain their definitions. Resource rows are report-only. A failed operation or arm invalidates its numbers in the summary; raw observations and errors remain available. An unavailable metric is never zero. Whole-JAR forks remain correctness/OOM cases.

For construction, the JMH iteration hooks run inside the actual analysis and save JVM, with the existing mapped readback inside the iteration. The fork launcher moves itself to its own cgroup v2 leaf before executing Java. The wrapper executes the absolute Java selected by the JMH launcher’s own runtime, and the receipt records the fork’s Java home and version. CPU is the change in that group’s `cpu.stat` user and system counters, including short-lived descendants. Process RSS is the fork JVM’s absolute `VmHWM`, reset to its current RSS before the iteration. It excludes other processes’ RSS. The controller and outer JMH launcher stay outside the measured leaf. The separate fork-only CPU column uses the fork's Linux user and system ticks and the host's clock tick frequency. Compare fork-only values with the same column on the other arm. Only the cgroup column includes descendants and can establish total construction CPU. The saved-fact catalog, seal, inventory and producer-input assertions run after the JMH and resource windows and still fail the arm on error. Production writer checks and common mapped readback remain inside both windows.

Linux accepts `5` through the target process’s `clear_refs` to reset its HWM. For the native server the readiness sample uses CPU ticks since launch and the original HWM. First-use and pressure each start with a new reset before workers dispatch. One observer captures the end when the last expected response has been completely read, before body hashing or artifact writes. All subsequent validations still determine whether that stage succeeded. Samples include inter-request validation gaps in the existing closed-loop workload. They describe the entire mix, not per-query CPU, independent cold queries, or saturation. The separate `local-query` lifetime measurements use their original unreset process counters.

Use a delegated cgroup v2 on a stable Linux host for a complete construction report. By default the controller finds its parent from `/proc/self/cgroup` under `/sys/fs/cgroup`. `GRAPHITE_BENCHMARK_CGROUP_PARENT` can identify another delegated parent when the mount layout differs. Its common ancestor with the launcher must allow migration. For a systemd-managed run, put the controller and descendants in a service with `User=<runner>` and `Delegate=yes`; preserve the prescribed JDK, Cargo and fixture environment. The controller neither elevates privileges nor enables controllers or limits. On a runner without delegation the total fork-and-descendants CPU field stays unavailable. Both build and native receipts also record VmRSS, RssAnon, RssFile and RssShmem in bytes at the observed start and end. These snapshots describe the process at those instants. The peak remains the independently measured VmHWM. A cgroup’s charged-memory peak includes the page cache and kernel allocations and is never reported as process RSS. To verify the compiled hooks without a graph workload, run `benchmark/tests/fork_phase_smoke.sh /path/to/trusted-jmh.jar /path/to/delegated-parent /fresh/output` on Linux. It checks a short-lived child, unavailable accounting, an intentionally aborted JMH save and preservation of the launch JDK when PATH is shadowed. See the [Linux procfs](https://docs.kernel.org/filesystems/proc.html) and [cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html) specifications.

## Local baseline cache

On macOS or Linux, run the reviewed controller from the product checkout. Use an
authenticated GitHub CLI, Git with `merge-tree --write-tree`, tar and the same Rust
toolchain for every arm. The runner builds and executes code from the selected
commits. Use a controlled host and trusted revisions. Commit the changes to test
first. The runner always reads Git objects and ignores working-tree edits.

```sh
# Daily screening. Even an empty cache runs only the checked-out HEAD.
graphite-benchmark local-baseline --manifest /data/real64/graphs.tsv \
  --conditions 'runner A, AC, fixed power policy, no competing jobs'

# Fresh comparisons, also used to seed or refresh the local references.
graphite-benchmark local-baseline --manifest /data/real64/graphs.tsv \
  --conditions 'runner A, AC, fixed power policy, no competing jobs' --formal
```

Daily screening defaults to regression. **Formal query evidence requires both**
the 73 regression cases and the six original complex queries. Run `--formal`
without `--workload`. Each workload gets its own six permutations under one
lock with the same revisions, builds, runner and 64 graphs. Both use four workers,
one complete first pass and two warmups per case. Pressure uses 20 requests per
regression case and 100 per complex case. Only regression adds 40 isolated requests
when pressure p50 is below 100 ms.

To refresh a single workload's screening references, replace the previous
`--formal --workload NAME` syntax with the following diagnostic command.
It supports regression, complex, mixed and both distinct variants.

```sh
graphite-benchmark local-baseline --manifest /data/real64/graphs.tsv \
  --conditions 'runner A, AC, fixed power policy, no competing jobs' \
  --diagnostic --workload complex
```

Keep both run directories beside the final `*-query-pair.json` file.
Run `graphite-benchmark verify-query-pair /path/to/run-ID-query-pair.json`
to check the sealed pair offline. The manifest is written only after both
collections pass the completeness, comparability and resource checks.
If both collections finish but the pair check rejects them, open the two
`report.json` paths printed by the controller. In each, inspect
`comparisons.main.metrics` and `comparisons.stable.metrics`. Rows marked
`comparable: false` carry the block values and reason without a delta.
No pair manifest means no formal export or CI receipt.

Formal local query acceptance requires evidence from both workloads,
increasing the total from 18 to 36 runs.
A formal component needs its pair manifest. Single-workload three-way diagnostics
set `formal=false` and `diagnostic=true` in the plan and report. They refresh
screening references without making the candidate eligible for promotion.
Daily screening sets both flags to false.
Neither the manifest nor command success grants performance acceptance.
Review latency, host conditions and all other gates independently.

Use an unchanged corpus with its original provenance. Keep the conditions
description accurate. Host and toolchain checks cannot rule out competing work,
power changes or a sleep during the series. Keep such evidence separate.

The command pins upstream main and the stable release with the latest GitHub
`publishedAt` timestamp at the start of the run. Exclude drafts and prereleases.
Publication order includes maintenance releases from older branches regardless of
version number or ancestry. The runner uses main's locked release `local-query` harness
in measure mode on fresh servers. All products build from archived trees with
private target directories, the host target and default features. Verified executable
bytes may be reused. In formal mode a divergent HEAD gets a temporary merge with
main without changing the checkout. The six blocks are MSH, HSM, SHM, MHS, HMS,
SMH (M = main, S = stable, H = candidate). They balance all orderings. No stored
measurement enters these comparisons. Any incomplete arm, differing full typed
response or changed fixture stops the series. Keep unsupported comparisons
separate under the [compatibility rule](../CONVENTIONS.md#local-benchmark-baselines).
For example, use v3 for v2.19.0 and test v4 separately against main.

The command prints the report path under
`$(git rev-parse --git-common-dir)/graphite-local-baselines-v1/runs/`. Keep the
whole directory. It contains the pinned sources, predeclared plan, raw requests,
readiness and resource records, and partial results on failure. Read
`comparisons.main` and `comparisons.stable` in `report.json` separately. Deltas
subtract the reference from HEAD. Each case uses nearest-rank p50 and p95 within
each arm, then equally weighted block means, paired differences and their range.
The range describes observed variation. Individual first-use times are separate
from warm requests. Report pressure CPU, launch and query process peaks separately.
For each reference independently, keep all six block values. A regression
case receives 40 isolated requests only when its pressure p50 is below 100 ms.
If isolation differs across arms, report the affected isolated percentiles and
query-process lifetime CPU and RSS as incomparable, with missing values shown
as null. Preserve the other comparisons, including pressure and load-only metrics.
Never select a subset of blocks. The retained reports allow diagnosis even when
the controller refuses to seal the formal pair.

The report keeps the original pins and records the refs observed at completion
in `observedRefs`. A moved ref leaves the pinned results intact. Review their
freshness before relying on them. Daily results are unpaired. Check
`pins.mergeBase` and `comparisons.main.behindMain` before attributing changes to a
branch. When HEAD lacks upstream commits, its delta includes those differences.

Reuse requires matching revisions, verified binaries,
controller, toolchain, host, conditions, workload, protocol and sealed input files.
A miss stays visible. A typed response mismatch fails the run. On the first matching
daily run after a merge, the runner automatically checks GitHub's merged PR, exact
head and successful hosted benchmark gate, first parent, tested tree and build.
Only complete formal evidence within the separate CPU and peak RSS limits can
supply the new main reference. The runner rechecks pins and atomically replaces
the local index under a lock. Stable stays tied to its published tag. Without
proof, collect a fresh formal series. No webhook or manual promotion is needed.

These commands cover loading and saved-graph queries. They cannot grant performance
sign-off or replace correctness, stability, construction, live replacement,
pre-regression controls or hosted CI. Exit success denotes completed collection.
See [the acceptance rules](../AGENTS.md#performance-regression-tradeoffs).

## Submit local evidence

Hosted checks always run. CI examines the full diff against the target tip,
including deleted paths. Only recognized documentation and benchmark tooling
changes are exempt from local product measurements. Unknown paths require
evidence. Missing or stale ancestry blocks the check.

For product changes run a fresh [formal pair](#local-baseline-cache) with
`--formal` and no workload override. Retain both directories and the final manifest.
Use a full clone at the tested head with upstream main and the stable tag available,
Python 3.10+, an authenticated GitHub CLI and the trusted `graphite-benchmark` on PATH.
Replace `origin` with the remote hosting the PR source branch.

```sh
pair=/path/to/run-ID-query-pair.json
out=$(mktemp -d)
evidence="$out/real64.json.gz"
python3 .github/scripts/benchmark/local_export.py "$pair" "$evidence"
python3 .github/scripts/benchmark/local_gate.py "$evidence" --output "$out/comparisons.json"
# Review the export for public sharing before uploading.
bash .github/scripts/benchmark/submit-local.sh "$evidence" origin
```

The export retains request timings and resource measurements, hashes host and
runner conditions, and omits local paths and response bodies. Publish only public
data. CI checks the submitted evidence and recomputes comparisons. It cannot
independently verify who ran the test or the conditions on the machine.

Submit before pushing the PR branch. The script publishes only `real64.json.gz` in
a separate commit on `benchmark-evidence/<full-PR-head-SHA>` in the source repository.
Updates to that evidence branch fast-forward it. The measured commit stays unchanged.
Link the evidence and both comparisons in the PR. For a late submission on the
same head, rerun failed jobs. A change to
HEAD, upstream main or the selected release requires a fresh series.

`benchmark-local-evidence` checks all 36 runs against main and stable separately.
The six stock complex queries each use 100 four-client pressure requests per arm
and no isolated stage. Report these results separately from regression.
For each of the 73 cases, calculate nearest-rank p50 and p95 within each block
from 20 four-client pressure requests and, when eligible, 40 single-client
isolated requests separately. `comparisons.json` retains equal-weight means, paired differences
and the observed ranges.

The following CI interval labels are separate from the 100 ms sampling cutoff.
The receipt sets `performanceAcceptance` to false. Review individual block
values, paired differences and ranges even when no interval fails. An increase
in the mean alone cannot establish a regression. An indeterminate interval
cannot establish recovery.

For query latency, let `limit(t) = t + max(100 ms, 0.05 × t)`. Compare the six
candidate values H with the six reference values B. Apply this rule to each
pressure and isolated percentile, each case's first request and
`throughFirstUse.wallMs` (server launch through validation of the final first-use response).

| Verdict | Condition | CI action |
| --- | --- | --- |
| PASS | `max(H) ≤ limit(min(B))` | Within tolerance |
| FAIL | `min(H) > limit(max(B))` | Block the PR |
| INDETERMINATE | Otherwise | Warn separately without blocking or claiming improvement |

- When all six reference pressure p50s for a regression case are below 50 ms, use isolated
  p95 for its tail. Check pressure p95 only for collisions with slower requests.
  With `P` the largest reference pressure p95, the bound is `max(2 × P, P + 250 ms)`.
  The check fails if all six candidate values exceed the bound, warns if only
  some exceed it and passes if none do. This classification leaves sampling unchanged.
- Loading and pressure wall times retain zero tolerance. A candidate minimum
  above the reference maximum fails. Identical series or `max(H) ≤ min(B)`
  pass. Other results are indeterminate.
- Each user-plus-system CPU and peak RSS mean may increase by at most 5%.
  Overlap, latency gains and other resource savings cannot offset an overrun.
- Missing, failed, stale or incomparable evidence blocks the gate. This includes
  mismatched isolated workloads. Daily cache results cannot qualify.

Keep separate evidence for construction and any other affected workloads.

## Local saved-graph query diagnostics

See the [query path matrix](query-paths/README.md) for per-case dispatch evidence and
the separate `--workload mixed` real64 pilot combining fanout, traversal and skew
with five control queries. Regenerate it when changing a catalog or physical path.

`local-query` is a separate development command for an existing trusted real64
manifest. It does not rebuild frontend graphs or change `run`, the required
73-case gate, or its policy. Start with `--mode smoke`: it executes one complete
first-use request per case at four workers and stops, with no warmup or pressure.
Failures stop the stage, retain every issued request/partial body, and leave
unissued work explicitly incomplete; they never become passing timing samples.

```sh
graphite-benchmark local-query --base /work/base/graphite \
  --manifest /work/graphs/graphs.tsv --output /work/discovery --mode smoke
graphite-benchmark local-query --base /work/base/graphite \
  --candidate /work/candidate/graphite --manifest /work/graphs/graphs.tsv \
  --output /work/paired-pilot --mode pilot --order ab
```

The default `--workload complex` uses the six fixed entries in
`complex_aggregation_queries.json`. Pilot has two warmups and twenty pressure
requests per case; measure has two warmups and one hundred pressure requests.
Both include the first-use pass. `--order ba` reverses the two fresh processes;
repeat into a new output directory to retain independent pairs. There is no
arbitrary query/sample-count override. `--workload regression` reuses the unchanged
73-case catalog, with twenty pressure samples in both pilot and measure modes
and forty isolated samples at concurrency one when pressure p50 is below 100 ms.
This local regression command is not the complete trusted CI pipeline: frontend,
capacity/recovery and dedicated scope probes remain in `run` and ordinary tests.
The local command fixes server timeout at 60 seconds and client timeout at
70 seconds, independently of the existing CI timeout. Every request targets all
64 registered graphs and consumes the complete response. Workers validate and
write artifacts before taking the next task; this is not a saturation test.

`--workload complex-wide-distinct` (`Workload::ComplexWideDistinct`) is a separate
fixed six-case workload. Five cases are unchanged; co-use becomes
`bi-dependency-co-use-wide-distinct`, replacing only
`count(DISTINCT graph) AS graphs` with `count(DISTINCT caller) AS callers`.
This exercises a wider distinct-value dictionary on the same real64 inputs;
it does **not** measure 65 or 130 physical graphs. Retain a complete response with
`callers > 64` (and, to prove sparse storage with at most64 provenance values, `> 576`), or an independent untimed dictionary
cardinality check, as evidence that the changed path was exercised. A workload
name alone does not prove dictionary width. Modes, sample counts, four workers,
and fixed 60/70-second timeouts are the same as `complex`. Do not combine samples
or compare latencies across the two workloads. Preserve a failed baseline and
mark its percentiles/resources unavailable for paired comparison; a completed
candidate-only run does not create a baseline.

`--workload complex-dense-distinct` keeps the same six cases and real64 scope.
Only co-use adds `WITH graph + ':' + toString(size(caller) % 4) AS graph, caller, targets`
after collecting targets. This derives four caller-length buckets per physical graph;
it does not create graphs or change pair multiplicity. The distinct dictionary has
at most 256 values, while provenance still has at most 64 graph IDs. First-use
must return a complete validated response with a `graphs` count in 65..=256;
otherwise the arm fails before pressure. `denseTierEvidence` retains the returned
row count and maximum distinct count. Together with the query's upper bound this
proves a 1..=3 high-word stride, selecting Dense rather than inline64 or Sparse
in the reviewed candidate. The baseline need not implement that representation.

The predeclared Dense follow-up is a candidate-only smoke for query/tier correctness,
then **one AB pilot pair, twenty requests per case**, frozen316 baseline versus
318 candidate. Reuse the existing manifest and frozen binaries; do not compile
alongside measurement. Keep all six cases, four workers, complete HTTP bodies,
first-use/warmup separation, failures, per-case nearest-rank P50/P95 (P95 rank19),
pressure CPU and query-process lifetime peak RSS. This is diagnostic tier evidence,
not formal performance acceptance; no repeats or hundred-sample confirmation are
planned unless a failure justifies new work. Compare only matching Dense workloads.
The fixed64 provenance domain does not validate the separate high-provenance fix,
and this run does not demonstrate deployments with more than64 physical graphs.

Input manifest/source provenance checks are shared with `run`. All saved files
are hashed once before execution, paths/sizes/modification times are checked
after each arm, and binary/catalog hashes are retained. The same saved inputs
serve both binaries; a storage-format-changing candidate requires a different
reviewed protocol. Hashing warms filesystem caches: first-use means a fresh
server's first query sequence, **not disk-cold inputs or independent cold requests**.
Use a release-built controller for measurements and avoid concurrent compilation.

On macOS, `proc_pid_rusage` supplies server user/system CPU and instantaneous RSS;
Linux uses `/proc`. Darwin CPU raw Mach ticks are converted to seconds with
`mach_timebase_info`; raw ticks and the conversion ratio are retained. `wait4` supplies exact child lifetime CPU and kernel peak RSS
(Darwin bytes, Linux KiB converted to bytes). Pilot/measure run a separate
load-only server to obtain a loading-only kernel peak. The query process's peak
includes its own loading, first use, warmup and pressure (and regression isolated
samples); it is **not** a resettable pressure-window peak. Never subtract the
loading peak from this lifetime peak. Pressure CPU is the difference of server
CPU snapshots around the complete mixed stage; client/controller CPU is excluded.
Resources cover the fixed mix, not individual queries. Failure before a snapshot
leaves it unavailable, not zero.

`report.json` always has `performanceAcceptance: false`. Complete repeated typed
responses and matched arm oracles establish comparability, not an independent
semantic oracle or production representativeness. The command records per-case
nearest-rank p50/p95 and every failure; it cannot approve the CPU/RSS 5% bounds,
correctness/stability or production P95 recovery by itself. Smoke's one first-use
observation is not a percentile distribution. No synthetic or single-graph
performance execution is supported.

## GitHub integration

`benchmark.yml` builds/tests the controller from the PR target branch's recorded base tip,
including its Cargo manifests/lockfile, query catalog, fixture hashes and frontend harness.
The product comparison uses `git merge-base(targetBaseTip, head)` versus exact head, so unrelated
changes landed on main do not masquerade as regressions in an unrebased PR. These are distinct
identities: the publisher independently obtains merge-base through GitHub's compare API and
uses the target base tip only to discard stale runs.

PR #179 has one bounded bootstrap exception because its target base predates this controller:
while the target has no controller, the workflow accepts only this repository and PR number,
and requires the recorded original base to be an ancestor of the current target tip. It uses
a literal reviewed snapshot SHA, never the moving PR head. A descendant main commit does not
by itself require re-pinning; if the target contains the controller, that target version takes
precedence. The frozen snapshot must still compile against both product revisions. If an API
change makes it incompatible, a replacement snapshot needs independent review, compatibility
validation and an explicit pin update. The ancestry check does not supply compatibility.

After migration, normal PRs use their target base's controller. Harness changes are tested by
ordinary Rust/JVM CI on the candidate and take effect in the required comparison after landing
on the base. This prevents a feature PR from changing its own benchmark policy through
`benchmark/` or frontend harness edits. Workflow changes remain subject to owner review. It is
not a sandbox against hostile build scripts and does not claim cryptographic proof of execution.

The required check `benchmark-regression-gate` combines the hosted paired pipeline
and the [local evidence check](#submit-local-evidence).
Existing JVM unit tests and native tests/differential checks remain in
`build.yml` and `rust.yml`.

`benchmark-comment.yml` runs `.github/scripts/benchmark/comment.ts` with the pinned Bun
runtime from the trusted default-branch workflow. CI helpers are organized by responsibility
under [`.github/scripts/`](../.github/scripts/README.md); benchmark execution remains in Rust.
It reads artifacts as data and updates one bot comment identified by a hidden marker. It checks
the current PR head/base and run/attempt identity before updating, so a superseded run cannot
replace the latest report. No PR checkout is executed with its write token. The PR comment uses
`summary.md`; `report.md`, `report.json`, `report.html`, raw requests and logs remain artifacts.

The old scheduled, main-branch and release-tag performance workflows and their comparator
scripts are retired. Historical measurements in `backend/bench/` and optimization logs remain
unchanged. Their original scripts are available from Git history. Local attestation
and private fixture distribution are deferred.

Shared JVM validation lives in `benchmark/jvm/`: `src/main/kotlin` contains the
whole-corpus assertions reused by frontend JUnit and JMH, and `src/main/java`
contains the forked JVM heap guard and the CLI default-configuration check. Both
read effective JVM configuration in process through MXBeans. The CLI check is attached to
a temporary frontend JAR via `Launcher-Agent-Class`, preserving its real main method and
the clean-environment default path; no generated Java wrapper or observer script is needed. `jmh-validation.init.gradle` wires the trusted
shared Kotlin source into the product revision being measured, including older
revisions. Frontend JMH adapters remain with the frontend implementation. These
validation sources are excluded from the application JAR.

## Harness API compatibility

The trusted Kotlin JMH adapters and shared assertions compile directly against each product
revision's APIs, including `GraphStore`. The overlay is source code, not a stable binary adapter
or an automatic API migration. A constructor, method, package or signature change can therefore
fail preparation before any graph is measured. Updating only the feature branch's harness
cannot fix the required comparison, because that harness is replaced by the target-tip version.

Stage such changes compatibly: first land the necessary product compatibility API while keeping
the interface used by the current trusted harness. Then migrate the harness on the target branch
and verify it compiles against both comparison revisions. Update the feature branch to that
compatible base before removing the old API; remove it only after the trusted harness no longer
uses it. This can require separate preparatory PRs and additional builds. Count or response
approvals do not authorize a compilation failure or adapt an incompatible harness.

## Intentional semantic changes

Default behavior is exact query and complete typed-response equality, including ordering,
duplicates, missing versus null fields and provenance. An intended node-count, schema or query
fix needs the following reviewed sequence:

1. Finish the feature changes, including their ordinary correctness-test expectations. Run the
   comparison to retain full bodies and `semantic-transitions.json`, and independently verify
   the new behavior. Record both product content identities, case IDs and both query/response
   SHA-256 values. A failed run may lack complete query evidence; independently establish and
   review changed whole-JAR counts before collecting any missing query evidence.
2. Land literal directed expectations with a rationale in `src/transitions.rs` on the trusted
   target branch first. For whole-JAR shape changes, add exact `(productIdentity, corpus)`
   count expectations in `LargeCorpusBaselines` in the trusted shared Kotlin harness. Keep the
   target branch's default counts valid for its unchanged product. Fixture hashes, class counts
   and readback/semantic assertions remain mandatory.
3. Update the feature branch to the latest target, as required by strict branch protection,
   resolve policy-file conflicts without losing either the approved entries or the feature's
   ordinary test expectations, and rerun the comparison. A merge/rebase that changes only the
   two excluded policy files preserves the product identities. Any other changed tree contents
   require fresh identities and independently reviewed expectations for affected differences.

Whole-JAR JUnit tests need separate attention. `:webgraph:largeCorpusTest`, also required by
Gradle `check`, reads the default `LargeCorpusBaselines.tika`, `hive` and `kotlinCompiler` values
directly. It does not apply the identity-keyed approval table; this is the same baseline behavior
as `productIdentity = null`. A feature that changes those counts must update its default
expectations as well as obtain trusted benchmark approval. These defaults and the approval
entries live in the same `LargeCorpusValidation.kt`, so merging the policy PR may conflict.
Keep the reviewed new defaults on the feature branch and the literal approved entries. The
required benchmark still installs the trusted target copy, so changing the feature copy alone
cannot approve it. Once new defaults land on the target, comparisons that still use an older
product base need exact approvals for that older base's counts where they differ.

This workflow costs a separate policy review, independent evidence collection, branch updates
and another full build/save/load/query run. Later edits outside the excluded files, including
documentation-only edits, can require repeating identity-specific approval. Finalize such edits
before collecting approval evidence where possible; do not resolve the extra work by weakening
counts, skipping cases or treating a failed build as an approved transition.

`prepare` computes product identities from committed Git objects before any overlay, using
SHA-256 over the domain `graphite-product-identity-v2\0` and sorted, NUL-terminated `git ls-tree`
records (path, file mode, object type and object ID). Exactly two policy-bearing paths are
excluded: `benchmark/src/transitions.rs` and
`benchmark/jvm/src/main/kotlin/io/johnsonlee/graphite/webgraph/LargeCorpusValidation.kt`.
For the required paired benchmark, these are supplied by the trusted controller/harness,
never the candidate product; the required JAR verifier also prevents the shared Kotlin assertions from entering the
application JAR. Their full Git identities and installed hashes remain in preparation evidence.
This is an all-tree identity, not a production-source-only hash: product source, build/lockfiles,
fixture identities, query catalog, READMEs, other documentation, workflows and every other
tracked path remain bound, including paths, modes and object IDs. Changing any of them changes
the identity even when application behavior is unchanged. Keeping approval-only changes within
the two excluded files avoids self-reference. Changes to default counts in the excluded Kotlin
file also leave this identity unchanged, but still require review and ordinary JUnit validation;
the exclusion is not permission to change expectations silently. After merging unrelated target
changes into the feature, recompute both identities and refresh any approval whose key changed.

Product identity v2 uses the relocated policy path above. Historical v1 reports
retain their original identities and must not be reinterpreted as v2 identities.
The old frontend policy path is now bound like every other non-policy file.

Both approved tables start empty. No wildcard, CLI/environment override or candidate-owned
expectation file can authorize a difference. Additional changed cases or changed expected
queries/results fail. Approved semantic changes can pass correctness, but differing queries
or responses make native timing deltas `UNAVAILABLE`; raw values and reasons remain visible.
Full base/head commit and tree identities are retained separately for provenance.

## Cancellation and work-budget correctness

The production Rust server enforces concurrency and deadlines; its deprecated work-budget
option is ignored, and client disconnect is not wired to Cypher cancellation. The native
network probes check concurrent successful queries, invalid inputs and recovery on both revisions.
They do not depend on a Cartesian query being slow enough to hold permits or hit a deadline.
Required head-revision `graphite-explore` route tests use test-only execution barriers and expired
cancellation tokens to check four occupied permits, fifth-request rejection, the timeout cap,
four timeout responses, permit release and successful recovery. These deterministic tests are
head correctness coverage, not evidence that both measured revisions exercised rejection or
timeouts over the network. Neither layer claims native work-budget or disconnect cancellation.
The existing JVM contracts remain covered by the required `build.yml` unit-test job:

- `CypherClientCancellationTest`: real TCP disconnect stops work and restores capacity.
- `CypherCancellationContractTest` and `CypherQueryGuardTest`: cancellation during execution
  and serialization, rejection under load, permit release and continuation ownership.
- `MappedCypherBudgetTest`: persisted mapped-graph scans and index work exhaust the budget.
- `ExploreCommandTest`: the real HTTP route returns `429/cypher_work_budget_exceeded`, then
  accepts a recovery request.

The deleted `cypher-capacity` JMH job was advisory. These behavioral tests stay required;
there is no JVM query timing substitute for the Rust multi-graph report.

## Complex aggregation

[Stock complex](complex-aggregation-workload.md) is required alongside regression
for [formal local query evidence](#local-baseline-cache). Its six analytical cases
run on all 64 graphs. The hosted catalog stays at 73 cases. The two-graph smoke
checks semantics only.
