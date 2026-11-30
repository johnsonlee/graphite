## Part I: isolated, interleaved

### X = A (base), Y = B (head 2e68eda): 73 cases, [100] rounds each
- median higher for Y in 11 of 73 cases; p95 higher for Y in 25; median paired difference above 0 in 12; above max(1 ms, 2% of X's median) in 0; below -max(1 ms, 2%) in 0
- ratio of medians Y/X over the cases: median -2.31%, min -12.00%, max +14.81%
- sum of the case medians: X 511.3 ms, Y 503.4 ms (-1.54%); server CPU over all recorded requests: X 106.33 s, Y 105.08 s (-1.18%)
- body hashes: equal in every case; non-200: none

| Case | X median ms | Y median ms | X p95 | Y p95 | median paired Y−X ms | rounds Y slower | X CPU s | Y CPU s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `shape-group-count` | 111.29 | 109.09 | 128.58 | 132.24 | -0.77 | 47/100 | 10.81 | 10.89 |
| `shape-with-aggregate` | 113.42 | 110.81 | 140.53 | 142.09 | -0.91 | 49/100 | 11.39 | 11.09 |

Rows: the two named cases, then every case whose median paired difference is beyond max(1 ms, 2% of X's median) in either direction (0 cases).

### X = A (base), Y = A' (base copy, control): 73 cases, [100] rounds each
- median higher for Y in 27 of 73 cases; p95 higher for Y in 33; median paired difference above 0 in 29; above max(1 ms, 2% of X's median) in 0; below -max(1 ms, 2%) in 0
- ratio of medians Y/X over the cases: median -0.80%, min -10.09%, max +9.25%
- sum of the case medians: X 513.2 ms, Y 508.8 ms (-0.86%); server CPU over all recorded requests: X 106.70 s, Y 106.33 s (-0.35%)
- body hashes: equal in every case; non-200: none

| Case | X median ms | Y median ms | X p95 | Y p95 | median paired Y−X ms | rounds Y slower | X CPU s | Y CPU s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `shape-group-count` | 109.87 | 108.54 | 130.12 | 128.67 | -1.43 | 49/100 | 10.74 | 10.83 |
| `shape-with-aggregate` | 112.52 | 110.17 | 130.81 | 129.38 | -1.88 | 46/100 | 11.14 | 10.92 |

Rows: the two named cases, then every case whose median paired difference is beyond max(1 ms, 2% of X's median) in either direction (0 cases).
