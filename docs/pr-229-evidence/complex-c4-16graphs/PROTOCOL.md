# The six complex queries at concurrency 4 over 16 graphs: base, its copy, the head 2e68eda, the head 649ab7f

Declared 2026-11-30T06:38Z, after a pilot (pilot/p1-A, p1-B, p1-D: one run each with 20 pressure requests a case,
kept, not a result) and before any run of the protocol. Why it exists: the review's matched local comparison of
70f908c and 2e68eda (same compiler, v2.15.0-built 64 graphs, the harness's complex workload at concurrency 4) has
`bi-dataflow-optional-sinks` slower in both orders and the query stage's whole-life peak RSS up to 5.7% higher.
This host's 15 GiB memory cgroup kills the base server in that workload over 64 graphs (/tmp/claude-0/iso/complex),
and the harness accepts only a 64-graph manifest, so this is the same six queries and the same stages driven by
pressure.py over every fourth graph of the same corpus. It is a quarter of the review's data per request and
says nothing about 64 graphs beyond what scales with the data.

- Arms, one server at a time, started for its run and killed after it (`serve --load-mode MAPPED
  --max-concurrent-cypher 4`), all built here by `cargo build --release --locked -p graphite-cli`, rustc 1.97.0:
  A  = base 70f908c   /tmp/claude-0/base-bin/graphite        560f16416018bee9934e3adc84688310a95b7e08652708258b56703f8bfb3342
  A' = a byte-identical copy of A   /tmp/claude-0/base-bin-copy/graphite
  B  = 2e68eda        /tmp/claude-0/head-bin/graphite        d357b1421f255f536f430ee4814241ebdd62143dd09e866f3385d3d369eb2e07
  D  = 649ab7f (2e68eda with Attempts 334 to 336)   /tmp/claude-0/fix-bin/graphite-336
       835b0055a0e5dc72e09417fc6e5655e14f67c682613a578f18c128c27cbe8a18, which a rebuild of the committed tree reproduces
- Corpus: graphs16.tsv, lines 1, 5, 9, ... of the 64 graphs v2.15.0 built (/tmp/claude-0/v15-corpus/graphs/graphs.tsv
  e8f4f690…7864): four shards of each of the four JARs. Cases: the harness's six `--workload complex` queries
  (queries.json 3c7c0e43…dd65), `POST /api/cypher` over all 16 graphs, `Connection: close`, body read and hashed.
- A run (pressure.py): every case once at concurrency 1 (first use), 2 requests a case at concurrency 4 (warm-up),
  100 requests a case at concurrency 4 (pressure: 600 requests, shuffled with seed 3, four workers taking from one
  queue). Every request of every stage is written to requests.tsv with its stage; only the pressure stage is
  judged. Per stage: wall, the server's user and system ticks, minor and major faults, the highest RssAnon a 50 ms
  sampler saw; per run: VmHWM at the end.
- Four blocks, each running the four arms once, in the orders of a Latin square: "A C B D", "C D A B", "B A D C",
  "D B C A" (C is A'). 16 runs, 400 pressure samples per case and arm.
- Statistics, printed by analyze.py and by nothing else. Per arm: median and range over its four runs of the
  pressure stage's wall, server CPU, system CPU, minor faults, highest RssAnon and VmHWM; for the pairs A→A', A→B,
  A→D and B→D the per-block ratio of each and its median, and for CPU, RssAnon and VmHWM the interval verdict at 5%
  and at 10% (PASS when no run of the second arm exceeds any run of the first by more than the limit, FAIL when
  every run of the second exceeds every run of the first by more, INDETERMINATE between). Per case and arm: pooled
  p50, p95, p99 (nearest rank of 400), min, max. Per case and pair, for p50 and for p95: the four per-run values of
  each arm, the interval verdict with T = max(100 ms, 5% of the first arm's value), the number of blocks in which
  the second arm's value is above the first's (no tolerance), and the difference of the pooled values. Body hashes
  equal across all requests, runs and arms, or the case is listed.
- A run that fails is kept, reported, and repeated once at the end. Nothing else runs on the host during the
  protocol; anything that does is written to interruptions.log with its time.
