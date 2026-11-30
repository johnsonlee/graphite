## Four of the six complex queries at concurrency 4 over the 64 graphs, four arms

runs 16 of 16; blocks [1, 2, 3, 4]; pressure samples per case and run [60]; failures: none; cases whose body hash differs between requests, runs or arms: none

### The pressure stage of a run (240 requests)

| Measure | A (base 70f908c) | A' (base copy) | B (2e68eda) | D (649ab7f) |
| --- | --- | --- | --- | --- |
| wall s: median (range) of the runs | 466.46 (454.70 to 474.11) | 459.22 (454.60 to 469.37) | 452.47 (431.96 to 459.18) | 455.21 (442.40 to 462.33) |
| server CPU s, user+system: median (range) of the runs | 1825.90 (1777.00 to 1864.04) | 1791.56 (1779.92 to 1839.09) | 1770.90 (1689.99 to 1803.90) | 1779.53 (1728.20 to 1810.13) |
| of it system s: median (range) of the runs | 241.79 (235.11 to 243.77) | 240.89 (234.72 to 250.03) | 237.63 (229.59 to 245.77) | 240.95 (234.11 to 245.46) |
| minor faults, millions: median (range) of the runs | 64.17 (62.03 to 65.77) | 64.43 (63.29 to 65.51) | 64.51 (63.81 to 65.62) | 64.55 (63.03 to 65.49) |
| highest RssAnon sampled, GiB: median (range) of the runs | 9.71 (9.61 to 9.83) | 9.91 (9.79 to 9.94) | 9.72 (9.65 to 10.29) | 9.94 (9.77 to 10.00) |
| VmHWM at the end, GiB: median (range) of the runs | 10.67 (10.54 to 10.73) | 10.84 (10.60 to 10.84) | 10.69 (10.61 to 10.99) | 10.88 (10.71 to 10.92) |

- wall s, A' against A, per block: -4.11% -0.28% -0.03% +0.36%; median -0.15%
- wall s, B against A, per block: -5.96% -0.91% -2.22% -5.00%; median -3.61%
- wall s, D against A, per block: -6.69% -0.23% -1.54% -1.44%; median -1.49%
- wall s, D against B, per block: -0.77% +0.69% +0.69% +3.75%; median +0.69%
- server CPU s, user+system, A' against A, per block: -4.51% -0.32% -0.40% +0.37%; median -0.36%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, B against A, per block: -6.41% -0.45% -2.30% -4.90%; median -3.60%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, D against A, per block: -7.29% -0.17% -1.97% -1.14%; median -1.55%; interval verdict at 5%: PASS, at 10%: PASS
- server CPU s, user+system, D against B, per block: -0.94% +0.28% +0.35% +3.95%; median +0.31%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- of it system s, A' against A, per block: +0.03% -0.77% +2.57% -0.17%; median -0.07%
- of it system s, B against A, per block: -2.11% +1.20% -1.70% -2.35%; median -1.91%
- of it system s, D against A, per block: -2.75% +1.07% -0.11% +1.41%; median +0.48%
- of it system s, D against B, per block: -0.65% -0.13% +1.62% +3.85%; median +0.74%
- minor faults, millions, A' against A, per block: +1.88% -1.92% +0.50% +2.03%; median +1.19%
- minor faults, millions, B against A, per block: +1.03% -0.23% -0.35% +3.30%; median +0.40%
- minor faults, millions, D against A, per block: -0.20% -0.42% -0.28% +3.36%; median -0.24%
- minor faults, millions, D against B, per block: -1.22% -0.19% +0.07% +0.05%; median -0.07%
- highest RssAnon sampled, GiB, A' against A, per block: +2.44% +1.92% +0.78% +1.89%; median +1.91%; interval verdict at 5%: PASS, at 10%: PASS
- highest RssAnon sampled, GiB, B against A, per block: +0.22% +5.74% -1.16% +0.39%; median +0.31%; interval verdict at 5%: INDETERMINATE, at 10%: PASS
- highest RssAnon sampled, GiB, D against A, per block: +2.09% +2.63% -0.58% +4.09%; median +2.36%; interval verdict at 5%: PASS, at 10%: PASS
- highest RssAnon sampled, GiB, D against B, per block: +1.87% -2.94% +0.59% +3.68%; median +1.23%; interval verdict at 5%: PASS, at 10%: PASS
- VmHWM at the end, GiB, A' against A, per block: +1.53% +1.56% +1.03% +0.58%; median +1.28%; interval verdict at 5%: PASS, at 10%: PASS
- VmHWM at the end, GiB, B against A, per block: +0.06% +2.99% -0.38% +0.61%; median +0.33%; interval verdict at 5%: PASS, at 10%: PASS
- VmHWM at the end, GiB, D against A, per block: +1.60% +2.41% -0.25% +3.54%; median +2.01%; interval verdict at 5%: PASS, at 10%: PASS
- VmHWM at the end, GiB, D against B, per block: +1.54% -0.56% +0.13% +2.92%; median +0.83%; interval verdict at 5%: PASS, at 10%: PASS

### Latency per case, pooled over the runs of an arm

| Case | Arm | p50 ms | p95 ms | p99 ms | min | max |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `bi-caller-dependency-rollup` | A (base 70f908c) | 7654 | 8741 | 9023 | 6170 | 9437 |
| `bi-caller-dependency-rollup` | A' (base copy) | 7589 | 8700 | 9302 | 6029 | 10200 |
| `bi-caller-dependency-rollup` | B (2e68eda) | 7503 | 8488 | 8937 | 6160 | 9687 |
| `bi-caller-dependency-rollup` | D (649ab7f) | 7591 | 8622 | 9619 | 6037 | 9700 |
| `bi-global-target-support` | A (base 70f908c) | 9135 | 10347 | 11390 | 7362 | 11760 |
| `bi-global-target-support` | A' (base copy) | 9126 | 10052 | 10632 | 7334 | 11032 |
| `bi-global-target-support` | B (2e68eda) | 8933 | 10095 | 11099 | 7419 | 11539 |
| `bi-global-target-support` | D (649ab7f) | 9049 | 9826 | 10311 | 7421 | 10616 |
| `bi-two-hop-dataflow` | A (base 70f908c) | 6430 | 7788 | 8347 | 4996 | 9003 |
| `bi-two-hop-dataflow` | A' (base copy) | 6431 | 7515 | 7970 | 5159 | 8476 |
| `bi-two-hop-dataflow` | B (2e68eda) | 6180 | 7078 | 7973 | 4931 | 8312 |
| `bi-two-hop-dataflow` | D (649ab7f) | 6193 | 7200 | 7543 | 4563 | 7762 |
| `bi-dependency-co-use` | A (base 70f908c) | 7306 | 8475 | 8786 | 5966 | 10103 |
| `bi-dependency-co-use` | A' (base copy) | 7216 | 8395 | 8865 | 5957 | 9821 |
| `bi-dependency-co-use` | B (2e68eda) | 6950 | 8260 | 8899 | 5806 | 9162 |
| `bi-dependency-co-use` | D (649ab7f) | 7230 | 8151 | 8603 | 5374 | 9068 |

### p50 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p50 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 7932 7629 7699 7460 | 7755 7478 7622 7438 | PASS | 0/4 | -65 ms (-0.84%) |
| `bi-caller-dependency-rollup` | A → B (2e68eda) | 7932 7629 7699 7460 | 7501 7624 7601 7199 | PASS | 0/4 | -151 ms (-1.98%) |
| `bi-caller-dependency-rollup` | A → D (649ab7f) | 7932 7629 7699 7460 | 7449 7619 7779 7449 | PASS | 1/4 | -63 ms (-0.82%) |
| `bi-caller-dependency-rollup` | B → D (649ab7f) | 7501 7624 7601 7199 | 7449 7619 7779 7449 | INDETERMINATE | 2/4 | +88 ms (+1.17%) |
| `bi-global-target-support` | A → A' (base copy) | 9312 9051 9268 9047 | 8895 9193 9457 9017 | PASS | 2/4 | -9 ms (-0.10%) |
| `bi-global-target-support` | A → B (2e68eda) | 9312 9051 9268 9047 | 9027 9350 8987 8614 | PASS | 1/4 | -202 ms (-2.21%) |
| `bi-global-target-support` | A → D (649ab7f) | 9312 9051 9268 9047 | 8836 9211 9071 8960 | PASS | 1/4 | -86 ms (-0.94%) |
| `bi-global-target-support` | B → D (649ab7f) | 9027 9350 8987 8614 | 8836 9211 9071 8960 | INDETERMINATE | 2/4 | +116 ms (+1.30%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 6553 6393 6295 6308 | 6318 6485 6523 6294 | PASS | 2/4 | +1 ms (+0.02%) |
| `bi-two-hop-dataflow` | A → B (2e68eda) | 6553 6393 6295 6308 | 6248 6267 6214 5968 | PASS | 0/4 | -250 ms (-3.90%) |
| `bi-two-hop-dataflow` | A → D (649ab7f) | 6553 6393 6295 6308 | 5960 6327 6253 6082 | PASS | 0/4 | -237 ms (-3.68%) |
| `bi-two-hop-dataflow` | B → D (649ab7f) | 6248 6267 6214 5968 | 5960 6327 6253 6082 | INDETERMINATE | 3/4 | +14 ms (+0.22%) |
| `bi-dependency-co-use` | A → A' (base copy) | 7373 7414 7518 7141 | 6967 7105 7628 7306 | INDETERMINATE | 2/4 | -89 ms (-1.22%) |
| `bi-dependency-co-use` | A → B (2e68eda) | 7373 7414 7518 7141 | 6890 7023 7286 6794 | PASS | 0/4 | -356 ms (-4.87%) |
| `bi-dependency-co-use` | A → D (649ab7f) | 7373 7414 7518 7141 | 6910 7331 7388 7211 | PASS | 1/4 | -76 ms (-1.04%) |
| `bi-dependency-co-use` | B → D (649ab7f) | 6890 7023 7286 6794 | 6910 7331 7388 7211 | INDETERMINATE | 4/4 | +280 ms (+4.03%) |

### p95 of each run, interval verdicts

| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p95 |
| --- | --- | --- | --- | --- | ---: | ---: |
| `bi-caller-dependency-rollup` | A → A' (base copy) | 8804 8724 8810 8216 | 8663 8700 8907 8483 | INDETERMINATE | 2/4 | -41 ms (-0.47%) |
| `bi-caller-dependency-rollup` | A → B (2e68eda) | 8804 8724 8810 8216 | 8436 8488 8921 7948 | INDETERMINATE | 1/4 | -252 ms (-2.89%) |
| `bi-caller-dependency-rollup` | A → D (649ab7f) | 8804 8724 8810 8216 | 8210 8440 8981 8331 | INDETERMINATE | 2/4 | -119 ms (-1.36%) |
| `bi-caller-dependency-rollup` | B → D (649ab7f) | 8436 8488 8921 7948 | 8210 8440 8981 8331 | INDETERMINATE | 2/4 | +133 ms (+1.57%) |
| `bi-global-target-support` | A → A' (base copy) | 10603 10117 10430 9702 | 10052 9937 10256 9759 | INDETERMINATE | 1/4 | -296 ms (-2.86%) |
| `bi-global-target-support` | A → B (2e68eda) | 10603 10117 10430 9702 | 9740 10095 10333 9240 | INDETERMINATE | 0/4 | -253 ms (-2.44%) |
| `bi-global-target-support` | A → D (649ab7f) | 10603 10117 10430 9702 | 9674 10134 9939 9743 | PASS | 2/4 | -521 ms (-5.03%) |
| `bi-global-target-support` | B → D (649ab7f) | 9740 10095 10333 9240 | 9674 10134 9939 9743 | INDETERMINATE | 2/4 | -268 ms (-2.66%) |
| `bi-two-hop-dataflow` | A → A' (base copy) | 8344 7687 7611 7208 | 7515 7549 7331 7142 | PASS | 0/4 | -273 ms (-3.50%) |
| `bi-two-hop-dataflow` | A → B (2e68eda) | 8344 7687 7611 7208 | 6991 7043 7332 6708 | PASS | 0/4 | -710 ms (-9.12%) |
| `bi-two-hop-dataflow` | A → D (649ab7f) | 8344 7687 7611 7208 | 7119 7200 7258 6761 | PASS | 0/4 | -588 ms (-7.55%) |
| `bi-two-hop-dataflow` | B → D (649ab7f) | 6991 7043 7332 6708 | 7119 7200 7258 6761 | INDETERMINATE | 3/4 | +122 ms (+1.72%) |
| `bi-dependency-co-use` | A → A' (base copy) | 8747 8339 8629 7949 | 8140 8318 8488 8115 | INDETERMINATE | 1/4 | -81 ms (-0.95%) |
| `bi-dependency-co-use` | A → B (2e68eda) | 8747 8339 8629 7949 | 8015 8601 8511 7481 | INDETERMINATE | 1/4 | -215 ms (-2.54%) |
| `bi-dependency-co-use` | A → D (649ab7f) | 8747 8339 8629 7949 | 8023 8141 8421 7981 | INDETERMINATE | 1/4 | -324 ms (-3.83%) |
| `bi-dependency-co-use` | B → D (649ab7f) | 8015 8601 8511 7481 | 8023 8141 8421 7981 | INDETERMINATE | 2/4 | -109 ms (-1.32%) |
