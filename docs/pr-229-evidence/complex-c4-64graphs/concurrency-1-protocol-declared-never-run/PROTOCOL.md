# The six complex queries at concurrency 1: base, its copy, the head 2e68eda and the head with Attempts 334 to 336

Declared 2026-11-30, before any recorded run of this protocol. It replaces the second execution of
/tmp/claude-0/cx/PROTOCOL.md (three-arm, v2.15.0-produced corpus), which the author stopped after block 3 of 6
when a cause was found by instruction counts and the head was about to change (/tmp/claude-0/cx/INCOMPLETE-v15.txt;
its nine runs are kept and are not counted here).

- Arms, one server at a time, each started for its run and killed after it:
  A  = base 70f908c  /tmp/claude-0/base-bin/graphite       560f16416018bee9934e3adc84688310a95b7e08652708258b56703f8bfb3342
  A' = a byte-identical copy of A  /tmp/claude-0/base-bin-copy/graphite
  B  = head 2e68eda  /tmp/claude-0/head-bin/graphite       d357b1421f255f536f430ee4814241ebdd62143dd09e866f3385d3d369eb2e07
  D  = 2e68eda with Attempts 334, 335 and 336  /tmp/claude-0/fix-bin/graphite-336
       835b0055a0e5dc72e09417fc6e5655e14f67c682613a578f18c128c27cbe8a18
  All four built here by `cargo build --release --locked -p graphite-cli`, rustc 1.97.0.
- Corpus: the 64 graphs produced by v2.15.0 (/tmp/claude-0/v15-corpus/graphs/graphs.tsv,
  e8f4f690…7864 as sealed in /tmp/claude-0/cx/PROTOCOL-amendment.md). Cases: the harness's six `--workload complex`
  queries (queries.json 3c7c0e43…dd65), `POST /api/cypher` over all 64 graphs, `Connection: close`, body read and hashed.
- Harness: complex1.py, unchanged from the previous protocol (d2c08629…4271): 12 passes over the six cases, pass k
  shuffled with seed k, the first 2 passes written to warmup.tsv and not counted, 10 samples per case and run.
- Four blocks, each running the four arms once, in the orders of a Latin square so that every arm runs once in
  every position: "A C B D", "C D A B", "B A D C", "D B C A" (C is A'). 16 runs, 40 samples per case and arm.
- Concurrency 1 because the host's 15 GiB memory cgroup kills the base server at concurrency 4 (declared in the
  previous protocol); this says nothing about behaviour under concurrency.
- Recorded per request: wall ms, the server's user+system ticks during it, the highest RssAnon a 50 ms sampler saw
  during it, status, body hash. Per run: VmHWM at the end.
- Statistics, printed by analyze.py and by nothing else: per case and arm pooled p50 and p95 (nearest rank of 40),
  min, max, mean CPU seconds per request, RssAnon median and highest; for the pairs A→A', A→B, A→D and B→D: the four
  per-run medians of each arm, the interval verdict with T = max(100 ms, 5% of the first arm's value) (FAIL when
  every run of the second arm is slower than every run of the first by more than T, PASS when none is,
  INDETERMINATE between), the number of blocks in which the second arm's run median is above the first's (no
  tolerance), and the ratio of pooled p50, pooled p95 and mean CPU per request; VmHWM median and range per arm.
  Body hashes equal across all runs and arms, or the case is listed.
- A run that fails (including an OOM kill) is kept, reported, and repeated once at the end. Nothing else runs on
  the host during the protocol; anything that does is written to interruptions.log with its time.
