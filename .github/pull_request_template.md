## Change

**1. Did the change solve the stated problem?**

<!-- Show the same user scenario before and after. For a feature, demonstrate
the new capability and its limits. For a fix, reproduce the original failure.
For an optimization, identify the operation users expect to improve. -->

## Verification

**2. What happened to existing behavior?**

<!-- Check correct results, compatibility and failure handling. Include
concurrency, cancellation, timeouts and stability where relevant. -->

**3. Which operations are affected, and what evidence covers each?**

<!-- Link hosted correctness, completion and OOM checks. Identify affected
construction, loading and query paths. Explain exclusions. For tooling or
documentation alone, show how you verified the change itself. -->

**4. Are the comparisons fair?**

<!-- For performance-sensitive changes, link local evidence for the PR head,
tested SHA, current main and latest stable tag and SHA. State the real multi-graph
workload, conditions and measurement boundaries. Compare both baselines separately.
See benchmark/README.md#submit-local-evidence. Explain any unsupported operation.
Never count a failed request as a fast result. -->

**5. What improved, what got worse, and does it matter?**

<!-- Show absolute changes and variation in the core measures. Check query
p50 and p95, end-to-end time and construction as applicable. Check CPU and peak
RSS limits separately. Keep detailed samples in the evidence. -->

**Merge assessment**

<!-- State the conclusion, any missing proof and remaining risks. Explain
inapplicable questions briefly. See CONVENTIONS.md#pull-request-review. -->
