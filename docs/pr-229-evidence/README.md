# Raw evidence for the complex workload, loading and construction sections of `docs/pr-229-acceptance.md`

Kept in this commit and removed from the tree by the next one, as the earlier evidence was.
Everything here was produced on 2026-11-29 and 2026-11-30 on the author's 4-vCPU cloud
container (Linux 6.18.44, x86_64, a 15 GiB memory cgroup, rustc 1.97.0, valgrind 3.22.0); the
paths inside the scripts are that machine's. Each directory holds the protocol as it was
declared before its first recorded run (`PROTOCOL.md`, with `declared.sha256`), the driver, the
analysis script that prints every figure the document quotes (`analysis*.md` is its output),
and every recorded request or run, failed and stopped ones included.

`seals.sha256`: the binaries, the corpus manifests and the query catalogs. Arms: A base
`70f908c` (`560f1641…`), A' a byte-identical copy of it, B `2e68eda` (`d357b142…`), and the
binaries of Attempts 334, 335 and 336 (`0e65b971…`, `487d1610…`, `835b0055…`; the last is what
`649ab7f` builds to and is arm D). All built here by `cargo build --release --locked -p
graphite-cli`. `corpus-*.graphs.tsv` are the two manifests: the 64 graphs the base built from
the four pinned JARs, and the same 64 as v2.15.0 built them.

| Directory | What | State |
| --- | --- | --- |
| `load64/` | loading the 64 base-built graphs to readiness: CPU, wall, VmHWM of A, A', B in 24 rotated blocks (`timing.tsv`, 72 units) | Part 1 complete; Parts 2 and 3 (instruction count over 64 graphs, cold cache) were declared and not run |
| `latency-73/` | the 73-case workload over the 64 base-built graphs, A against B and A against A': `iso-A-*.tsv.xz` one request at a time interleaved across live servers (100 rounds a case); `sustained/` closed loop at concurrency 4, 18 runs of 36,500 requests | complete. `sustained.py` starts its clock when request 365 is dispatched, so up to three warm-up requests can overlap the first recorded ones, and it does not keep its warm-up rows |
| `latency-73/complex-c4-64graphs-FAILED.txt` | the harness's complex workload at concurrency 4 over 64 graphs | failed: the base server was killed by the memory cgroup at 13.9 GiB |
| `complex-c1/` | the six complex queries one at a time over 64 graphs, A, A', B | two executions, both stopped by the author (in block 2 of 6, and after block 3 of 6); their runs are kept and no declared statistic is claimed for either |
| `complex-instructions/` | callgrind counts of the six complex queries over 8 graphs for A, B and the three attempts (`<arm>/counts.json`, `tables.md`), the dump of each request (`dumps/`), `fn.py` and `calls.py` to diff two dumps by function and by call, `mutate.py` (the eight mutations of the changes), `split2.py` (faults and user/system time per request) | complete; `concurrent-counts-set-aside.txt` says why one batch of counts was discarded |
| `load-instructions/` | instructions to load four graphs to readiness, both corpora, A, B and Attempts 334 and 335 | complete |
| `query-instructions/` | the 73-case counts of the final binary against the base and against Attempt333 (method and base counts: this directory at commit `1d4a468`) | complete |
| `complex-c4-16graphs/` | the six complex queries at concurrency 4 over every fourth graph of the v2.15.0-built corpus, A, A', B, D: Part 1 (`runs/`, 16 runs, one request order), Part 2 (`seeds/`, A and D under four other orders), a pilot, and two diagnostics with identical overlap (`aligned.tsv`, `aligned2.tsv`) | complete |
| `complex-c4-64graphs/` | four of the six complex queries at concurrency 4 over all 64 graphs, A, A', B, D, a different request order per block (`runs/`, 16 runs) | complete; `concurrency-1-protocol-declared-never-run/` is the protocol it replaced |
| `construction/` | the JMH construction fork, base against head, ten forks (`run-<n>-<arm>/samples.json`, `jmh.json`) | complete |

What these runs are not: the review's host, the hosted gates, or a 64-graph run of all six
complex queries at concurrency 4, which this host cannot hold.
