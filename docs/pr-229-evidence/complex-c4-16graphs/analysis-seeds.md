## Part 2: other request orders

runs 8 of 8; seeds [11, 12, 13, 14]; failures: none

| Seed | highest RssAnon GiB A | highest RssAnon GiB D | D/A | VmHWM GiB A | VmHWM GiB D | D/A | wall s A | wall s D | D/A | CPU s A | CPU s D | D/A | minor faults M A | minor faults M D | D/A |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 11 | 5.01 | 4.69 | -6.42% | 5.32 | 4.95 | -6.94% | 361.54 | 354.69 | -1.89% | 1417.52 | 1393.01 | -1.73% | 75.02 | 70.80 | -5.61% |
| 12 | 5.19 | 5.44 | +4.76% | 5.45 | 5.73 | +5.08% | 362.55 | 339.55 | -6.34% | 1418.82 | 1328.63 | -6.36% | 74.83 | 69.98 | -6.48% |
| 13 | 5.62 | 5.44 | -3.22% | 5.95 | 5.71 | -4.11% | 361.73 | 337.96 | -6.57% | 1413.87 | 1323.72 | -6.38% | 75.76 | 70.20 | -7.35% |
| 14 | 5.27 | 4.91 | -6.76% | 5.52 | 5.18 | -6.17% | 354.13 | 345.29 | -2.50% | 1390.07 | 1353.11 | -2.66% | 75.18 | 70.70 | -5.96% |

- highest RssAnon, D against A: above A in 1 of 4 seeds; ratio median -4.82%, from -6.76% to +4.76%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- VmHWM, D against A: above A in 1 of 4 seeds; ratio median -5.14%, from -6.94% to +5.08%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- server CPU, D against A: above A in 0 of 4 seeds; ratio median -4.51%, from -6.38% to -1.73%; interval verdict at 5%: PASS, at 10%: PASS

| Case | A p50 | D p50 | A p95 | D p95 |
| --- | ---: | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | 1551 | 1587 | 1907 | 1949 |
| `bi-global-target-support` | 2003 | 1991 | 2371 | 2430 |
| `bi-two-hop-dataflow` | 1640 | 1606 | 2090 | 2042 |
| `bi-dataflow-degree-histogram` | 2460 | 2464 | 2971 | 2975 |
| `bi-dataflow-optional-sinks` | 4903 | 4303 | 5535 | 4901 |
| `bi-dependency-co-use` | 1679 | 1661 | 2023 | 2046 |
