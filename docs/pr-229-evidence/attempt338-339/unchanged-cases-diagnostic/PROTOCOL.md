# Diagnostic: the three complex cases Attempts 338 and 339 do not change, alone, at concurrency 4: E against F

Declared 2026-11-30T22:42:59Z, after /tmp/claude-0/c4s3 was analysed and before any run of this.

Why: in c4s3 (six cases, harness order) F's bi-two-hop-dataflow and bi-dataflow-optional-sinks have a higher p50 than
E's in four blocks of four (+91 ms and +130 ms pooled), although one request of either executes the same
instructions in both binaries (−0.9% and −0.2%). Two readings: the binary serves these cases slower under
concurrency, or the two cases the attempts shorten by 40% leave these with different company in a closed loop of a
fixed request count. This separates them: only the three cases whose work is the same in both binaries
(two-hop, degree, optional) are served, so the company is the same in both arms.

- Arms E (/tmp/claude-0/fix-bin/graphite-337b, 9d2df4e5…) and F (/tmp/claude-0/fix-bin/graphite-339, 9e4d84a1…),
  16 graphs (graphs16.tsv 2d7e95f0…), pressure.py of c4s3 with three cases: each once at concurrency 1, 2 a case at
  concurrency 4, then 60 a case at concurrency 4 in catalog order repeated (180 requests).
- Order E F F E F E E F: eight runs, 240 pressure samples per case and arm.
- Statistics, printed by analyze.py: per case and run p50 and p95; per case the pooled p50, p95; the interval
  verdict F against E with T = max(100 ms, 5%); the number of the four order-adjacent pairs in which F is above E;
  per run the pressure stage's wall and server CPU.
- Reading declared in advance: F within the tolerance of E for all three cases, and not above it in every pair, is
  the company; F above E in every pair for two-hop or optional is the binary, and is then a regression of these
  attempts to find.
