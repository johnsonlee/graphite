# 64-graph loading: CPU, RSS and instruction counts, base against head, with an identical-binary control

Declared 2026-11-30 before any recorded run. Nothing below is changed after the first recorded run.

## Arms
- A  = base `main` before #229's product changes, `/tmp/claude-0/base-bin/graphite`, SHA-256 560f1641…3342
- A' = a byte-identical copy of A, `/tmp/claude-0/base-bin-copy/graphite` (the control)
- B  = #229 head 2e68eda, `cargo build --release --locked -p graphite-cli`, `/tmp/claude-0/head-bin/graphite`, SHA-256 d357b142…2e07

## Workload and boundary
The 64 legacy-layout graphs of `/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv` (the corpus of the pressure rounds).
One unit = one start of `graphite serve --load-mode MAPPED --graph id:path ×64` until `GET /api/graphs` answers
(readiness for the declared use: every graph loaded, declared tables read). The process is then killed.
Recorded per unit, from `/proc/<pid>/stat` and `/proc/<pid>/status` at readiness: user ticks, system ticks,
wall seconds, VmHWM, RssAnon, RssFile, minor and major faults. Every unit and every failure is retained in `timing.tsv`.

## Part 1: warm page cache, 24 blocks
One unrecorded load per arm first. Then 24 blocks; a block runs A, A', B once each, in the order given by cycling the
six permutations of (A, A', B) four times, so each arm runs in each position eight times. Host: this session's 4-vCPU
container, nothing else running.

Statistics (all declared now):
- per arm: median, min, max of user+system CPU seconds, of user, of system, of wall, of VmHWM;
- per block: ratio B/A and ratio A'/A of user+system CPU; for each ratio the 24 values, their median, min, max, the
  number above +5%, above +10% and above 0%; the same for VmHWM;
- interval verdict as the loading gate states it (CLAUDE.md): with limit L, PASS when max(B) <= (1+L)*min(A),
  FAIL when min(B) > (1+L)*max(A), INDETERMINATE between; reported for L = 5% (rule 4) and L = 10% (the fixture64
  gates), for CPU and for VmHWM, and likewise for A' against A.
No statistic other than these is reported as a result of Part 1.

## Part 2: instructions executed, start to readiness
`valgrind --tool=callgrind` with instrumentation from the first instruction; at readiness one request makes the server
run, `callgrind_control --dump=ready` writes the counts and the process is killed. Runs: A twice, B twice
(the second run of each shows what the count's own spread is). Reported: the `totals:` of each dump, the B/A
difference, and the exclusive per-function counts of both arms for every function whose count differs by more than
0.05% of the total. Instruction counts cover user space of every thread; they are not CPU time and say nothing about
system time, which Part 1 reports separately.

## Part 3: cold page cache, 3 blocks
`echo 3 > /proc/sys/vm/drop_caches` before every unit; three blocks of A, A', B in the orders (A,A',B), (B,A,A'),
(A',B,A). Same record and the same per-arm and per-block statistics as Part 1, reported as a separate scenario and
with the three values listed, no verdict (three samples).
