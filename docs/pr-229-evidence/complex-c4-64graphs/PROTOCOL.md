# Four of the six complex queries at concurrency 4 over the 64 graphs: base, its copy, 2e68eda, 649ab7f

Declared 2026-11-30T11:21Z, after a pilot (pilot/p-A: one run of the base, kept, not a result; it showed the workload fits:
highest RssAnon 9.95 GiB, VmHWM 10.91 GiB, 453 s for the pressure stage, no failed request) and before any run of
the protocol. It replaces the concurrency-1 protocol of /tmp/claude-0/cx2, which was declared and never run.

Why: the review's matched local comparison at 649ab7f (v2.15.0-built 64 graphs, the six complex queries, 100
requests a case at concurrency 4) has `bi-caller-dependency-rollup`, `bi-global-target-support` and
`bi-two-hop-dataflow` slower than the base at p50 and p95 in both of its orders, where the 16-graph protocol
of /tmp/claude-0/c4s shows none of them slower. This host cannot hold the six cases four at a time over 64 graphs
(the base server was killed at 13.9 GiB, /tmp/claude-0/iso/complex): `bi-dataflow-optional-sinks` and
`bi-dataflow-degree-histogram` are left out, and with them whatever those two do to their neighbours. What is
left is the three cases the review names and `bi-dependency-co-use`, over all 64 graphs, four at a time.

- Arms as in /tmp/claude-0/c4s/PROTOCOL.md: A base 70f908c (560f1641…fb3342), A' its byte-identical copy,
  B 2e68eda (d357b142…69eb2e07), D 649ab7f (835b0055…7cbe8a18). One server at a time, `serve --load-mode MAPPED
  --max-concurrent-cypher 4`, started for its run and killed after it.
- Corpus: the 64 graphs v2.15.0 built (/tmp/claude-0/v15-corpus/graphs/graphs.tsv, e8f4f690…7864). Cases 1, 2, 3
  and 6 of queries.json (3c7c0e43…dd65), `POST /api/cypher` over all 64 graphs, `Connection: close`, body read
  and hashed.
- A run (pressure64.py, which is c4s/pressure.py with the corpus, the four cases and 60 pressure requests a case):
  every case once at concurrency 1, 2 requests a case at concurrency 4, then 60 requests a case at concurrency 4
  (240 requests, four workers taking from one shuffled queue). Every request of every stage is written with its
  stage; the pressure stage is judged.
- Four blocks in the orders of a Latin square, "A C B D", "C D A B", "B A D C", "D B C A" (C is A'). The pressure
  stage's shuffle seed is 20 + the block's number: the four arms of a block serve the same order of requests, and
  the four blocks serve four different ones (Part 1 of c4s used one order for all its runs, which is what its
  memory figures turned out to measure). 16 runs, 240 pressure samples per case and arm.
- Statistics, printed by analyze.py and by nothing else, as in c4s: per arm the median and range over its four
  runs of the pressure stage's wall, server CPU, system CPU, minor faults, highest RssAnon and VmHWM; for the pairs
  A→A', A→B, A→D and B→D the per-block ratios and their median, and for CPU, RssAnon and VmHWM the interval
  verdicts at 5% and 10%; per case and arm pooled p50, p95, p99, min, max; per case and pair, for p50 and p95, the
  four per-run values of each arm, the interval verdict with T = max(100 ms, 5%), the number of blocks in which the
  second arm is above the first, and the difference of the pooled values. Body hashes equal across all requests,
  runs and arms, or the case is listed.
- A run that fails is kept, reported and repeated once at the end. Nothing else runs on the host during the
  protocol; anything that does is written to interruptions.log with its time.
