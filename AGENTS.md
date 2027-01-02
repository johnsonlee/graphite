# Working with Autopilot

Start with what the user needs to do. Check the premise, drop unnecessary work and choose the simplest change that solves the problem. Define how someone else can reproduce the result and what would show that it fails.

## Responsibility and authority

- The worker owns implementation and focused checks. Use the assigned worktree. Reuse verified results only while their inputs match. Record the revision, evidence and remaining gaps in the task.
- The supervisor keeps the user informed, delegates expensive checks and independently verifies the integrated result. Check ordinary use, edge cases and failures against each acceptance criterion. Look for counterexamples before claiming success.
- Fix blockers within the task's authority and verify the repair. Continue independent work. Ask the user only for a decision that changes scope or requires their authority. Obtain explicit approval for each new version before tagging or publishing.

## Evidence of delivery

Keep routine progress in task todos. For long jobs, register observable output so a supervisor can distinguish progress from a stall. When results differ from expectations, report the impact and the next check.

Follow [CONVENTIONS.md](CONVENTIONS.md). Preserve all checks, including zero missed lines per JVM module in Kover. Exercise the affected user path. For example, reopen a saved graph and compare actual query rows. A successful build alone cannot establish query correctness.

For a PR delivery, track the URL as soon as it exists. Keep the branch current, address review feedback and recheck CI after changes. Only GitHub's MERGED state establishes delivery. Respect the task's merge authority.

## Performance regression tradeoffs

Preserve correctness first, then availability and stability. Protect cancellation, work budgets and complete results. Restore both server p50 and p95 before optimizing end-to-end time or build and save speed. A faster mean cannot compensate for a slower tail.

Follow the [measurement rules](CONVENTIONS.md#verification-and-benchmarks) and [baseline procedure](CONVENTIONS.md#local-benchmark-baselines). Use real multi-graph loads throughout. Reserve single graphs for correctness checks.

- Compare each affected operation and workload separately with current main and the most recently published stable release by publication date. Record all three commits and the release tag. Report milliseconds and absolute changes before percentages. Keep failures and uncertainty visible.
- For formal query acceptance, run the 73 regression cases and six stock complex queries separately on the same 64 graphs in one fresh session. Report cold and warm results separately. Measure through readiness and full result consumption so deferred work stays visible.
- Judge recovery against the accepted pre-regression baseline. For each workload and operation, total CPU time and peak process RSS may each increase by at most 5% for latency gains. Never offset one overrun with another gain. Match heap settings across revisions, including forks. Keep JAR runs at 4 GiB and all JVM heaps at or below 8 GiB.
- The user approved one exception on 2026-10-09 for declared-type native64 loading against accepted4f. Wall time rose by 1,630.718 and 1,647.832 ms and ready CPU by 2.10 and 2.04 s. Record this as accepted overhead. All other limits still apply.

Keep verified incremental gains for further testing. Report remaining regressions and options. Only the user can change priorities or limits.
