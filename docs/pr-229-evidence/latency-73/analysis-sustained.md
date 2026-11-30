## Part II: sustained closed-loop load, concurrency 4

runs 18 of 18; blocks [1, 2, 3, 4, 5, 6]; cases 73; samples per case and run [500]; failures: none; cases whose body hash differs between runs: none

| Arm | requests/s | server CPU s | VmHWM MiB |
| --- | --- | --- | --- |
| A (base) | median 240.8, min 235.3, max 245.6 | median 547.19, min 538.69, max 559.87 | median 4969.4, min 4963.2, max 4974.6 |
| A' (base copy) | median 238.9, min 235.3, max 245.2 | median 549.34, min 538.35, max 558.95 | median 4978.0, min 4967.1, max 4985.9 |
| B (head 2e68eda) | median 244.3, min 239.5, max 247.0 | median 537.51, min 534.60, max 548.74 | median 4969.5, min 4961.8, max 4973.0 |
- requests/s, A' (base copy) / A per block: -0.14% -1.48% -0.36% +0.14% -0.04% -1.28%; median -0.25%
- requests/s, B (head 2e68eda) / A per block: +0.58% +2.00% +1.17% +0.86% +4.31% -0.56%; median +1.01%
- server CPU, A' (base copy) / A per block: -0.06% +0.37% +0.04% -0.51% -0.16% +0.74%; median -0.01%
- server CPU, B (head 2e68eda) / A per block: -0.76% -2.34% -1.32% -1.26% -3.94% +0.33%; median -1.29%
- VmHWM, A' (base copy) / A per block: +0.23% +0.20% +0.30% +0.08% +0.16% -0.09%; median +0.18%
- VmHWM, B (head 2e68eda) / A per block: -0.03% -0.15% -0.09% +0.03% +0.11% +0.01%; median -0.01%

### p50
- A' (base copy) against A: PASS 73, INDETERMINATE 0, FAIL 0 of 73; without tolerance: above the base of the same block in all six blocks 1, in none 0; pooled value higher in 52; pooled ratio over cases median +0.98%, min -2.34%, max +5.52%
- B (head 2e68eda) against A: PASS 73, INDETERMINATE 0, FAIL 0 of 73; without tolerance: above the base of the same block in all six blocks 0, in none 28; pooled value higher in 2; pooled ratio over cases median -3.92%, min -10.58%, max +1.18%

### p95
- A' (base copy) against A: PASS 73, INDETERMINATE 0, FAIL 0 of 73; without tolerance: above the base of the same block in all six blocks 1, in none 1; pooled value higher in 45; pooled ratio over cases median +1.05%, min -8.87%, max +11.75%
- B (head 2e68eda) against A: PASS 73, INDETERMINATE 0, FAIL 0 of 73; without tolerance: above the base of the same block in all six blocks 1, in none 4; pooled value higher in 23; pooled ratio over cases median -1.65%, min -9.43%, max +8.11%

### p99
- A' (base copy) against A: PASS 73, INDETERMINATE 0, FAIL 0 of 73; without tolerance: above the base of the same block in all six blocks 2, in none 2; pooled value higher in 38; pooled ratio over cases median +0.20%, min -17.26%, max +18.62%
- B (head 2e68eda) against A: PASS 73, INDETERMINATE 0, FAIL 0 of 73; without tolerance: above the base of the same block in all six blocks 0, in none 4; pooled value higher in 30; pooled ratio over cases median -1.86%, min -16.04%, max +34.18%

### Pooled quantiles (3,000 samples per case and arm), cases whose base p50 is 50 ms or more, and the two named cases

| Case | A p50 | A' p50 | B p50 | A p95 | A' p95 | B p95 | A p99 | A' p99 | B p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `schema-relationship-histogram` | 133.8 | 134.3 | 132.7 | 249.0 | 248.7 | 243.4 | 286.8 | 294.0 | 277.1 |
| `shape-count-traversal` | 133.2 | 132.9 | 130.8 | 252.6 | 254.3 | 248.5 | 290.0 | 301.6 | 284.1 |
| `shape-group-count` | 146.8 | 148.2 | 145.3 | 220.3 | 222.8 | 221.7 | 257.6 | 276.8 | 258.7 |
| `shape-with-aggregate` | 150.2 | 152.0 | 148.8 | 224.8 | 224.7 | 220.9 | 262.0 | 264.8 | 261.3 |
