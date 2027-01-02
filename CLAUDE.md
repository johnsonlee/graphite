# Agent guidance

- Start with the user's goal. Check assumptions against the code and revise the plan when evidence changes.
- Keep the user informed of blockers. Delegate independent checks when allowed. If delegation fails, continue directly.
- Before expensive runs, find the shortest reliable way to check the change. Cover downstream effects and report what passed, failed or remains unverified.
- Follow [CONVENTIONS.md](CONVENTIONS.md). Preserve all checks. Each JVM module must have zero missed lines in Kover. Add meaningful tests and keep exclusions unchanged.
- Obtain explicit user approval for each new version before tagging or publishing.

## Performance regression tradeoffs

Preserve correctness first, then availability and stability. Protect cancellation, work budgets and complete results. Restore both server p50 and p95 before optimizing end-to-end time or build and save speed. A faster mean cannot compensate for a slower tail.

Follow the [measurement rules](CONVENTIONS.md#verification-and-benchmarks) and [baseline procedure](CONVENTIONS.md#local-benchmark-baselines). Use real multi-graph loads throughout. Reserve single graphs for correctness checks.

- Compare each affected operation and workload separately with current main and the most recently published stable release by publication date. Record all three commits and the release tag. Report milliseconds and absolute changes before percentages. Keep failures and uncertainty visible.
- For formal query acceptance, run the 73 regression cases and six stock complex queries separately on the same 64 graphs in one fresh session. Report cold and warm results separately. Measure through readiness and full result consumption so deferred work stays visible.
- Judge recovery against the accepted pre-regression baseline. For each workload and operation, total CPU time and peak process RSS may each increase by at most 5% for latency gains. Never offset one overrun with another gain. Match heap settings across revisions, including forks. Keep JAR runs at 4 GiB and all JVM heaps at or below 8 GiB.
- The user approved one exception on 2026-10-09 for declared-type native64 loading against accepted4f. Wall time rose by 1,630.718 and 1,647.832 ms and ready CPU by 2.10 and 2.04 s. Record this as accepted overhead. All other limits still apply.

Keep verified incremental gains for further testing. Report remaining regressions and options. Only the user can change priorities or limits.
