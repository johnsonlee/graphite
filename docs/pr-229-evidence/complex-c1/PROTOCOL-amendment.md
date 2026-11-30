# Amendment to Part III-b, declared 2026-11-30T04:05Z before the first run it applies to

The first execution of PROTOCOL.md was stopped by me during block 2 (kept in `runs-interrupted-v19/`, with its
note). Before starting again, two things change and nothing else:

1. Corpus: the 64 graphs produced by v2.15.0 (`/tmp/claude-0/v15-corpus/graphs/graphs.tsv`, built here by
   `Fixture64BuildBenchmark.buildAndSaveDistinctRealGraphs` of the v2.15.0 tag, 4 GiB G1), because the reviewer's
   complex comparison (v2.19.0 → 2e68eda, OPTIONAL p50 +3.3%/+4.2%) used graphs of that generation and this run
   is meant to be read beside it. Arms unchanged: A = base 70f908c (= v2.19.0) built locally, A' its byte copy,
   B = 2e68eda built locally, all three by the same rustc 1.97.0 with `cargo build --release --locked`.
2. Warm-up requests are written to `warmup.tsv` in each run's directory (the review of the sustained run asked
   that no request's outcome be dropped). They stay out of every statistic, as declared.

Runs, statistics and verdicts are those of PROTOCOL.md.
