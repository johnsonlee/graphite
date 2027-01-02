# Correctness, OOM and benchmark reports

Every PR runs the Rust controller in [`benchmark/`](../benchmark/README.md). The required
`benchmark-regression-gate` check now enforces correctness, complete execution and OOM checks.
It does **not** reject a PR because a timing, CPU or RSS comparison becomes worse.

The same GitHub runner executes the product merge-base and exact PR head. JVM frontend build/save runs through
JMH with G1, a 4 GiB heap, whole-JAR correctness/OOM cases and fresh real64 graph outputs. Each revision's Rust server then loads its
own graphs and executes the fixed multi-graph pressure plan. The fixed APK heap policy is 8 GiB;
APK is not a member of the existing four-JAR real64 corpus.

Controller policy and frontend harness come from the trusted target base tip; exact reviewed
semantic transitions allow intentional result changes without relaxing unrelated checks.

The PR comment and job summary report correctness, completion and OOM status.
The comment identifies both commits and links to the workflow. The gate artifact contains
only the verdict and commit identities. Raw diagnostics remain available for failures.
Performance comparisons belong in controlled local runs.

See the [controller documentation](../benchmark/README.md) for commands, exact measurement
boundaries, sampling protocol, heap checks, artifacts and the comment publication model.

The previous method-level performance thresholds, repeated confirmation runs, scheduled
historical measurements and main/release Pages deployments are retired. Historical measurements
and optimization records remain in the repository. The
[previous workflow documentation](https://github.com/johnsonlee/graphite/blob/7c693e0f29ef5abf318640bdb20c31bf84d8818e/docs/benchmark-regression-gate.md)
describes those historical results; it is not the current acceptance policy.

Apple frontend construction correctness is also exercised by
[the Apple workflow](../.github/workflows/apple.yml): Swift tests, SwiftPM and Xcode
fixtures, production Graph IR import, saved-graph queries and serving. These
single-application checks provide correctness evidence; performance acceptance
still requires representative multi-graph load tests.
