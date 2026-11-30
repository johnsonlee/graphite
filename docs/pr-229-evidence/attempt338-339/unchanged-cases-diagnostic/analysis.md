runs 8; failed requests 0; body hashes per case over all runs: {'bi-two-hop-dataflow': 1, 'bi-dataflow-degree-histogram': 1, 'bi-dataflow-optional-sinks': 1}

| Run | wall s | server CPU s | `bi-two-hop-dataflow` p50 / p95 | `bi-dataflow-degree-histogram` p50 / p95 | `bi-dataflow-optional-sinks` p50 / p95 |
| --- | ---: | ---: | --- | --- | --- |
| r1-E | 117.6 | 455.8 | 1351 / 1696 | 2373 / 2772 | 4023 / 4382 |
| r2-F | 120.7 | 467.4 | 1380 / 1772 | 2426 / 2871 | 4097 / 4578 |
| r3-F | 116.2 | 452.0 | 1396 / 1666 | 2328 / 2706 | 3984 / 4319 |
| r4-E | 121.6 | 470.1 | 1409 / 1731 | 2470 / 2939 | 4143 / 4523 |
| r5-F | 118.1 | 457.7 | 1384 / 1746 | 2324 / 2685 | 4034 / 4381 |
| r6-E | 115.3 | 445.7 | 1325 / 1637 | 2357 / 2625 | 3895 / 4301 |
| r7-E | 118.6 | 460.3 | 1378 / 1844 | 2390 / 2846 | 4019 / 4517 |
| r8-F | 114.1 | 443.7 | 1356 / 1690 | 2280 / 2618 | 3898 / 4238 |

- `bi-two-hop-dataflow` p50: E runs 1351 1409 1325 1378; F runs 1380 1396 1384 1356; F against E PASS; pairs with F above E 2/4; pooled 1355 → 1380 ms (+25, +1.87%)
- `bi-two-hop-dataflow` p95: E runs 1696 1731 1637 1844; F runs 1772 1666 1746 1690; F against E INDETERMINATE; pairs with F above E 2/4; pooled 1746 → 1723 ms (-23, -1.30%)
- `bi-dataflow-degree-histogram` p50: E runs 2373 2470 2357 2390; F runs 2426 2328 2324 2280; F against E PASS; pairs with F above E 1/4; pooled 2407 → 2333 ms (-74, -3.07%)
- `bi-dataflow-degree-histogram` p95: E runs 2772 2939 2625 2846; F runs 2871 2706 2685 2618; F against E INDETERMINATE; pairs with F above E 2/4; pooled 2835 → 2732 ms (-103, -3.62%)
- `bi-dataflow-optional-sinks` p50: E runs 4023 4143 3895 4019; F runs 4097 3984 4034 3898; F against E INDETERMINATE; pairs with F above E 2/4; pooled 4000 → 3989 ms (-11, -0.29%)
- `bi-dataflow-optional-sinks` p95: E runs 4382 4523 4301 4517; F runs 4578 4319 4381 4238; F against E INDETERMINATE; pairs with F above E 2/4; pooled 4496 → 4513 ms (+17, +0.37%)
- pressure stage wall s: E median 118.1 (115.3 to 121.6), F median 117.2 (114.1 to 120.7), -0.78%
- pressure stage server CPU s: E median 458.0 (445.7 to 470.1), F median 454.8 (443.7 to 467.4), -0.70%
