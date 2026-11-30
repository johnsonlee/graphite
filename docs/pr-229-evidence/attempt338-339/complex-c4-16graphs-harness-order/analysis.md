## The six complex queries at concurrency 4 over 16 graphs, four arms, the harness's request order

runs 16 of 16; blocks [1, 2, 3, 4]; pressure samples per case and run [100]; failures: none; cases whose body hash differs between requests, runs or arms: none

### The pressure stage of a run (600 requests)

| Measure | A (base 70f908c) | A' (base copy) | E (10c6474, Attempt337) | F (Attempt339) |
| --- | --- | --- | --- | --- |
| wall s: median (range) of the runs | 348.07 (334.41 to 353.59) | 343.71 (339.61 to 350.30) | 308.38 (303.46 to 310.31) | 289.42 (285.86 to 299.65) |
| server CPU s, user+system: median (range) of the runs | 1357.85 (1309.64 to 1375.06) | 1342.06 (1326.54 to 1366.09) | 1202.57 (1182.30 to 1213.89) | 1125.06 (1117.55 to 1166.69) |
| of it system s: median (range) of the runs | 203.38 (197.06 to 210.00) | 200.13 (197.08 to 204.96) | 175.73 (172.19 to 178.73) | 181.12 (176.47 to 185.12) |
| minor faults, millions: median (range) of the runs | 72.53 (72.30 to 72.98) | 72.70 (72.37 to 73.10) | 66.87 (66.31 to 67.07) | 66.99 (66.89 to 67.62) |
| highest RssAnon sampled, GiB: median (range) of the runs | 4.38 (4.19 to 4.48) | 4.44 (4.36 to 4.45) | 4.25 (4.15 to 4.39) | 4.42 (4.36 to 4.44) |
| VmHWM at the end, GiB: median (range) of the runs | 4.66 (4.46 to 4.75) | 4.71 (4.65 to 4.74) | 4.58 (4.43 to 4.66) | 4.70 (4.61 to 4.72) |

- wall s, A' against A, per block: -0.93% -1.70% -0.80% +1.55%; median -0.87%
- wall s, E against A, per block: -13.00% -11.05% -12.96% -7.21%; median -12.00%
- wall s, F against A, per block: -18.17% -16.70% -14.05% -14.52%; median -15.61%
- wall s, F against E, per block: -5.95% -6.35% -1.26% -7.88%; median -6.15%
- server CPU s, user+system, A' against A, per block: -0.65% -1.83% -0.49% +1.29%; median -0.57%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, E against A, per block: -12.68% -11.36% -12.87% -7.31%; median -12.02%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, F against A, per block: -18.15% -17.23% -14.02% -14.67%; median -15.95%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, F against E, per block: -6.26% -6.63% -1.32% -7.94%; median -6.45%; interval verdict at 5%: PASS, at 10%: PASS
- of it system s, A' against A, per block: -2.40% -2.91% -0.73% +0.46%; median -1.57%
- of it system s, E against A, per block: -15.36% -11.95% -14.76% -12.62%; median -13.69%
- of it system s, F against A, per block: -14.05% -10.47% -9.16% -10.45%; median -10.46%
- of it system s, F against E, per block: +1.55% +1.68% +6.57% +2.49%; median +2.08%
- minor faults, millions, A' against A, per block: +0.38% +0.22% +0.16% -0.05%; median +0.19%
- minor faults, millions, E against A, per block: -8.22% -7.24% -9.14% -7.39%; median -7.80%
- minor faults, millions, F against A, per block: -7.79% -7.35% -7.35% -7.62%; median -7.49%
- minor faults, millions, F against E, per block: +0.46% -0.12% +1.97% -0.25%; median +0.17%
- highest RssAnon sampled, GiB, A' against A, per block: +6.12% +1.01% +1.60% -2.74%; median +1.31%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- highest RssAnon sampled, GiB, E against A, per block: +4.67% -2.97% -4.84% -5.67%; median -3.90%; interval verdict at 5%: PASS, at 10%: PASS
- highest RssAnon sampled, GiB, F against A, per block: +5.23% +0.37% +1.73% -2.72%; median +1.05%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- highest RssAnon sampled, GiB, F against E, per block: +0.54% +3.44% +6.90% +3.13%; median +3.28%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, A' against A, per block: +6.34% +0.69% +1.52% -2.09%; median +1.10%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, E against A, per block: +4.48% -1.84% -4.12% -4.10%; median -2.97%; interval verdict at 5%: PASS, at 10%: PASS
- VmHWM at the end, GiB, F against A, per block: +4.87% +0.71% +2.12% -2.91%; median +1.42%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, F against E, per block: +0.37% +2.60% +6.51% +1.24%; median +1.92%; interval verdict at 5%: INDETERMINATE, at 10%: PASS

### Latency per case, pooled over the runs of an arm

| Case | Arm | p50 ms | p95 ms | p99 ms | min | max |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | A (base 70f908c) | 1524 | 1726 | 1821 | 1200 | 2053 |
| `bi-caller-dependency-rollup` | A' (base copy) | 1529 | 1748 | 1862 | 1154 | 1961 |
| `bi-caller-dependency-rollup` | E (10c6474, Attempt337) | 1407 | 1625 | 1724 | 1089 | 2071 |
| `bi-caller-dependency-rollup` | F (Attempt339) | 1074 | 1261 | 1394 | 845 | 1569 |
| `bi-global-target-support` | A (base 70f908c) | 1872 | 2130 | 2201 | 1470 | 2333 |
| `bi-global-target-support` | A' (base copy) | 1873 | 2126 | 2195 | 1489 | 2341 |
| `bi-global-target-support` | E (10c6474, Attempt337) | 1787 | 2096 | 2276 | 1399 | 2417 |
| `bi-global-target-support` | F (Attempt339) | 1308 | 1524 | 1652 | 1000 | 1862 |
| `bi-two-hop-dataflow` | A (base 70f908c) | 1460 | 1707 | 1803 | 1064 | 1894 |
| `bi-two-hop-dataflow` | A' (base copy) | 1444 | 1743 | 1841 | 1056 | 1900 |
| `bi-two-hop-dataflow` | E (10c6474, Attempt337) | 1326 | 1641 | 1768 | 921 | 1903 |
| `bi-two-hop-dataflow` | F (Attempt339) | 1417 | 1704 | 1913 | 943 | 2041 |
| `bi-dataflow-degree-histogram` | A (base 70f908c) | 2439 | 2747 | 2917 | 1899 | 3112 |
| `bi-dataflow-degree-histogram` | A' (base copy) | 2445 | 2732 | 2882 | 1679 | 2956 |
| `bi-dataflow-degree-histogram` | E (10c6474, Attempt337) | 2264 | 2550 | 2698 | 1797 | 2814 |
| `bi-dataflow-degree-histogram` | F (Attempt339) | 2236 | 2538 | 2713 | 1675 | 2931 |
| `bi-dataflow-optional-sinks` | A (base 70f908c) | 4726 | 5138 | 5449 | 3605 | 6058 |
| `bi-dataflow-optional-sinks` | A' (base copy) | 4707 | 5111 | 5340 | 3851 | 5411 |
| `bi-dataflow-optional-sinks` | E (10c6474, Attempt337) | 3789 | 4201 | 4415 | 3043 | 4614 |
| `bi-dataflow-optional-sinks` | F (Attempt339) | 3920 | 4339 | 4619 | 3182 | 4670 |
| `bi-dependency-co-use` | A (base 70f908c) | 1728 | 1971 | 2126 | 1362 | 2187 |
| `bi-dependency-co-use` | A' (base copy) | 1724 | 1985 | 2110 | 1325 | 2185 |
| `bi-dependency-co-use` | E (10c6474, Attempt337) | 1632 | 1887 | 2053 | 1198 | 2150 |
| `bi-dependency-co-use` | F (Attempt339) | 1597 | 1839 | 1996 | 1145 | 2108 |

### p50 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p50 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 1555 1525 1494 1494 | 1551 1523 1540 1497 | PASS | 2/4 | +4 ms (+0.29%) |
| `bi-caller-dependency-rollup` | A → E (10c6474, Attempt337) | 1555 1525 1494 1494 | 1409 1409 1400 1402 | PASS | 0/4 | -117 ms (-7.69%) |
| `bi-caller-dependency-rollup` | A → F (Attempt339) | 1555 1525 1494 1494 | 1076 1077 1082 1051 | PASS | 0/4 | -450 ms (-29.51%) |
| `bi-caller-dependency-rollup` | E → F (Attempt339) | 1409 1409 1400 1402 | 1076 1077 1082 1051 | PASS | 0/4 | -333 ms (-23.64%) |
| `bi-global-target-support` | A → A' (base copy) | 1908 1903 1885 1811 | 1906 1853 1881 1854 | PASS | 1/4 | +1 ms (+0.07%) |
| `bi-global-target-support` | A → E (10c6474, Attempt337) | 1908 1903 1885 1811 | 1780 1789 1751 1820 | PASS | 1/4 | -85 ms (-4.54%) |
| `bi-global-target-support` | A → F (Attempt339) | 1908 1903 1885 1811 | 1299 1303 1331 1302 | PASS | 0/4 | -564 ms (-30.12%) |
| `bi-global-target-support` | E → F (Attempt339) | 1780 1789 1751 1820 | 1299 1303 1331 1302 | PASS | 0/4 | -479 ms (-26.80%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 1468 1469 1492 1403 | 1482 1409 1458 1409 | PASS | 2/4 | -16 ms (-1.07%) |
| `bi-two-hop-dataflow` | A → E (10c6474, Attempt337) | 1468 1469 1492 1403 | 1320 1358 1275 1366 | PASS | 0/4 | -133 ms (-9.14%) |
| `bi-two-hop-dataflow` | A → F (Attempt339) | 1468 1469 1492 1403 | 1412 1373 1462 1391 | PASS | 0/4 | -42 ms (-2.90%) |
| `bi-two-hop-dataflow` | E → F (Attempt339) | 1320 1358 1275 1366 | 1412 1373 1462 1391 | INDETERMINATE | 4/4 | +91 ms (+6.87%) |
| `bi-dataflow-degree-histogram` | A → A' (base copy) | 2476 2460 2452 2390 | 2467 2440 2444 2417 | PASS | 1/4 | +6 ms (+0.25%) |
| `bi-dataflow-degree-histogram` | A → E (10c6474, Attempt337) | 2476 2460 2452 2390 | 2253 2272 2246 2297 | PASS | 0/4 | -175 ms (-7.17%) |
| `bi-dataflow-degree-histogram` | A → F (Attempt339) | 2476 2460 2452 2390 | 2241 2216 2294 2202 | PASS | 0/4 | -203 ms (-8.31%) |
| `bi-dataflow-degree-histogram` | E → F (Attempt339) | 2253 2272 2246 2297 | 2241 2216 2294 2202 | PASS | 1/4 | -28 ms (-1.22%) |
| `bi-dataflow-optional-sinks` | A → A' (base copy) | 4847 4719 4764 4578 | 4748 4701 4711 4671 | PASS | 1/4 | -19 ms (-0.40%) |
| `bi-dataflow-optional-sinks` | A → E (10c6474, Attempt337) | 4847 4719 4764 4578 | 3804 3794 3755 3824 | PASS | 0/4 | -936 ms (-19.81%) |
| `bi-dataflow-optional-sinks` | A → F (Attempt339) | 4847 4719 4764 4578 | 3911 3901 4039 3869 | PASS | 0/4 | -806 ms (-17.05%) |
| `bi-dataflow-optional-sinks` | E → F (Attempt339) | 3804 3794 3755 3824 | 3911 3901 4039 3869 | INDETERMINATE | 4/4 | +130 ms (+3.43%) |
| `bi-dependency-co-use` | A → A' (base copy) | 1737 1748 1757 1669 | 1760 1718 1714 1681 | PASS | 2/4 | -4 ms (-0.22%) |
| `bi-dependency-co-use` | A → E (10c6474, Attempt337) | 1737 1748 1757 1669 | 1623 1641 1620 1611 | PASS | 0/4 | -96 ms (-5.57%) |
| `bi-dependency-co-use` | A → F (Attempt339) | 1737 1748 1757 1669 | 1607 1560 1621 1574 | PASS | 0/4 | -131 ms (-7.56%) |
| `bi-dependency-co-use` | E → F (Attempt339) | 1623 1641 1620 1611 | 1607 1560 1621 1574 | PASS | 1/4 | -34 ms (-2.11%) |

### p95 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p95 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 1736 1726 1720 1648 | 1790 1694 1775 1672 | INDETERMINATE | 3/4 | +23 ms (+1.31%) |
| `bi-caller-dependency-rollup` | A → E (10c6474, Attempt337) | 1736 1726 1720 1648 | 1625 1601 1617 1636 | PASS | 0/4 | -101 ms (-5.86%) |
| `bi-caller-dependency-rollup` | A → F (Attempt339) | 1736 1726 1720 1648 | 1249 1201 1337 1260 | PASS | 0/4 | -465 ms (-26.96%) |
| `bi-caller-dependency-rollup` | E → F (Attempt339) | 1625 1601 1617 1636 | 1249 1201 1337 1260 | PASS | 0/4 | -364 ms (-22.41%) |
| `bi-global-target-support` | A → A' (base copy) | 2158 2160 2106 2072 | 2155 2054 2131 2102 | PASS | 2/4 | -4 ms (-0.20%) |
| `bi-global-target-support` | A → E (10c6474, Attempt337) | 2158 2160 2106 2072 | 2096 2103 1993 2118 | PASS | 1/4 | -34 ms (-1.62%) |
| `bi-global-target-support` | A → F (Attempt339) | 2158 2160 2106 2072 | 1497 1475 1586 1506 | PASS | 0/4 | -606 ms (-28.44%) |
| `bi-global-target-support` | E → F (Attempt339) | 2096 2103 1993 2118 | 1497 1475 1586 1506 | PASS | 0/4 | -571 ms (-27.26%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 1760 1669 1744 1645 | 1756 1660 1766 1668 | INDETERMINATE | 2/4 | +36 ms (+2.10%) |
| `bi-two-hop-dataflow` | A → E (10c6474, Attempt337) | 1760 1669 1744 1645 | 1636 1641 1506 1698 | PASS | 1/4 | -66 ms (-3.85%) |
| `bi-two-hop-dataflow` | A → F (Attempt339) | 1760 1669 1744 1645 | 1657 1654 1752 1722 | INDETERMINATE | 2/4 | -3 ms (-0.18%) |
| `bi-two-hop-dataflow` | E → F (Attempt339) | 1636 1641 1506 1698 | 1657 1654 1752 1722 | INDETERMINATE | 4/4 | +63 ms (+3.82%) |
| `bi-dataflow-degree-histogram` | A → A' (base copy) | 2833 2698 2761 2601 | 2775 2732 2701 2640 | INDETERMINATE | 2/4 | -15 ms (-0.54%) |
| `bi-dataflow-degree-histogram` | A → E (10c6474, Attempt337) | 2833 2698 2761 2601 | 2588 2563 2479 2547 | PASS | 0/4 | -197 ms (-7.18%) |
| `bi-dataflow-degree-histogram` | A → F (Attempt339) | 2833 2698 2761 2601 | 2442 2469 2654 2508 | PASS | 0/4 | -209 ms (-7.60%) |
| `bi-dataflow-degree-histogram` | E → F (Attempt339) | 2588 2563 2479 2547 | 2442 2469 2654 2508 | INDETERMINATE | 1/4 | -11 ms (-0.45%) |
| `bi-dataflow-optional-sinks` | A → A' (base copy) | 5333 5120 5086 5015 | 5271 4971 5203 5066 | INDETERMINATE | 2/4 | -27 ms (-0.52%) |
| `bi-dataflow-optional-sinks` | A → E (10c6474, Attempt337) | 5333 5120 5086 5015 | 4259 4182 4159 4180 | PASS | 0/4 | -936 ms (-18.22%) |
| `bi-dataflow-optional-sinks` | A → F (Attempt339) | 5333 5120 5086 5015 | 4223 4208 4468 4203 | PASS | 0/4 | -798 ms (-15.53%) |
| `bi-dataflow-optional-sinks` | E → F (Attempt339) | 4259 4182 4159 4180 | 4223 4208 4468 4203 | INDETERMINATE | 3/4 | +138 ms (+3.29%) |
| `bi-dependency-co-use` | A → A' (base copy) | 2053 1959 2002 1866 | 2042 1977 1934 1867 | INDETERMINATE | 2/4 | +14 ms (+0.69%) |
| `bi-dependency-co-use` | A → E (10c6474, Attempt337) | 2053 1959 2002 1866 | 1855 1855 1897 1902 | PASS | 1/4 | -84 ms (-4.27%) |
| `bi-dependency-co-use` | A → F (Attempt339) | 2053 1959 2002 1866 | 1831 1763 1894 1785 | PASS | 0/4 | -132 ms (-6.69%) |
| `bi-dependency-co-use` | E → F (Attempt339) | 1855 1855 1897 1902 | 1831 1763 1894 1785 | PASS | 0/4 | -48 ms (-2.53%) |

### The same position of the queue in two arms of a block

The queue is the same sequence in every run (the six cases in catalog order, 100 times), so the k-th request of a case in one arm has a counterpart in another. Per block: positions of 100 at which the second arm's request took longer, and the median of the paired differences in ms.

| Case | pair | block 1 | block 2 | block 3 | block 4 |
| --- | --- | --- | --- | --- | --- |
| `bi-caller-dependency-rollup` | A→C | 50 of 100, -8 | 45 of 100, -23 | 52 of 100, +7 | 57 of 100, +11 |
| `bi-caller-dependency-rollup` | A→E | 17 of 100, -142 | 20 of 100, -147 | 25 of 100, -100 | 36 of 100, -83 |
| `bi-caller-dependency-rollup` | A→F | 0 of 100, -485 | 0 of 100, -464 | 2 of 100, -418 | 0 of 100, -425 |
| `bi-caller-dependency-rollup` | E→F | 2 of 100, -352 | 0 of 100, -333 | 7 of 100, -321 | 3 of 100, -330 |
| `bi-global-target-support` | A→C | 52 of 100, +7 | 40 of 100, -58 | 48 of 100, -10 | 59 of 100, +42 |
| `bi-global-target-support` | A→E | 23 of 100, -164 | 34 of 100, -106 | 30 of 100, -142 | 52 of 100, +13 |
| `bi-global-target-support` | A→F | 0 of 100, -601 | 1 of 100, -601 | 0 of 100, -557 | 0 of 100, -517 |
| `bi-global-target-support` | E→F | 0 of 100, -493 | 1 of 100, -480 | 2 of 100, -414 | 1 of 100, -561 |
| `bi-two-hop-dataflow` | A→C | 49 of 100, -7 | 41 of 100, -37 | 39 of 100, -38 | 54 of 100, +21 |
| `bi-two-hop-dataflow` | A→E | 25 of 100, -196 | 30 of 100, -122 | 13 of 100, -215 | 43 of 100, -33 |
| `bi-two-hop-dataflow` | A→F | 36 of 100, -98 | 35 of 100, -88 | 50 of 100, +1 | 45 of 100, -18 |
| `bi-two-hop-dataflow` | E→F | 61 of 100, +69 | 50 of 100, -2 | 83 of 100, +198 | 60 of 100, +70 |
| `bi-dataflow-degree-histogram` | A→C | 43 of 100, -37 | 48 of 100, -14 | 45 of 100, -72 | 58 of 100, +48 |
| `bi-dataflow-degree-histogram` | A→E | 17 of 100, -213 | 21 of 100, -166 | 13 of 100, -180 | 34 of 100, -94 |
| `bi-dataflow-degree-histogram` | A→F | 12 of 100, -269 | 15 of 100, -222 | 31 of 100, -174 | 24 of 100, -183 |
| `bi-dataflow-degree-histogram` | E→F | 46 of 100, -41 | 40 of 100, -51 | 60 of 100, +44 | 36 of 100, -98 |
| `bi-dataflow-optional-sinks` | A→C | 38 of 100, -129 | 40 of 100, -102 | 54 of 100, +14 | 59 of 100, +93 |
| `bi-dataflow-optional-sinks` | A→E | 1 of 100, -1018 | 0 of 100, -895 | 0 of 100, -985 | 2 of 100, -760 |
| `bi-dataflow-optional-sinks` | A→F | 1 of 100, -918 | 1 of 100, -787 | 3 of 100, -731 | 2 of 100, -729 |
| `bi-dataflow-optional-sinks` | E→F | 55 of 100, +51 | 64 of 100, +110 | 79 of 100, +289 | 56 of 100, +37 |
| `bi-dependency-co-use` | A→C | 50 of 100, +5 | 38 of 100, -49 | 46 of 100, -11 | 59 of 100, +38 |
| `bi-dependency-co-use` | A→E | 29 of 100, -145 | 28 of 100, -110 | 29 of 100, -131 | 42 of 100, -41 |
| `bi-dependency-co-use` | A→F | 16 of 100, -162 | 19 of 100, -192 | 31 of 100, -120 | 27 of 100, -97 |
| `bi-dependency-co-use` | E→F | 47 of 100, -11 | 40 of 100, -65 | 50 of 100, +0 | 39 of 100, -61 |
