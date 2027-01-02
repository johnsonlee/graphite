# Correctness, OOM and local performance checks

Every PR, including a documentation change, must pass `benchmark-regression-gate`.
It requires hosted correctness, complete execution and OOM checks. Changes
affecting graph construction, loading or query execution also require a
[fresh local real64 submission](../benchmark/README.md#submit-local-evidence).

## Local performance

Run the candidate, upstream main and the most recently published stable release
in the same six interleaved blocks on one controlled machine. CI checks the
submitted measurements against the pinned sources and evaluates both comparisons
independently. The paired session covers 73 regression cases with 20 pressure
requests per case at four clients and 40 isolated requests at one client
for each case with pressure p50 below 100 ms,
plus six stock complex queries with 100 pressure requests per case. The two
workloads share the same 64 graphs. Each has separate results for all 18 arms.

The [query interval rule](https://github.com/johnsonlee/graphite/blob/9273333a7502f0ab7d77052375561c53e5128b1a/.github/scripts/benchmark-multigraph-pressure.mjs#L146-L264)
uses `limit(t) = t + max(100 ms, 0.05 × t)`. For each pressure and isolated p50
and p95, first request and cold wall time, pass if the candidate maximum is
within the limit of the reference minimum. Fail if the candidate minimum exceeds
the limit of the reference maximum. Otherwise warn separately as indeterminate
without blocking. The current cold boundary `throughFirstUse.wallMs` includes
server startup. The historical oracle-stage wall clock started after startup.

If every reference pressure p50 for a regression case is below 50 ms, use isolated p95
for its tail. Pressure p95 then has only a collision bound of
`max(2 × P, P + 250 ms)`, where P is the largest reference pressure p95.
Only an overrun in all six candidate blocks fails. A partial overrun is indeterminate.

Loading and pressure wall times keep zero tolerance between ranges. CPU and peak
RSS means each have a separate 5% limit on increases. Missing, stale or
incomparable evidence fails the check. A change in isolated cases invalidates
the affected isolated metrics and the query process lifetime CPU and peak RSS
for that reference. The raw reports retain all block values and other comparable
metrics. The controller withholds the pair manifest, so export cannot proceed.

### Historical control for the timing rule

[PR #229's final A/A control](https://github.com/johnsonlee/graphite/tree/1d4a468981fd46e75c89e8a1fc3a0918838cc183/docs/pr-229-evidence/pressure-rounds/second-attempt333)
compared byte-identical executables over real64. Replay all eight pairs from
`r{1..4}-aa-{ab,ba}.report.json.xz` and all 16 balanced six-pair subsets
(three of each order). Recompute nearest-rank pressure and isolated quantiles
per arm and case, first requests, pressure wall time and time through first use.
All pairs share 73 pressure cases and 68 isolated cases, giving 357 timings.
The files lack load-only wall time.

| Rule | Failures in eight pairs | Failures per balanced six-pair subset |
| --- | ---: | ---: |
| Higher candidate mean | 127 | 124–140 |
| Positive difference in every pair | 1 | 1–7 |
| Zero-tolerance control (candidate minimum exceeds reference maximum) | 0 | 0 |
| Selected query interval and collision rules, zero tolerance for pressure wall | 0 | 0 |

The selected policy also reported 9 indeterminate timings in the eight pairs
and 4–9 per balanced subset. These 16 subsets overlap. They check for false
positives on one historical control. They do not establish sensitivity to every slowdown or qualify as
fresh PR evidence. A single outlier can make a real change indeterminate.
Retain the paired differences and assess such cases before claiming recovery.

This series covers loading and querying saved graphs. Keep separate results
for construction and other affected workloads under the
[performance rules](../AGENTS.md#performance-regression-tradeoffs).

## Hosted checks

The same GitHub runner executes the product merge-base and exact PR head. JVM frontend build/save runs through
JMH with G1, a 4 GiB heap, whole-JAR correctness/OOM cases and fresh real64 graph outputs. Each revision's Rust server then loads its
own graphs and executes the fixed multi-graph pressure plan. The fixed APK heap policy is 8 GiB;
APK is not a member of the existing four-JAR real64 corpus.

Controller policy and frontend harness come from the trusted target base tip; exact reviewed
semantic transitions allow intentional result changes without relaxing unrelated checks.

One Markdown performance report comment is created per PR and updated for subsequent commits.
It includes source SHAs, correctness/OOM results, base/head timing values, absolute and percentage
changes, sample counts and links to complete raw evidence. Missing or failed work remains visible.
Hosted timings are informational. The local gate evaluates only the submitted measurements.

See the [controller documentation](../benchmark/README.md) for commands, exact measurement
boundaries, sampling protocol, heap checks, artifacts and the comment publication model.

The previous method-level performance thresholds, repeated confirmation runs, scheduled
historical measurements and main/release Pages deployments are retired. The
[current Pages reports](../benchmark/pages/README.md) present separate experiments
that cannot satisfy the PR gate. Historical measurements and optimization records
remain in the repository. The
[previous workflow documentation](https://github.com/johnsonlee/graphite/blob/7c693e0f29ef5abf318640bdb20c31bf84d8818e/docs/benchmark-regression-gate.md)
describes those historical results; it is not the current acceptance policy.

Apple frontend construction correctness is also exercised by
[the Apple workflow](../.github/workflows/apple.yml): Swift tests, SwiftPM and Xcode
fixtures, production Graph IR import, saved-graph queries and serving. These
single-application checks provide correctness evidence; performance acceptance
still requires representative multi-graph load tests.
