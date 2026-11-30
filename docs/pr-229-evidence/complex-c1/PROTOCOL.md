# Part III-b: the six complex queries at concurrency 1, base against head, with the control

Declared 2026-11-30T02:30Z, before any recorded run, after Part III (PROTOCOL-complex.md: the harness at
concurrency 4) could not run on this host: the base server was killed by the container's memory cgroup at
13.9 GiB anonymous RSS in the pressure stage of the first run, before the candidate arm. A pilot (not a result)
of the head at concurrency 1 showed one request raising the server from 3.5 to 8.3 GiB, so concurrency 2 is not
safe under the 15 GiB limit either. This part is therefore one request at a time, which is a deviation from the
C4 protocol of PR #214 forced by the host, and says nothing about behaviour under concurrency.

- Arms A, A', B and the corpus as in /tmp/claude-0/iso/PROTOCOL.md; cases: the harness's own `queries.json` for
  `--workload complex` (six cases), `POST /api/cypher` over all 64 graphs, `Connection: close`, body read and hashed.
- One server at a time, started for its run and killed after it. A run is 12 passes over the six cases, pass k
  shuffled with seed k; the first 2 passes unrecorded, 10 samples per case and run. Six blocks, a block running
  A, A', B in the order of the six permutations: 60 samples per case and arm.
- Recorded per request: wall ms, the server's user+system ticks during it, the highest RssAnon seen by a 50 ms
  sampler during it, status, body hash. Per run: VmHWM at the end.
- Statistics per case: per arm pooled p50 and p95 (nearest rank of 60), min, max; per run the median of its 10;
  interval verdict on the six per-run medians, B against A and A' against A, with T = max(100 ms, 5% of the base
  value): FAIL when every candidate run is slower than every base run by more than T, PASS when none is,
  INDETERMINATE between; without tolerance: the number of blocks in which the candidate's run median is above the
  base's; mean CPU seconds per request per arm; the highest sampled RssAnon per arm and the median over its 60.
  Per arm: VmHWM median and range over the six runs. Body hashes equal across all runs or the case is listed.
- A run that fails (including an OOM kill) is retained, reported, and repeated once at the end.
