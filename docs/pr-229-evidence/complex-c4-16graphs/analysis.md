## The six complex queries at concurrency 4 over 16 graphs, four arms

runs 16 of 16; blocks [1, 2, 3, 4]; pressure samples per case and run [100]; failures: none; cases whose body hash differs between requests, runs or arms: none

### The pressure stage of a run (600 requests)

| Measure | A (base 70f908c) | A' (base copy) | B (2e68eda) | D (649ab7f) |
| --- | --- | --- | --- | --- |
| wall s: median (range) of the runs | 352.46 (344.81 to 360.17) | 348.32 (342.65 to 362.64) | 349.54 (347.21 to 368.40) | 332.06 (324.98 to 348.74) |
| server CPU s, user+system: median (range) of the runs | 1382.66 (1350.05 to 1410.83) | 1365.01 (1345.23 to 1425.55) | 1370.43 (1359.01 to 1445.37) | 1298.62 (1275.29 to 1371.18) |
| of it system s: median (range) of the runs | 204.97 (202.13 to 212.74) | 202.97 (201.11 to 207.41) | 203.16 (200.99 to 207.62) | 188.53 (186.34 to 199.60) |
| minor faults, millions: median (range) of the runs | 74.99 (74.94 to 75.66) | 74.26 (73.87 to 74.42) | 75.16 (74.78 to 75.50) | 70.22 (69.99 to 70.95) |
| highest RssAnon sampled, GiB: median (range) of the runs | 5.08 (4.93 to 5.27) | 5.20 (5.08 to 5.33) | 5.17 (5.11 to 5.35) | 5.48 (5.36 to 5.57) |
| VmHWM at the end, GiB: median (range) of the runs | 5.37 (5.21 to 5.55) | 5.49 (5.39 to 5.64) | 5.45 (5.38 to 5.62) | 5.78 (5.62 to 5.86) |

- wall s, A' against A, per block: +0.47% -0.28% -3.14% +0.68%; median +0.09%
- wall s, B against A, per block: +0.11% +0.78% -1.85% +2.29%; median +0.45%
- wall s, D against A, per block: -6.59% -5.75% -5.00% -3.17%; median -5.37%
- wall s, D against B, per block: -6.69% -6.48% -3.20% -5.34%; median -5.91%
- server CPU s, user+system, A' against A, per block: +0.24% -0.31% -2.84% +1.04%; median -0.03%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- server CPU s, user+system, B against A, per block: -0.13% +0.87% -1.84% +2.45%; median +0.37%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- server CPU s, user+system, D against A, per block: -7.18% -5.54% -4.98% -2.81%; median -5.26%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, D against B, per block: -7.06% -6.36% -3.19% -5.13%; median -5.74%; interval verdict at 5%: PASS, at 10%: PASS
- of it system s, A' against A, per block: -0.58% +0.17% -2.03% -2.51%; median -1.30%
- of it system s, B against A, per block: -1.09% +0.87% -2.09% -2.41%; median -1.59%
- of it system s, D against A, per block: -8.95% -7.53% -7.37% -6.18%; median -7.45%
- of it system s, D against B, per block: -7.95% -8.33% -5.39% -3.86%; median -6.67%
- minor faults, millions, A' against A, per block: -0.75% -0.82% -1.50% -1.93%; median -1.16%
- minor faults, millions, B against A, per block: -0.09% +0.75% +0.56% -1.17%; median +0.24%
- minor faults, millions, D against A, per block: -6.42% -6.22% -6.68% -6.23%; median -6.33%
- minor faults, millions, D against B, per block: -6.34% -6.91% -7.20% -5.12%; median -6.63%
- highest RssAnon sampled, GiB, A' against A, per block: +5.28% +1.24% +4.74% -2.30%; median +2.99%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- highest RssAnon sampled, GiB, B against A, per block: +4.30% -2.96% +4.71% +2.96%; median +3.63%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- highest RssAnon sampled, GiB, D against A, per block: +13.05% +1.80% +10.34% +5.21%; median +7.77%; interval verdict at 5%: INDETERMINATE, at 10%: INDETERMINATE
- highest RssAnon sampled, GiB, D against B, per block: +8.39% +4.90% +5.37% +2.19%; median +5.14%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, A' against A, per block: +5.57% +1.63% +4.32% -1.60%; median +2.98%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, B against A, per block: +3.82% -3.08% +4.36% +2.53%; median +3.18%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, D against A, per block: +12.40% +1.39% +10.83% +4.58%; median +7.71%; interval verdict at 5%: INDETERMINATE, at 10%: INDETERMINATE
- VmHWM at the end, GiB, D against B, per block: +8.27% +4.61% +6.20% +1.99%; median +5.41%; interval verdict at 5%: INDETERMINATE, at 10%: PASS

### Latency per case, pooled over the runs of an arm

| Case | Arm | p50 ms | p95 ms | p99 ms | min | max |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | A (base 70f908c) | 1547 | 1868 | 2013 | 1158 | 2102 |
| `bi-caller-dependency-rollup` | A' (base copy) | 1541 | 1907 | 2036 | 1159 | 2383 |
| `bi-caller-dependency-rollup` | B (2e68eda) | 1547 | 1904 | 2113 | 1185 | 2288 |
| `bi-caller-dependency-rollup` | D (649ab7f) | 1539 | 1895 | 2070 | 1136 | 2389 |
| `bi-global-target-support` | A (base 70f908c) | 1972 | 2343 | 2497 | 1437 | 2941 |
| `bi-global-target-support` | A' (base copy) | 1969 | 2348 | 2474 | 1544 | 3090 |
| `bi-global-target-support` | B (2e68eda) | 1955 | 2318 | 2529 | 1494 | 2809 |
| `bi-global-target-support` | D (649ab7f) | 1932 | 2352 | 2590 | 1430 | 2740 |
| `bi-two-hop-dataflow` | A (base 70f908c) | 1611 | 2034 | 2214 | 1082 | 2552 |
| `bi-two-hop-dataflow` | A' (base copy) | 1572 | 2030 | 2371 | 1113 | 2911 |
| `bi-two-hop-dataflow` | B (2e68eda) | 1566 | 1974 | 2252 | 1058 | 2499 |
| `bi-two-hop-dataflow` | D (649ab7f) | 1570 | 1997 | 2183 | 1075 | 2475 |
| `bi-dataflow-degree-histogram` | A (base 70f908c) | 2411 | 2937 | 3124 | 1769 | 3419 |
| `bi-dataflow-degree-histogram` | A' (base copy) | 2374 | 2826 | 3127 | 1775 | 3628 |
| `bi-dataflow-degree-histogram` | B (2e68eda) | 2435 | 2880 | 3142 | 1722 | 3414 |
| `bi-dataflow-degree-histogram` | D (649ab7f) | 2380 | 2832 | 2977 | 1771 | 3265 |
| `bi-dataflow-optional-sinks` | A (base 70f908c) | 4796 | 5373 | 5614 | 3887 | 6215 |
| `bi-dataflow-optional-sinks` | A' (base copy) | 4788 | 5370 | 5672 | 3720 | 5986 |
| `bi-dataflow-optional-sinks` | B (2e68eda) | 4837 | 5538 | 5843 | 3831 | 5878 |
| `bi-dataflow-optional-sinks` | D (649ab7f) | 4226 | 4789 | 5058 | 3338 | 5347 |
| `bi-dependency-co-use` | A (base 70f908c) | 1625 | 1958 | 2162 | 1192 | 2437 |
| `bi-dependency-co-use` | A' (base copy) | 1610 | 1971 | 2212 | 1200 | 2358 |
| `bi-dependency-co-use` | B (2e68eda) | 1604 | 1993 | 2223 | 1175 | 2612 |
| `bi-dependency-co-use` | D (649ab7f) | 1614 | 1961 | 2052 | 1177 | 2196 |

### p50 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p50 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 1571 1524 1542 1555 | 1562 1550 1482 1564 | PASS | 2/4 | -6 ms (-0.39%) |
| `bi-caller-dependency-rollup` | A → B (2e68eda) | 1571 1524 1542 1555 | 1547 1507 1525 1633 | INDETERMINATE | 1/4 | +0 ms (+0.02%) |
| `bi-caller-dependency-rollup` | A → D (649ab7f) | 1571 1524 1542 1555 | 1527 1500 1527 1631 | INDETERMINATE | 1/4 | -8 ms (-0.54%) |
| `bi-caller-dependency-rollup` | B → D (649ab7f) | 1547 1507 1525 1633 | 1527 1500 1527 1631 | INDETERMINATE | 1/4 | -9 ms (-0.55%) |
| `bi-global-target-support` | A → A' (base copy) | 1969 1920 1995 1989 | 1973 1899 1922 2034 | INDETERMINATE | 2/4 | -4 ms (-0.18%) |
| `bi-global-target-support` | A → B (2e68eda) | 1969 1920 1995 1989 | 1964 1907 1929 2004 | PASS | 1/4 | -17 ms (-0.85%) |
| `bi-global-target-support` | A → D (649ab7f) | 1969 1920 1995 1989 | 1890 1909 1948 2031 | INDETERMINATE | 1/4 | -40 ms (-2.03%) |
| `bi-global-target-support` | B → D (649ab7f) | 1964 1907 1929 2004 | 1890 1909 1948 2031 | INDETERMINATE | 3/4 | -23 ms (-1.19%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 1623 1571 1613 1601 | 1547 1547 1566 1633 | PASS | 1/4 | -38 ms (-2.39%) |
| `bi-two-hop-dataflow` | A → B (2e68eda) | 1623 1571 1613 1601 | 1505 1566 1547 1637 | PASS | 1/4 | -45 ms (-2.79%) |
| `bi-two-hop-dataflow` | A → D (649ab7f) | 1623 1571 1613 1601 | 1551 1546 1573 1624 | PASS | 1/4 | -41 ms (-2.52%) |
| `bi-two-hop-dataflow` | B → D (649ab7f) | 1505 1566 1547 1637 | 1551 1546 1573 1624 | INDETERMINATE | 2/4 | +4 ms (+0.27%) |
| `bi-dataflow-degree-histogram` | A → A' (base copy) | 2428 2315 2419 2489 | 2379 2332 2299 2467 | INDETERMINATE | 1/4 | -37 ms (-1.53%) |
| `bi-dataflow-degree-histogram` | A → B (2e68eda) | 2428 2315 2419 2489 | 2418 2404 2399 2521 | INDETERMINATE | 2/4 | +24 ms (+1.00%) |
| `bi-dataflow-degree-histogram` | A → D (649ab7f) | 2428 2315 2419 2489 | 2336 2301 2380 2479 | INDETERMINATE | 0/4 | -31 ms (-1.28%) |
| `bi-dataflow-degree-histogram` | B → D (649ab7f) | 2418 2404 2399 2521 | 2336 2301 2380 2479 | PASS | 0/4 | -55 ms (-2.26%) |
| `bi-dataflow-optional-sinks` | A → A' (base copy) | 4758 4708 4812 4934 | 4811 4703 4758 4910 | PASS | 1/4 | -9 ms (-0.18%) |
| `bi-dataflow-optional-sinks` | A → B (2e68eda) | 4758 4708 4812 4934 | 4855 4783 4742 4991 | INDETERMINATE | 3/4 | +40 ms (+0.84%) |
| `bi-dataflow-optional-sinks` | A → D (649ab7f) | 4758 4708 4812 4934 | 4108 4106 4258 4336 | PASS | 0/4 | -571 ms (-11.90%) |
| `bi-dataflow-optional-sinks` | B → D (649ab7f) | 4855 4783 4742 4991 | 4108 4106 4258 4336 | PASS | 0/4 | -611 ms (-12.63%) |
| `bi-dependency-co-use` | A → A' (base copy) | 1635 1589 1638 1642 | 1620 1576 1571 1677 | PASS | 1/4 | -16 ms (-0.96%) |
| `bi-dependency-co-use` | A → B (2e68eda) | 1635 1589 1638 1642 | 1573 1541 1597 1678 | PASS | 1/4 | -21 ms (-1.31%) |
| `bi-dependency-co-use` | A → D (649ab7f) | 1635 1589 1638 1642 | 1541 1570 1622 1706 | INDETERMINATE | 1/4 | -12 ms (-0.73%) |
| `bi-dependency-co-use` | B → D (649ab7f) | 1573 1541 1597 1678 | 1541 1570 1622 1706 | INDETERMINATE | 3/4 | +9 ms (+0.59%) |

### p95 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p95 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 1842 1837 1853 1918 | 1887 1785 1879 1973 | INDETERMINATE | 3/4 | +39 ms (+2.07%) |
| `bi-caller-dependency-rollup` | A → B (2e68eda) | 1842 1837 1853 1918 | 1856 1789 1848 2031 | INDETERMINATE | 2/4 | +37 ms (+1.95%) |
| `bi-caller-dependency-rollup` | A → D (649ab7f) | 1842 1837 1853 1918 | 1838 1733 1842 2005 | INDETERMINATE | 1/4 | +27 ms (+1.47%) |
| `bi-caller-dependency-rollup` | B → D (649ab7f) | 1856 1789 1848 2031 | 1838 1733 1842 2005 | INDETERMINATE | 0/4 | -9 ms (-0.48%) |
| `bi-global-target-support` | A → A' (base copy) | 2270 2208 2329 2433 | 2344 2199 2220 2438 | INDETERMINATE | 2/4 | +6 ms (+0.24%) |
| `bi-global-target-support` | A → B (2e68eda) | 2270 2208 2329 2433 | 2356 2181 2213 2427 | INDETERMINATE | 1/4 | -25 ms (-1.06%) |
| `bi-global-target-support` | A → D (649ab7f) | 2270 2208 2329 2433 | 2232 2261 2331 2466 | INDETERMINATE | 3/4 | +10 ms (+0.42%) |
| `bi-global-target-support` | B → D (649ab7f) | 2356 2181 2213 2427 | 2232 2261 2331 2466 | INDETERMINATE | 3/4 | +35 ms (+1.50%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 2033 1955 2005 2196 | 2030 1868 1855 2259 | INDETERMINATE | 1/4 | -4 ms (-0.18%) |
| `bi-two-hop-dataflow` | A → B (2e68eda) | 2033 1955 2005 2196 | 1974 1860 1880 2202 | INDETERMINATE | 1/4 | -61 ms (-2.98%) |
| `bi-two-hop-dataflow` | A → D (649ab7f) | 2033 1955 2005 2196 | 1871 1937 1966 2093 | INDETERMINATE | 0/4 | -37 ms (-1.81%) |
| `bi-two-hop-dataflow` | B → D (649ab7f) | 1974 1860 1880 2202 | 1871 1937 1966 2093 | INDETERMINATE | 2/4 | +24 ms (+1.20%) |
| `bi-dataflow-degree-histogram` | A → A' (base copy) | 2803 2821 2956 3002 | 2974 2745 2756 2892 | INDETERMINATE | 1/4 | -111 ms (-3.78%) |
| `bi-dataflow-degree-histogram` | A → B (2e68eda) | 2803 2821 2956 3002 | 2760 2740 2877 2988 | INDETERMINATE | 0/4 | -58 ms (-1.96%) |
| `bi-dataflow-degree-histogram` | A → D (649ab7f) | 2803 2821 2956 3002 | 2707 2669 2825 2910 | PASS | 0/4 | -105 ms (-3.58%) |
| `bi-dataflow-degree-histogram` | B → D (649ab7f) | 2760 2740 2877 2988 | 2707 2669 2825 2910 | INDETERMINATE | 0/4 | -47 ms (-1.65%) |
| `bi-dataflow-optional-sinks` | A → A' (base copy) | 5261 5266 5360 5553 | 5382 5150 5072 5561 | INDETERMINATE | 2/4 | -3 ms (-0.06%) |
| `bi-dataflow-optional-sinks` | A → B (2e68eda) | 5261 5266 5360 5553 | 5498 5399 5393 5839 | INDETERMINATE | 4/4 | +165 ms (+3.07%) |
| `bi-dataflow-optional-sinks` | A → D (649ab7f) | 5261 5266 5360 5553 | 4574 4441 4800 4920 | PASS | 0/4 | -584 ms (-10.87%) |
| `bi-dataflow-optional-sinks` | B → D (649ab7f) | 5498 5399 5393 5839 | 4574 4441 4800 4920 | PASS | 0/4 | -749 ms (-13.52%) |
| `bi-dependency-co-use` | A → A' (base copy) | 1921 1900 1918 2008 | 1891 1876 1873 2135 | INDETERMINATE | 1/4 | +13 ms (+0.65%) |
| `bi-dependency-co-use` | A → B (2e68eda) | 1921 1900 1918 2008 | 2039 1857 1976 2039 | INDETERMINATE | 3/4 | +35 ms (+1.77%) |
| `bi-dependency-co-use` | A → D (649ab7f) | 1921 1900 1918 2008 | 1829 1868 1924 2017 | INDETERMINATE | 2/4 | +2 ms (+0.12%) |
| `bi-dependency-co-use` | B → D (649ab7f) | 2039 1857 1976 2039 | 1829 1868 1924 2017 | INDETERMINATE | 1/4 | -32 ms (-1.62%) |
