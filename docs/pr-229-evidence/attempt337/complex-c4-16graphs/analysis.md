## The six complex queries at concurrency 4 over 16 graphs, four arms

runs 16 of 16; blocks [1, 2, 3, 4]; pressure samples per case and run [100]; failures: none; cases whose body hash differs between requests, runs or arms: none

### The pressure stage of a run (600 requests)

| Measure | A (base 70f908c) | A' (base copy) | D (649ab7f) | E (Attempt337) |
| --- | --- | --- | --- | --- |
| wall s: median (range) of the runs | 363.36 (360.84 to 373.61) | 364.52 (357.74 to 371.14) | 347.88 (342.92 to 357.97) | 315.90 (311.48 to 331.36) |
| server CPU s, user+system: median (range) of the runs | 1422.06 (1407.34 to 1460.17) | 1422.13 (1397.48 to 1454.12) | 1358.80 (1341.34 to 1401.95) | 1233.52 (1219.57 to 1293.44) |
| of it system s: median (range) of the runs | 212.93 (209.39 to 220.01) | 211.92 (205.15 to 216.98) | 197.69 (192.97 to 200.88) | 185.09 (173.74 to 194.08) |
| minor faults, millions: median (range) of the runs | 75.28 (74.82 to 75.64) | 75.12 (73.62 to 75.59) | 70.25 (69.74 to 70.67) | 69.01 (68.29 to 69.41) |
| highest RssAnon sampled, GiB: median (range) of the runs | 5.12 (4.87 to 5.35) | 5.18 (4.90 to 5.47) | 5.02 (4.74 to 5.18) | 5.07 (4.85 to 5.28) |
| VmHWM at the end, GiB: median (range) of the runs | 5.41 (5.17 to 5.63) | 5.45 (5.18 to 5.79) | 5.29 (5.01 to 5.44) | 5.38 (5.15 to 5.54) |

- wall s, A' against A, per block: -0.66% +1.64% -1.99% +0.15%; median -0.26%
- wall s, D against A, per block: -4.19% -3.19% -6.05% -4.23%; median -4.21%
- wall s, E against A, per block: -11.31% -13.76% -14.66% -11.36%; median -12.56%
- wall s, E against D, per block: -7.43% -10.92% -9.17% -7.44%; median -8.31%
- server CPU s, user+system, A' against A, per block: -0.41% +1.41% -2.17% +0.09%; median -0.16%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, D against A, per block: -3.99% -3.37% -6.10% -4.10%; median -4.04%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, E against A, per block: -11.42% -13.78% -14.62% -11.44%; median -12.61%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, E against D, per block: -7.74% -10.77% -9.08% -7.65%; median -8.41%; interval verdict at 5%: PASS, at 10%: PASS
- of it system s, A' against A, per block: -1.38% -0.30% -3.19% +0.54%; median -0.84%
- of it system s, D against A, per block: -9.08% -6.10% -8.94% -6.70%; median -7.82%
- of it system s, E against A, per block: -11.79% -14.29% -18.01% -10.78%; median -13.04%
- of it system s, E against D, per block: -2.97% -8.72% -9.97% -4.37%; median -6.54%
- minor faults, millions, A' against A, per block: -0.90% -0.39% -1.81% +1.03%; median -0.64%
- minor faults, millions, D against A, per block: -6.56% -6.75% -6.60% -6.80%; median -6.67%
- minor faults, millions, E against A, per block: -8.38% -9.64% -8.36% -7.24%; median -8.37%
- minor faults, millions, E against D, per block: -1.94% -3.10% -1.89% -0.47%; median -1.91%
- highest RssAnon sampled, GiB, A' against A, per block: +2.21% -0.94% +0.53% +3.31%; median +1.37%; interval verdict at 5%: INDETERMINATE, at 10%: INDETERMINATE
- highest RssAnon sampled, GiB, D against A, per block: -4.69% +1.34% -2.57% -3.64%; median -3.11%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- highest RssAnon sampled, GiB, E against A, per block: -4.30% -5.29% +3.28% +2.97%; median -0.66%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- highest RssAnon sampled, GiB, E against D, per block: +0.41% -6.54% +6.01% +6.86%; median +3.21%; interval verdict at 5%: INDETERMINATE, at 10%: INDETERMINATE
- VmHWM at the end, GiB, A' against A, per block: +2.67% -2.00% +0.24% +3.18%; median +1.46%; interval verdict at 5%: INDETERMINATE, at 10%: INDETERMINATE
- VmHWM at the end, GiB, D against A, per block: -4.49% +0.04% -3.02% -3.46%; median -3.24%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, E against A, per block: -3.84% -5.30% +3.42% +2.89%; median -0.48%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM at the end, GiB, E against D, per block: +0.68% -5.34% +6.64% +6.58%; median +3.63%; interval verdict at 5%: INDETERMINATE, at 10%: INDETERMINATE

### Latency per case, pooled over the runs of an arm

| Case | Arm | p50 ms | p95 ms | p99 ms | min | max |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | A (base 70f908c) | 1594 | 1920 | 2065 | 1282 | 2184 |
| `bi-caller-dependency-rollup` | A' (base copy) | 1601 | 1905 | 2064 | 1311 | 2191 |
| `bi-caller-dependency-rollup` | D (649ab7f) | 1593 | 1892 | 2046 | 1208 | 2488 |
| `bi-caller-dependency-rollup` | E (Attempt337) | 1468 | 1769 | 1911 | 1112 | 2116 |
| `bi-global-target-support` | A (base 70f908c) | 2017 | 2386 | 2648 | 1645 | 2722 |
| `bi-global-target-support` | A' (base copy) | 2027 | 2369 | 2512 | 1650 | 2778 |
| `bi-global-target-support` | D (649ab7f) | 2022 | 2379 | 2510 | 1562 | 2618 |
| `bi-global-target-support` | E (Attempt337) | 1851 | 2154 | 2275 | 1458 | 2474 |
| `bi-two-hop-dataflow` | A (base 70f908c) | 1631 | 2006 | 2182 | 1148 | 2642 |
| `bi-two-hop-dataflow` | A' (base copy) | 1640 | 1980 | 2083 | 1208 | 2232 |
| `bi-two-hop-dataflow` | D (649ab7f) | 1606 | 1952 | 2196 | 1077 | 2338 |
| `bi-two-hop-dataflow` | E (Attempt337) | 1370 | 1750 | 1845 | 977 | 1927 |
| `bi-dataflow-degree-histogram` | A (base 70f908c) | 2488 | 2924 | 3126 | 1796 | 3443 |
| `bi-dataflow-degree-histogram` | A' (base copy) | 2467 | 2880 | 3025 | 1910 | 3189 |
| `bi-dataflow-degree-histogram` | D (649ab7f) | 2486 | 2883 | 3189 | 1991 | 3384 |
| `bi-dataflow-degree-histogram` | E (Attempt337) | 2264 | 2626 | 2832 | 1736 | 2945 |
| `bi-dataflow-optional-sinks` | A (base 70f908c) | 5007 | 5604 | 5916 | 4045 | 6097 |
| `bi-dataflow-optional-sinks` | A' (base copy) | 4955 | 5518 | 5759 | 4151 | 5946 |
| `bi-dataflow-optional-sinks` | D (649ab7f) | 4402 | 4918 | 5307 | 3629 | 5533 |
| `bi-dataflow-optional-sinks` | E (Attempt337) | 3972 | 4521 | 4849 | 3250 | 5183 |
| `bi-dependency-co-use` | A (base 70f908c) | 1712 | 2038 | 2197 | 1296 | 2684 |
| `bi-dependency-co-use` | A' (base copy) | 1718 | 2024 | 2177 | 1328 | 2560 |
| `bi-dependency-co-use` | D (649ab7f) | 1721 | 2029 | 2145 | 1348 | 2441 |
| `bi-dependency-co-use` | E (Attempt337) | 1662 | 1984 | 2172 | 1321 | 2504 |

### p50 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p50 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 1623 1556 1579 1584 | 1649 1634 1500 1581 | PASS | 2/4 | +6 ms (+0.40%) |
| `bi-caller-dependency-rollup` | A → D (649ab7f) | 1623 1556 1579 1584 | 1656 1577 1543 1601 | PASS | 3/4 | -1 ms (-0.07%) |
| `bi-caller-dependency-rollup` | A → E (Attempt337) | 1623 1556 1579 1584 | 1530 1440 1447 1450 | PASS | 0/4 | -126 ms (-7.90%) |
| `bi-caller-dependency-rollup` | D → E (Attempt337) | 1656 1577 1543 1601 | 1530 1440 1447 1450 | PASS | 0/4 | -125 ms (-7.83%) |
| `bi-global-target-support` | A → A' (base copy) | 2050 2019 2010 1965 | 2051 2080 2014 1971 | INDETERMINATE | 4/4 | +10 ms (+0.50%) |
| `bi-global-target-support` | A → D (649ab7f) | 2050 2019 2010 1965 | 2080 2010 1981 2024 | INDETERMINATE | 2/4 | +5 ms (+0.25%) |
| `bi-global-target-support` | A → E (Attempt337) | 2050 2019 2010 1965 | 1964 1808 1795 1851 | PASS | 0/4 | -166 ms (-8.23%) |
| `bi-global-target-support` | D → E (Attempt337) | 2080 2010 1981 2024 | 1964 1808 1795 1851 | PASS | 0/4 | -171 ms (-8.46%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 1653 1629 1625 1600 | 1662 1633 1633 1636 | PASS | 4/4 | +9 ms (+0.58%) |
| `bi-two-hop-dataflow` | A → D (649ab7f) | 1653 1629 1625 1600 | 1653 1640 1571 1594 | PASS | 1/4 | -25 ms (-1.55%) |
| `bi-two-hop-dataflow` | A → E (Attempt337) | 1653 1629 1625 1600 | 1463 1344 1341 1399 | PASS | 0/4 | -261 ms (-15.99%) |
| `bi-two-hop-dataflow` | D → E (Attempt337) | 1653 1640 1571 1594 | 1463 1344 1341 1399 | PASS | 0/4 | -236 ms (-14.67%) |
| `bi-dataflow-degree-histogram` | A → A' (base copy) | 2530 2440 2522 2445 | 2533 2501 2444 2388 | PASS | 2/4 | -21 ms (-0.86%) |
| `bi-dataflow-degree-histogram` | A → D (649ab7f) | 2530 2440 2522 2445 | 2523 2500 2458 2383 | PASS | 1/4 | -2 ms (-0.09%) |
| `bi-dataflow-degree-histogram` | A → E (Attempt337) | 2530 2440 2522 2445 | 2338 2235 2255 2227 | PASS | 0/4 | -224 ms (-9.01%) |
| `bi-dataflow-degree-histogram` | D → E (Attempt337) | 2523 2500 2458 2383 | 2338 2235 2255 2227 | PASS | 0/4 | -222 ms (-8.93%) |
| `bi-dataflow-optional-sinks` | A → A' (base copy) | 5184 4930 5007 4949 | 5060 4955 4887 4943 | PASS | 1/4 | -52 ms (-1.05%) |
| `bi-dataflow-optional-sinks` | A → D (649ab7f) | 5184 4930 5007 4949 | 4473 4435 4333 4367 | PASS | 0/4 | -605 ms (-12.08%) |
| `bi-dataflow-optional-sinks` | A → E (Attempt337) | 5184 4930 5007 4949 | 4167 3889 3821 4016 | PASS | 0/4 | -1035 ms (-20.68%) |
| `bi-dataflow-optional-sinks` | D → E (Attempt337) | 4473 4435 4333 4367 | 4167 3889 3821 4016 | PASS | 0/4 | -430 ms (-9.78%) |
| `bi-dependency-co-use` | A → A' (base copy) | 1767 1693 1734 1677 | 1742 1744 1679 1702 | PASS | 2/4 | +6 ms (+0.34%) |
| `bi-dependency-co-use` | A → D (649ab7f) | 1767 1693 1734 1677 | 1788 1746 1705 1683 | INDETERMINATE | 3/4 | +9 ms (+0.54%) |
| `bi-dependency-co-use` | A → E (Attempt337) | 1767 1693 1734 1677 | 1744 1646 1629 1662 | PASS | 0/4 | -50 ms (-2.91%) |
| `bi-dependency-co-use` | D → E (Attempt337) | 1788 1746 1705 1683 | 1744 1646 1629 1662 | PASS | 0/4 | -59 ms (-3.43%) |

### p95 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p95 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 1929 1906 1882 1929 | 1979 1859 1831 1886 | PASS | 1/4 | -15 ms (-0.79%) |
| `bi-caller-dependency-rollup` | A → D (649ab7f) | 1929 1906 1882 1929 | 1888 1916 1824 1892 | PASS | 1/4 | -29 ms (-1.49%) |
| `bi-caller-dependency-rollup` | A → E (Attempt337) | 1929 1906 1882 1929 | 1851 1721 1710 1781 | PASS | 0/4 | -151 ms (-7.86%) |
| `bi-caller-dependency-rollup` | D → E (Attempt337) | 1888 1916 1824 1892 | 1851 1721 1710 1781 | PASS | 0/4 | -122 ms (-6.47%) |
| `bi-global-target-support` | A → A' (base copy) | 2465 2394 2281 2371 | 2491 2420 2275 2281 | INDETERMINATE | 2/4 | -17 ms (-0.70%) |
| `bi-global-target-support` | A → D (649ab7f) | 2465 2394 2281 2371 | 2392 2410 2346 2322 | INDETERMINATE | 2/4 | -7 ms (-0.31%) |
| `bi-global-target-support` | A → E (Attempt337) | 2465 2394 2281 2371 | 2252 2094 2072 2125 | PASS | 0/4 | -232 ms (-9.73%) |
| `bi-global-target-support` | D → E (Attempt337) | 2392 2410 2346 2322 | 2252 2094 2072 2125 | PASS | 0/4 | -225 ms (-9.45%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 2044 1958 1991 2051 | 2037 1907 1966 1916 | PASS | 0/4 | -27 ms (-1.34%) |
| `bi-two-hop-dataflow` | A → D (649ab7f) | 2044 1958 1991 2051 | 2113 1985 1864 1856 | INDETERMINATE | 2/4 | -54 ms (-2.69%) |
| `bi-two-hop-dataflow` | A → E (Attempt337) | 2044 1958 1991 2051 | 1801 1677 1658 1750 | PASS | 0/4 | -257 ms (-12.79%) |
| `bi-two-hop-dataflow` | D → E (Attempt337) | 2113 1985 1864 1856 | 1801 1677 1658 1750 | PASS | 0/4 | -203 ms (-10.38%) |
| `bi-dataflow-degree-histogram` | A → A' (base copy) | 2924 2888 2952 2755 | 2885 2935 2776 2878 | INDETERMINATE | 2/4 | -44 ms (-1.49%) |
| `bi-dataflow-degree-histogram` | A → D (649ab7f) | 2924 2888 2952 2755 | 2904 2911 2901 2771 | INDETERMINATE | 2/4 | -41 ms (-1.39%) |
| `bi-dataflow-degree-histogram` | A → E (Attempt337) | 2924 2888 2952 2755 | 2727 2545 2588 2526 | PASS | 0/4 | -298 ms (-10.18%) |
| `bi-dataflow-degree-histogram` | D → E (Attempt337) | 2904 2911 2901 2771 | 2727 2545 2588 2526 | PASS | 0/4 | -257 ms (-8.92%) |
| `bi-dataflow-optional-sinks` | A → A' (base copy) | 5700 5465 5687 5500 | 5583 5440 5351 5518 | PASS | 1/4 | -86 ms (-1.53%) |
| `bi-dataflow-optional-sinks` | A → D (649ab7f) | 5700 5465 5687 5500 | 5300 4883 4769 4893 | PASS | 0/4 | -687 ms (-12.25%) |
| `bi-dataflow-optional-sinks` | A → E (Attempt337) | 5700 5465 5687 5500 | 4595 4250 4385 4702 | PASS | 0/4 | -1083 ms (-19.32%) |
| `bi-dataflow-optional-sinks` | D → E (Attempt337) | 5300 4883 4769 4893 | 4595 4250 4385 4702 | PASS | 0/4 | -396 ms (-8.06%) |
| `bi-dependency-co-use` | A → A' (base copy) | 2109 2057 2020 1954 | 2022 2014 2063 1988 | INDETERMINATE | 2/4 | -14 ms (-0.67%) |
| `bi-dependency-co-use` | A → D (649ab7f) | 2109 2057 2020 1954 | 2096 2005 1982 2016 | INDETERMINATE | 1/4 | -9 ms (-0.45%) |
| `bi-dependency-co-use` | A → E (Attempt337) | 2109 2057 2020 1954 | 2047 1880 1889 2057 | INDETERMINATE | 1/4 | -54 ms (-2.66%) |
| `bi-dependency-co-use` | D → E (Attempt337) | 2096 2005 1982 2016 | 2047 1880 1889 2057 | PASS | 1/4 | -45 ms (-2.23%) |
