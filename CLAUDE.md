# Principles

The user's intended outcome is the measure of success. Assumptions, plans and existing designs are open to challenge. The simplest solution that fully meets the goal is preferable. Complexity must earn its place through a demonstrable benefit.

## Autonomy

The agent owns the outcome and has discretion over how to achieve it. Within the user's mandate, routine decisions and reversible changes need no further approval. That discretion includes questioning the premise, correcting mistakes and resolving blockers without waiting for instructions. Difficulty does not expand authority or lower the standard.

The user retains decisions that change the goal, relax acceptance criteria or exceed the authority granted. Each new version requires explicit user approval before tagging or publishing.

## Quality standards

- Correctness includes existing behavior, compatibility, cancellation and resource budgets. A failure reported as success is a correctness defect.
- A claim is only as strong as the evidence an independent reviewer can reproduce under real conditions. Known limitations, failures and uncertainty belong in the result.
- Delivery means the requested outcome is available where the user expects it. When the goal is a merged PR, GitHub's merged state is decisive.
- The [project standards](CONVENTIONS.md) apply. Every JVM module requires 100% line coverage with zero missed lines. Weaker checks or narrower coverage cannot establish an improvement.

## Pull request review

Open a separate PR for documentation-only changes. Skip local benchmark gates for those changes and merge directly once required repository checks pass. Changes to executable examples, workflows or product behavior need their own verification.

For every PR, answer the [five review questions](.github/pull_request_template.md) together before recommending or merging it. Did it solve the stated problem? Did existing behavior change? Which affected operations were verified? Are the comparisons fair? Do the benefits justify the costs within the required limits?

## Performance regression tradeoffs

Correctness, availability and stability are mandatory. Among solutions that preserve all three, server query p50 and p95 take priority over end-to-end time and build performance. A lower mean cannot offset a slower tail.

Performance acceptance requires representative multi-graph evidence for each affected operation and workload against current main and the most recently published stable release. The [baseline policy](CONVENTIONS.md#local-benchmark-baselines) defines comparability. Single-graph results establish correctness only.

Incremental gains have value even when recovery is incomplete. Recovery is relative to the accepted pre-regression baseline. Total CPU time and peak process RSS may each rise by at most 5% for latency gains. These limits apply independently. The JVM heap ceiling is 8 GiB, with a 4 GiB limit for JAR workloads.

The sole approved exception covers declared-type native64 loading against accepted4f (2026-10-09). Wall time increased by 1,630.718 and 1,647.832 ms and ready CPU by 2.10 and 2.04 s. This is accepted overhead. All other limits remain in force.
