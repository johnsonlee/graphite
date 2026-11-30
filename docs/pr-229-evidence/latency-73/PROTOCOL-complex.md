# Part III: the six complex queries (the workload of PR #212 / #214), base against head, with the control

Declared 2026-11-30T00:56Z, before any run of this part, after the reviewer noted that the 73-case regression suite
is not the complex workload those PRs were accepted on. Separate from PROTOCOL.md, which is unchanged.

- Tool and workload: `graphite-benchmark local-query --workload complex --mode measure` (the trusted base's
  harness, `/tmp/claude-0/base-bin/graphite-benchmark`), the 64-graph corpus, arms A, A', B as in PROTOCOL.md.
- Runs: two rounds of (A/A' order ab, A/B order ab, A/A' order ba, A/B order ba), in that order, eight runs.
  If the first run takes more than 40 minutes, one round (four runs); this condition is fixed now.
- Reported from each `report.json`, nothing recomputed by hand: per case and stage, base and candidate p50 and p95
  in every cell, with the sample count the harness took; server CPU of loading and of the pressure stage; peak RSS.
- Verdicts per case, p50 and p95, candidate cells against base cells of the same comparison, tolerance
  T = max(100 ms, 5% of the base cell): FAIL when every candidate cell is slower than every base cell by more
  than T, PASS when none is, INDETERMINATE between; and the no-tolerance reading: the number of cells in which the
  candidate is slower, for A/B and for A/A'.
- Every run complete and without errors, or retained, reported and repeated once.
