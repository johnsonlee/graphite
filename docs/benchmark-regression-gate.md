# Correctness, OOM and local performance checks

Every PR, including a documentation change, must pass `benchmark-regression-gate`.
It requires hosted correctness, complete execution and OOM checks plus a
[fresh local real64 submission](../benchmark/README.md#submit-local-evidence).

## Local performance

Run the candidate, upstream main and the most recently published stable release
in the same six interleaved blocks on one controlled machine. CI checks the
submitted measurements against the pinned sources and evaluates both comparisons
independently. Each metric uses equal block weights. Per-case p50 and p95,
first-use times and wall times cannot increase. CPU and peak RSS each have a
5% limit on increases. Missing, stale or incomparable evidence fails the check.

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
