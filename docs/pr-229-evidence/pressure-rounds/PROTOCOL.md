# Repeated pressure protocol with an A/A control (declared before any round is run)

Question: the review of `78762ca` counts 18 pressure-p50 and 16 pressure-p95 cases in which the candidate is slower
than the base in both orders of one AB/BA pair, without a tolerance. Is that count different from what the protocol
reports for two copies of one binary on this host, and is any case slower repeatedly?

Runs. R = 4 rounds. A round is four invocations of
`graphite-benchmark local-query --workload regression --mode measure` (73 cases, every request over the 64 graphs,
concurrency 4, 2 warm-ups and 20 pressure samples a case and arm, 40 isolated samples for a case under 100 ms), in this
fixed sequence: A/A order ab, A/B order ab, A/A order ba, A/B order ba. A/A compares the base binary with a
byte-identical copy of itself in the candidate role; A/B compares the base with the candidate. Same manifest, same
controller (the base revision's `graphite-benchmark`), nothing else running. Every run is kept; a run that fails or is
incomplete is reported and repeated once, and both are kept.

Statistics, fixed here:
1. Per round and comparison, the number of cases whose candidate-role arm is slower than the base-role arm in both
   orders, at pressure p50 and at pressure p95 (nearest rank, no tolerance). Reported for all eight (round,
   comparison) pairs; the A/A counts are the protocol's own answer for "no difference".
2. Per case and quantile, over the 8 cells of a comparison (4 rounds x 2 orders): the number of cells in which the
   candidate-role arm is slower, and the median of candidate minus base in ms. A case is called *repeatedly slower*
   when it is slower in all 8 cells (probability 1/256 per case and quantile if the arms do not differ; 146 case-
   quantiles give an expected 0.57 by chance), and *repeatedly faster* likewise. The same rule is applied to A/A.
3. The seven cases with a base pressure p50 of 50 ms or more are listed whatever they show.
4. The isolated stage (one worker) is reported the same way.
5. CPU and peak RSS per arm, every run.

What it cannot show: it is author-run on a 4-vCPU container the protocol saturates; it does not replace the review's
host. No statistic is added, dropped or re-cut after the first round is run.
