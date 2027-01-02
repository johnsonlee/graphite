# Conventions

## Public API Design

- Use an interface-first design for every public Graphite API. Define the caller-facing contract
  before choosing an implementation. Prefer interfaces in JVM APIs and traits in Rust APIs wherever
  callers need a behavioral contract.
- Apply this rule to services, extension points, callbacks, and result types. Accept and return the
  public contract in API signatures, and keep implementation types out of the public API.
- If a public API exposes a concrete type, explain in review why that type itself belongs in the
  public contract.
- Keep `io.johnsonlee.graphite.sootup` for types coupled to SootUp models or adapter behavior.
  Put frontend-independent contracts in core and place general bytecode, archive, and analysis
  utilities in packages matching their responsibilities.

## Unit Tests

- New or changed unit tests must verify the behavior that matters, not only that code executes.
- Parser and adapter tests must assert the concrete AST shape: operator names, variable bindings, arguments, literals, and nested expressions.
- Execution tests must assert meaningful result values, not only row counts, when the result content is part of the behavior.
- After tightening or fixing one unit test, review adjacent tests added in the same change for the same assertion quality issue.

## Verification and Benchmarks

- Synthetic graphs may be used only for correctness checks, planner/path coverage, deterministic
  source-access assertions, and other non-performance verification. They must not be used to
  establish or gate latency, throughput, CPU, memory, allocation, scalability, or speedup claims.
- Performance benchmarks and performance regression gates must use real persisted graph datasets
  representative of the production workload. If the required real graphs are unavailable, report
  the performance evidence as unavailable; never substitute synthetic measurements.
- **Multi-graph load tests are the only performance regression acceptance standard. Single-graph
  runs are correctness gates only.** Do not run or require single-graph performance measurements,
  including JMH, for diagnosis, candidate selection or regression acceptance. Every measured query
  must actually target multiple graphs; loading multiple graphs alone does not qualify.
- After fixing or tightening unit tests for a performance-sensitive path, rerun the relevant module tests and lint gate.
- Every PR must pass `benchmark-regression-gate` for hosted correctness, complete execution and OOM checks. Changes affecting graph construction, loading or query execution also need [fresh local real64 evidence](benchmark/README.md#submit-local-evidence) against both baselines.
- Hosted CI reports correctness, completion and OOM status only. Performance evidence comes from controlled local runs.
- Use the Rust controller in `benchmark/`: frontend build/save runs on its native technology stack (JMH for JVM), and production Rust servers run the real64 load/query workload.
- The hosted `benchmark-base-head` job compares the product merge base and exact PR head. Documentation-only PRs still run this check.
- For affected changes, follow the [local baseline procedure](#local-benchmark-baselines) on a controlled runner. In addition to the paired real64 series, make the [two performance comparisons](AGENTS.md#performance-regression-tradeoffs) for every other affected workload or operation, including construction.
- Within each series, run all revisions on the same runner with matching source fixtures and fixed settings. JAR workloads use 4 GiB maximum heap; APK workloads use 8 GiB. Never retry an OOM with a larger heap.
- Build the benchmark controller and shared frontend validation harness from the trusted target base tip. Intentional semantic changes need exact reviewed expectations landed there before the feature run.
- Whole Tika, Hive and Kotlin compiler JARs must complete JMH build/save/readback under 4 GiB in addition to the 64-shard workload; single-graph durations are correctness diagnostics only.
- Keep one benchmark report comment per PR and update it for new commits. Include exact source revisions, correctness/OOM outcomes, base/head values, absolute changes before percentages, sampling methods, measurement boundaries, and links to raw evidence.
- Put local results in the PR description alongside a link to the hosted correctness check. For optimization attempts, also record them in the [experiment history](#performance-experiment-history). For each affected workload, give the candidate, `main` and stable SHAs, release tag, values, separate absolute deltas and links to raw evidence.
- Missing, failed or incomparable measurements must remain explicit; do not turn them into zero values or performance PASS results.
- Existing historical reports and experiment records remain historical evidence with their original limitations. A report-only hosted timing improvement is not formal performance acceptance.
- See `benchmark/README.md` for the fixed workload, measurement protocol and execution commands.

### Pull request review

Before recommending or merging any PR, answer the five questions in the
[PR template](.github/pull_request_template.md) together, including for existing
PRs and submissions that bypass the template. Check the claimed outcome, existing
behavior, operation coverage, comparability and user impact against the actual
diff and evidence. Explain exclusions. Link existing results instead of copying
tables. Recheck the head, base, required checks and unresolved reviews at merge
time. Hold the change for a real regression, a failed requirement or missing
evidence needed to decide. A completed template alone proves none of these.

### Local benchmark baselines

1. Pin the upstream `main` tip and the previous stable release. Keep each PR's `HEAD` results separate. For formal measurements, if the PR head lacks the pinned tip, merge it into a temporary local copy of the branch before measuring. Record the original head and the tested merge SHA. Use the same candidate for both comparisons.
2. Use builds from pinned sources with the same toolchain, build profile and features. Build the stable baseline from its tag even when a published binary is available. For loading and queries, use the same real persisted multi-graph corpus that all three revisions can read unchanged.
3. If a baseline lacks a feature or format, cite the version boundary and a reproducible compatibility check. Mark only that comparison `N/A`. For example, if stable cannot read a new format, evaluate that format against `main` under the existing gates and compare all three on the shared format. If neither baseline supports a new operation, record its initial measurements separately without claiming regression recovery. Never use `N/A` for missing data, timeouts, OOMs or failed checks.
4. For [daily screening](benchmark/README.md#local-baseline-cache), measure only the candidate. Compare separately with cached main and stable measurements when the revision, binary, harness, inputs, host conditions, cache state, concurrency, sampling and boundaries match. Show missing, stale, corrupt or incomparable evidence explicitly. Do not run a baseline on a daily cache miss.
5. For formal acceptance, always run fresh interleaved blocks of main, stable and the same candidate in one session. Declare the schedule and sampling before starting. Keep all raw samples, failures, per-case results and variability. Cached measurements, including promoted results, never qualify. If the environment or inputs change, preserve the interrupted series separately.
   For formal local query acceptance, use [the paired command](benchmark/README.md#local-baseline-cache) with `--formal` and no workload override. Retain both complete run directories and their query pair manifest. Verify the pair before reviewing per-case p50/p95 and both resource limits independently. Each formal component needs the final pair manifest. A single three-way diagnostic sets `formal=false` and `diagnostic=true` and can refresh screening references only. Keep missing, unsupported or incomparable evidence visible and withhold full acceptance.
6. After a confirmed merge, automatically promote only complete, verified candidate evidence from a formal series to the local main screening reference. Verify the tested base against the pre-merge tip, the PR head and its hosted gate, the tested tree and equivalent build inputs. Record the tested and merged SHAs and preserve the original evidence. Update the reference atomically only while main still points to that merge and the previous reference is unchanged. Otherwise leave it unavailable until fresh measurements on the actual tip. Advance stable only for a new published stable release. Promotion conveys no performance sign-off.

### Verification feedback and reuse

- **First make the feedback loop fast; then begin validation and optimization.** Before the first expensive iteration, estimate the end-to-end critical path, including preparation, transfers, verification and final consumers. Establish fast actionable checks and remove avoidable serial dependencies or repeated work first. Do not treat hours per iteration as an acceptable default or postpone workflow repair until after repeated long runs; retain complete correctness coverage and real multi-graph performance acceptance.
- Before starting an expensive acceptance run, exercise the producer-to-consumer handoff with a fast correctness smoke check, including checkpoint sealing, the workflow's download layout, restoration, and consumption. Small or synthetic fixtures are permitted for this correctness check only; they provide no performance evidence.
- Declare the required acceptance checks, baseline, workload, and approved tradeoffs before measurement. Add checks only when a concrete defect, changed dependency, or new evidence justifies them; do not expand the acceptance scope merely because a run is still in progress.
- Run independent measurement and complete correctness verification concurrently when their actual data dependencies permit it. A measurement may finish while comparability is pending, but neither its job nor its report may claim final acceptance until the matching complete correctness proof succeeds. Preserve all failures and original samples.
- Except for mandatory fresh performance measurements, reuse reviewed evidence for unchanged revisions, inputs, controls, environments, and measurement boundaries. Revalidate the affected dependency closure when one changes; do not repeatedly download, hash, or rerun the same evidence without a new reason. Required integrity checks when transporting or consuming artifacts still apply.
- If a long-running stage produces no new diagnostic or completed-stage result for 30 minutes, inspect the live process and critical path. Record whether it is advancing, waiting on a real dependency, or failed, and choose the next action from that evidence. This is a feedback deadline, not a timeout or permission to cancel a healthy run. Do not restart work because an observation timed out.
- Preserve an active run while preparing workflow repairs locally. Report separately what has been implemented, locally verified, and exercised by hosted CI; a proposed workflow change is not a completed improvement.
- Once a replacement is ready, compare the active run's remaining critical path with the replacement's full critical path before deciding to continue or supersede it. Use matched historical stage timings where available, include rebuilding, artifact transfer, final audits, downstream dependencies, queueing and uncertainty, and state which evidence can actually be reused. Elapsed time is a sunk cost; an active status alone does not justify continuing. Revisit the decision when new evidence changes the estimates. Do not estimate a parallel workflow by dividing its total serial runtime by the worker count.

### Performance experiment history

- Append every performance optimization attempt to the relevant chronological
  `docs/*-optimization-attempts.md` log, including attempts that are reverted. Continue that
  log's date, attempt numbering, headings, and table style instead of creating a parallel record
  hierarchy.
- Use one commit per optimization attempt. Do not combine independent hypotheses in one experiment commit.
- Each record must identify the hypothesis, exact real-data fixture, base and candidate revisions, correctness result, latency, CPU/memory evidence, and the keep/revert decision.
- A failed experiment commit keeps the record but must not leave the rejected production-code change in the tree.
