# The six complex queries at concurrency 4 over 16 graphs in the harness's request order: base, its copy, 10c6474, Attempt339

Declared 2026-11-30T21:08:08Z, after the instruction counts of Attempts 338 and 339 were read and before any run of this protocol.

- Arms, one server at a time (`serve --load-mode MAPPED --max-concurrent-cypher 4`), all built here by
  `cargo build --release --locked -p graphite-cli`, rustc 1.97.0:
  A  = base 70f908c   /tmp/claude-0/base-bin/graphite        560f16416018bee9934e3adc84688310a95b7e08652708258b56703f8bfb3342
  A' = a byte-identical copy of A   /tmp/claude-0/base-bin-copy/graphite   (arm letter C in file names)
  E  = 10c6474 (Attempt337), the pushed head and the parent   /tmp/claude-0/fix-bin/graphite-337b
       9d2df4e535a6f6470067575e26e8c981d30ac9cac3b09473ce061b24f8c867c1
  F  = Attempts 338 and 339 on it, the candidate   /tmp/claude-0/fix-bin/graphite-339
       9e4d84a1c9556b235bb450bdd26d5d87e79c4c840e7a83b0f1b4b62435651601
- Corpus and cases as /tmp/claude-0/c4s2 (graphs16.tsv 2d7e95f0…, every fourth graph of the v2.15.0-built corpus;
  queries.json 3c7c0e43…, the six complex cases in catalog order).
- Driver: pressure.py here, which is /tmp/claude-0/c4rr/pressure_rr.py: every case once at concurrency 1, 2 requests
  a case at concurrency 4, then 100 requests a case at concurrency 4 (600 requests, four workers taking from one
  queue). The queue is the benchmark harness's own (benchmark/src/native.rs, stage_tasks): the six cases in catalog
  order, repeated, NOT shuffled. This is the order the review's host serves, and the one in which its
  bi-global-target-support p95 was above the base in four blocks of four. Every run of this protocol therefore
  serves the same order; what that holds fixed is stated with the result (CLAUDE.md, "What a protocol holds fixed").
- Four blocks in the orders of a Latin square: "A C E F", "C F A E", "E A F C", "F E C A". 16 runs, 400 pressure
  samples per case and arm.
- Statistics, printed by analyze.py and by nothing else: as /tmp/claude-0/c4s2 with the pairs A→A', A→E, A→F and
  E→F (per arm the median and range over its four runs of the pressure stage's wall, server CPU, system CPU, minor
  faults, highest RssAnon and VmHWM; the per-block ratios and their median; interval verdicts at 5% and 10% for
  CPU, RssAnon and VmHWM; per case and arm pooled p50, p95, p99, min, max; per case and pair, for p50 and p95, the
  four per-run values of each arm, the interval verdict with T = max(100 ms, 5%), the number of blocks in which
  the second arm is above the first, the difference of the pooled values), and, because the queue is one sequence:
  per case, pair and block, the number of the 100 queue positions at which the second arm's request took longer
  and the median of the paired differences. Body hashes equal across all requests, runs and arms, or the case is
  listed.
- A run that fails is kept, reported and repeated once at the end. Nothing else runs on the host during the
  protocol; anything that does is written to interruptions.log with its time.
- Not this: 64 graphs with all six cases (this host's 15 GiB cannot hold the base server there), or the review's
  host. The question this can answer is whether, in the harness's order on this host, the candidate's
  bi-global-target-support tail is above the base's, and what the two attempts do to the six cases' latency.
