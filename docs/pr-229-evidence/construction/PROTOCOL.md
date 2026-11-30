# Construction fork: peak RSS and CPU of base and head, repeated

Declared 2026-11-30T04:08Z, before any run. The reviewer's single fresh pair at 2e68eda (64 graphs, 4 GiB G1,
the JMH fork's own wait4) gave CPU 383.99 -> 326.27 s and peak RSS 2,922,938,368 -> 3,128,524,800 B (+7.03%).
One pair cannot place a 7% difference against a peak that, for the base alone, differed by 40% between runs here
(2.42, 3.38, 2.50 GiB, Attempt327). This part repeats the same fork.

- Benchmark: `Fixture64BuildBenchmark.buildAndSaveDistinctRealGraphs`, `-f 1 -wi 0 -i 1 -bm ss`, fork JVM
  `-Xmx4g -XX:+UseG1GC -XX:+ExitOnOutOfMemoryError`, the four pinned fixture JARs, driver
  `/tmp/claude-0/scripts/construct.py` (unchanged since Attempt327), which reads the fork's VmHWM and CPU.
- Arms: A = `:webgraph:jmhJar` of 70f908c (the jar built for the earlier runs), B = `:webgraph:jmhJar` of 2e68eda
  built now. Ten forks in the order A B B A A B B A A B, each alone on the host; each fork's graphs and its
  temporary directory are deleted after it (the fork leaves its spill files behind).
- Statistics: per arm the five peak VmHWM values, their median, min, max; the same for fork CPU seconds and
  wall; the ratio of medians B/A; the base's own max/min; interval verdict for peak RSS and for CPU at limits of
  5% (rule 4) and 10% (the fixture64 construction tolerance of 2026-10-12): PASS when max(B) <= (1+L)*min(A),
  FAIL when min(B) > (1+L)*max(A), INDETERMINATE between. Every fork exits 0 or is retained and reported.
