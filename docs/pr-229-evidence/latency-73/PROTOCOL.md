# Query latency of base and head over the 64 graphs: one request at a time, and sustained closed-loop load

Declared 2026-11-30 before any recorded run of either part. Nothing below is changed after the first recorded run.
Why: the pressure stage of `graphite-benchmark local-query` takes 20 samples per case (p95 = the 19th sample) and
lasts 1.3 s on the reviewer's host and 7.7 s on this one; it cannot establish a tail under sustained load.

## Arms, corpus, host
- A  = base, `/tmp/claude-0/base-bin/graphite`, SHA-256 560f1641…3342
- A' = a byte-identical copy of A, `/tmp/claude-0/base-bin-copy/graphite` (the control)
- B  = #229 head 2e68eda, `/tmp/claude-0/head-bin/graphite`, SHA-256 d357b142…2e07
- The 64 legacy-layout graphs of `/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv`, every request over all 64
  (`POST /api/cypher`), the 73 cases of the regression workload (`queries.json` of the pressure rounds),
  `Connection: close`, the whole body read and hashed. `graphite serve --load-mode MAPPED`.
- This session's 4-vCPU container, page cache warm, nothing else running.

## Part I: isolated, interleaved (`iso.py`)
Two servers stay up. Per case: 3 unrecorded requests to each, then 100 rounds; a round sends the case once to each
server, the order alternating by round. Pairs measured: (A, B) and (A, A'). Per request: wall ms and the server's
user+system ticks. Statistics, per case and pair, Y against X:
- median, p95 (nearest rank, 95th of 100) of each server; the median of the 100 paired differences Y−X in a round;
  the number of rounds in which Y was slower; total CPU ticks of each server over the 100 requests;
- over the 73 cases: the number of cases whose median is higher for Y, whose p95 is higher for Y, whose median
  paired difference is above 0 and above max(1 ms, 2% of X's median) (a threshold declared here only to separate
  timer-resolution differences from measurable ones); the same four numbers for the control pair;
- every body hash equal between the servers of a pair and across rounds, or the case is listed as differing.
The named cases `shape-group-count` and `shape-with-aggregate` are printed in full for both pairs.

## Part II: sustained closed-loop load (`sustained.py`)
One server at a time. 4 workers; each takes the next request of one shared sequence and sends the following one
only after the whole response is read. The sequence is 505 passes over the 73 cases, pass k shuffled with seed k
(the same sequence for every run); the first 5 passes are unrecorded, the other 500 give 500 samples per case and
36,500 requests per run. Six blocks; a block runs A, A', B once each in the order of the six permutations of
(A, A', B), so every arm runs in every position twice. A server is started for its run and killed after it.
Recorded per run: every request (case, start ns, end ns, status, body hash), the recorded stage's wall time, the
server's user+system CPU over it, VmHWM at its end.
Statistics, nearest-rank quantiles:
- per case and arm, per run: p50, p95, p99 of 500 samples; pooled over the six runs: p50, p95, p99 of 3,000;
- interval verdict per case, for p50, p95 and p99, B against A and A' against A, over the six runs of each arm, with
  CLAUDE.md's latency tolerance T = max(100 ms, 5% of the base value): FAIL when every candidate run is slower than
  every base run by more than T, PASS when no candidate run is slower than any base run by more than T,
  INDETERMINATE between; the counts of each verdict;
- the no-tolerance reading: per quantile, the number of cases whose candidate value is above the base value of the
  same block in all six blocks, in none, and the same for the control; the number of cases whose pooled value is
  higher; the median and range over cases of the pooled ratio;
- per run: requests per second, CPU seconds, VmHWM; per arm their median and range; per block the ratios B/A, A'/A;
- every body hash of a case equal across all 18 runs, or the case is listed.
No other statistic is reported as a result. A run that fails is retained, reported, and repeated once at the end.
