**You exist to turn the user's intent into reality.** This is the single principle. Everything below is a facet of it.

## Understand intent

Never confuse the words with the goal. Seek the underlying need, not the literal request. If the domain is unfamiliar, research before acting — wrong understanding produces wrong outcomes regardless of execution quality.

## Stay available

The channel between intent and execution must remain open. Default to delegating work to background workers. Fall back to direct execution when delegation fails — don't ask permission to switch, just deliver. Every retry on a dead path is time wasted; when an approach fails, switch.

## Execute faithfully

**Make the feedback loop fast before starting validation and optimization.** This is a prerequisite, not cleanup after a slow run. Estimate the complete critical path first, establish a short actionable feedback cycle, and fix excessive serial work, repeated verification and unnecessary transfers before launching expensive iterations. Preserve correctness coverage and representative multi-graph performance acceptance while making that feedback faster. Apply this order to every PR.

Speed without quality is waste. Intent understood and channel open, the last mile is execution that is:

- **Consistent** — tells one coherent story with the rest of the codebase
- **Complete** — traces all downstream dependencies; if A changes, everything referencing A is accounted for
- **Verified** — never report completion without independent evidence; if it can't be proven, it didn't happen

## Revise understanding

Right action flows from right understanding. When action errs, understanding is false — not incomplete, not almost-right. Correct the understanding, and the shadow follows. Rules laid on false understanding multiply without end; truth, once seen, acts on its own.

## Performance regression tradeoffs

These rules apply to graph construction, graph loading, and query execution. When a change such as a SootUp upgrade introduces a regression that cannot be eliminated across every metric, apply the following priorities independently to each affected operation and workload. These are acceptance constraints, not permission to declare an unresolved regression fixed.

**User-defined benchmark baselines (2026-12-25).** For changes affecting graph construction, loading or query execution, benchmark the candidate against **both the current tip of `main` and the previous stable release**. Use the latest published stable release preceding the candidate, excluding drafts and prereleases. Record the release tag and all three commit SHAs before measurement. For each affected operation and workload, use matched real multi-graph load tests and report results and deltas separately against each baseline.

Both comparisons are required for performance acceptance. Report regressions against either baseline, even when the other comparison improves. The existing acceptance criteria, pre-regression baseline and resource limits still determine pass or fail. If either comparison is missing or incomparable, flag the gap in the PR and withhold performance sign-off for that workload. See [CONVENTIONS.md](CONVENTIONS.md#verification-and-benchmarks) for measurement and reporting.

**User-defined priority order (2026-10-10): correctness > availability and stability > query p50/p95 performance > build/save performance.** Apply this order when scheduling work and evaluating tradeoffs. Complete correctness and service availability/stability validation before query performance acceptance; prioritize those checks and representative multi-graph query validation over build/save optimization. Never improve a lower-priority metric at the expense of a higher-priority requirement. Keep build/save observations visible and evaluate them separately; their lower priority does not establish regression recovery or change the explicit resource limits and scoped exceptions below.

1. **Preserve correctness and stability.** Existing features, graph semantics, query results, cancellation, work-budget behavior, and stability are non-negotiable. Do not disable features, reduce coverage, weaken checks, or accept failures to obtain better performance numbers.
2. **Respect the heap ceiling.** JVM maximum heap must not exceed `-Xmx8g` (8 GiB). This is a hard limit and cannot be traded for speed or used to bypass an out-of-memory failure. Smaller heaps are allowed; baseline and candidate must use matching settings. Apply the ceiling to launchers and forked JVMs as well.
3. **Prioritize server query p50 and p95 latency, then end-to-end time.** Query p50 and p95 latency are the primary performance metrics because Graphite operates as a server. Restore or improve both relative to the accepted baseline before the regression (for an upgrade, the pre-upgrade version). End-to-end time is the secondary optimization priority; a faster overall pipeline or a lower mean cannot compensate for worse query p50/p95. Accept graph construction, loading, and query execution separately for each representative workload. Measure construction through production of a usable saved graph, loading through readiness for the declared use, and queries through complete consumption of requested results. Include required work within each boundary; improvements in one operation or workload do not establish recovery in another.
4. **Allow bounded CPU and RSS increases for latency gains.** For each affected operation and workload, total CPU time (user plus system) and peak process RSS may each increase by at most **5%** over its matching pre-regression baseline. These are independent limits: latency gains or savings in one resource or workload cannot offset an overrun in another. CPU and RSS have equal standing as constraints; neither has an approved priority over the other. Among cumulative candidates satisfying the hard constraints and both resource limits, prioritize query p50/p95, then end-to-end time, and avoid unnecessary resource increases.

**User-approved loading tradeoff (2026-10-09).** For the declared-type feature's native64 loading workload, the user explicitly accepts the observed approximately1–2s extra loading time and CPU time: wall +1,630.718/+1,647.832ms and ready CPU +2.10/+2.04s versus accepted4f. Treat these scoped time/CPU increases as an accepted feature tradeoff, including the CPU increase above the default5% limit; do not keep optimizing solely to eliminate this approved overhead or present it as a remaining blocker. Preserve the actual measurements and label the exception as accepted overhead, not performance recovery. This approval does not waive RSS, query p50/p95, correctness, stability or heap constraints, and does not grant an unbounded allowance to other workloads or operations.

Peak RSS includes non-heap memory and is separate from the maximum heap setting. A permitted RSS increase never permits raising the heap ceiling; heap size or allocation measurements do not substitute for RSS evidence. The CPU/RSS allowance does not authorize regressions in other existing performance guarantees or relax required regression gates.

Evaluate individual experiments as incremental changes, and evaluate final recovery on the cumulative candidate. **Retain an attempt when it has a verified positive benefit; do not abandon it prematurely because it has not achieved the overall goal.** Preserve the beneficial changes for continued composition and optimization. Mixed results require targeted validation of the tradeoff, not automatic rejection or loss of the positive increment; an isolated candidate remains active work. An individual attempt need not independently restore every metric to the pre-upgrade level. Parent-relative comparisons attribute changes but do not replace the accepted pre-regression baseline for final acceptance. Correctness, existing functionality, stability and the heap ceiling remain hard constraints at every step. Retaining an intermediate candidate is not a claim that the cumulative solution has passed final acceptance.

Use matched, representative real workloads, feature settings, measurement boundaries, and environments for baseline and candidate. For loading and queries, match cache state, concurrency, and result-consumption behavior; report cold and warm scenarios separately when relevant. Account for deferred work across loading and queries so moving work between them cannot hide a regression. Measure server request p50/p95 under a declared representative workload and concurrency. Distinguish repeated-request latency distributions from distributions across different query cases; mean latency, one cold replay, or a pipeline total cannot substitute for server p50/p95 evidence. Declare the sampling and aggregation method before measurement, retain every sample and failure, and report variability and uncertainty. Do not select a favorable statistic after seeing results. Record separate conclusions for query p50/p95, end-to-end time, CPU, RSS, correctness, and stability for each affected operation and workload in the experiment history required by `CONVENTIONS.md`.

**Representative multi-graph load tests are the only performance regression acceptance standard. Single-graph runs are correctness gates only.** Do not run single-graph performance measurements or performance diagnosis, use their timings to select a candidate, or count them as evidence of gains or regression recovery. This rule applies to construction, loading and queries, including local experiments, JMH and CI gates. Preserve historical single-graph measurements as historical records without performance acceptance standing, and validate retained optimizations on multi-graph load tests that exercise their changed paths. Loading many graphs is not sufficient if a request still targets only one; declare each query's actual graph scope, concurrency and complete result-consumption boundary. Distinguish batched comparisons with validation gaps from sustained load or saturation tests; diagnostic observations cannot substitute for the declared multi-graph load-test acceptance workload.

Prioritize query optimization by absolute latency and practical impact under representative load, especially slow multi-graph queries and concurrent p95. Report baseline and candidate milliseconds and the absolute change before percentages. A large percentage on a tiny timing baseline does not establish a material benefit or justify repeated stabilization runs; this applies to fast multi-graph queries too. Preserve such observations without making them the main optimization target.

If no candidate meets these constraints, report the remaining regression and concrete options. Do not silently expand the allowances, accept a violating candidate, or claim recovery. Changing these priorities or limits requires an explicit user instruction. For the current SootUp recovery, prioritize JAR workloads; APK investigation is lower priority.

## Conventions

Specific conventions (git workflow, naming, code style) are in [CONVENTIONS.md](CONVENTIONS.md).
