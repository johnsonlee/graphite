# The six complex queries at concurrency 4 over 16 graphs: base, its copy, 649ab7f, 10c6474 (Attempt337)

Declared 2026-11-30T15:37Z, after the instruction counts of Attempt337 were read and before any run of this protocol.

- Arms, one server at a time (`serve --load-mode MAPPED --max-concurrent-cypher 4`), all built here by
  `cargo build --release --locked -p graphite-cli`, rustc 1.97.0:
  A  = base 70f908c   /tmp/claude-0/base-bin/graphite        560f16416018bee9934e3adc84688310a95b7e08652708258b56703f8bfb3342
  A' = a byte-identical copy of A   /tmp/claude-0/base-bin-copy/graphite
  D  = 649ab7f (Attempts 334 to 336), the parent   /tmp/claude-0/fix-bin/graphite-336
       835b0055a0e5dc72e09417fc6e5655e14f67c682613a578f18c128c27cbe8a18
  E  = 10c6474 (Attempt337)   /tmp/claude-0/fix-bin/graphite-337b
       9d2df4e535a6f6470067575e26e8c981d30ac9cac3b09473ce061b24f8c867c1, which a rebuild of the committed tree reproduces
- Corpus, cases, driver and stages: as /tmp/claude-0/c4s/PROTOCOL.md (graphs16.tsv 2d7e95f0…, queries.json
  3c7c0e43…, pressure.py 6a0306b2…, unchanged): every case once at concurrency 1, 2 requests a case at concurrency 4,
  then 100 requests a case at concurrency 4 (600 requests, four workers taking from one shuffled queue).
- Four blocks in the orders of a Latin square, "A C D E", "C E A D", "D A E C", "E D C A" (C is A'). The pressure
  stage's shuffle seed is 30 + the block's number: the four arms of a block serve the same order of requests and
  the four blocks serve four different ones. 16 runs, 400 pressure samples per case and arm.
- Statistics, printed by analyze.py and by nothing else, as in c4s with the pairs A→A', A→D, A→E and D→E: per arm
  the median and range over its four runs of the pressure stage's wall, server CPU, system CPU, minor faults,
  highest RssAnon and VmHWM, the per-block ratios and their median, the interval verdicts at 5% and 10% for CPU,
  RssAnon and VmHWM; per case and arm pooled p50, p95, p99, min, max; per case and pair, for p50 and p95, the four
  per-run values of each arm, the interval verdict with T = max(100 ms, 5%), the number of blocks in which the
  second arm is above the first, and the difference of the pooled values. Body hashes equal across all requests,
  runs and arms, or the case is listed.
- A run that fails is kept, reported and repeated once at the end. Nothing else runs on the host during the
  protocol; anything that does is written to interruptions.log with its time.
- Not this: 64 graphs, or the review's host. The 64-graph four-case protocol of /tmp/claude-0/c4f follows if this
  one shows the three cases the review named moving as the counts say.
