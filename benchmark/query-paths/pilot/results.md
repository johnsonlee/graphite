# Mixed real64 pilots

Each [pilot](../protocol.md) has 20 pressure samples per case and arm. All times below are milliseconds unless marked otherwise. Δ is candidate minus base. Ranges show the minimum and maximum. Compare the two orders separately.

## AB

| Case | Base p50 | Candidate p50 | Δ | Base p95 | Candidate p95 | Δ | Base range | Candidate range |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| mixed-fanout | 507.808 | 516.903 | +9.095 | 539.832 | 531.816 | -8.017 | 498.118–542.782 | 502.607–533.276 |
| shape-count-all | 0.473 | 0.412 | -0.060 | 0.553 | 0.582 | +0.029 | 0.208–0.858 | 0.211–0.821 |
| mixed-deep | 7.536 | 7.482 | -0.054 | 8.675 | 14.005 | +5.331 | 6.972–9.101 | 7.077–14.382 |
| dense/global-wide-four-properties | 1.303 | 1.350 | +0.046 | 1.608 | 1.861 | +0.252 | 1.119–2.861 | 1.109–2.250 |
| mixed-skew | 459.890 | 472.990 | +13.100 | 503.651 | 482.666 | -20.985 | 447.303–508.909 | 459.462–486.860 |
| zero/global-wide-four-properties | 0.533 | 0.573 | +0.040 | 0.629 | 0.718 | +0.089 | 0.325–0.648 | 0.261–0.770 |
| localized-late/global-wide-four-properties | 0.822 | 0.729 | -0.094 | 0.880 | 0.936 | +0.057 | 0.701–0.921 | 0.578–1.250 |
| targeted/global-wide-four-properties | 0.706 | 0.669 | -0.037 | 0.874 | 0.782 | -0.091 | 0.543–0.997 | 0.542–0.785 |

Control request cycles overlapping a fanout or skew cycle on a different worker (base 100/100, candidate 100/100). Intervals include validation.

| Boundary | Base | Candidate | Δ | Relative | Within +5% |
|---|---:|---:|---:|---:|---|
| Load to registry | 2715.473 | 2818.589 | +103.117 | +3.80% | — |
| Load CPU (s) | 3.706 | 3.718 | +0.012 | +0.33% | yes |
| Load peak RSS (MiB) | 1146.469 | 1150.484 | +4.016 | +0.35% | yes |
| Pressure wall | 5121.912 | 5103.716 | -18.196 | -0.36% | — |
| Pressure CPU (s) | 19.925 | 20.235 | +0.310 | +1.56% | yes |
| Query lifetime CPU (s) | 27.291 | 27.664 | +0.373 | +1.37% | yes |
| Query lifetime peak RSS (MiB) | 4488.562 | 4394.734 | -93.828 | -2.09% | yes |

## BA

| Case | Base p50 | Candidate p50 | Δ | Base p95 | Candidate p95 | Δ | Base range | Candidate range |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| mixed-fanout | 500.392 | 510.878 | +10.487 | 518.894 | 530.505 | +11.611 | 490.732–528.579 | 498.654–538.596 |
| shape-count-all | 0.487 | 0.434 | -0.053 | 0.560 | 0.597 | +0.037 | 0.196–0.839 | 0.202–1.177 |
| mixed-deep | 7.712 | 7.401 | -0.312 | 14.730 | 8.515 | -6.215 | 7.372–15.465 | 7.113–10.325 |
| dense/global-wide-four-properties | 1.335 | 1.287 | -0.048 | 1.775 | 1.828 | +0.053 | 1.109–1.864 | 1.108–2.094 |
| mixed-skew | 455.188 | 465.787 | +10.599 | 467.095 | 477.150 | +10.056 | 441.595–467.434 | 452.505–486.495 |
| zero/global-wide-four-properties | 0.541 | 0.551 | +0.010 | 0.652 | 0.678 | +0.026 | 0.311–0.700 | 0.415–0.683 |
| localized-late/global-wide-four-properties | 0.782 | 0.821 | +0.039 | 0.921 | 0.915 | -0.006 | 0.646–0.939 | 0.644–1.527 |
| targeted/global-wide-four-properties | 0.677 | 0.648 | -0.029 | 0.779 | 0.830 | +0.052 | 0.521–0.808 | 0.498–0.870 |

Control request cycles overlapping a fanout or skew cycle on a different worker (base 100/100, candidate 100/100). Intervals include validation.

| Boundary | Base | Candidate | Δ | Relative | Within +5% |
|---|---:|---:|---:|---:|---|
| Load to registry | 2829.879 | 2817.631 | -12.248 | -0.43% | — |
| Load CPU (s) | 3.747 | 3.787 | +0.040 | +1.07% | yes |
| Load peak RSS (MiB) | 1143.828 | 1150.406 | +6.578 | +0.58% | yes |
| Pressure wall | 5114.002 | 5120.734 | +6.732 | +0.13% | — |
| Pressure CPU (s) | 19.708 | 19.966 | +0.258 | +1.31% | yes |
| Query lifetime CPU (s) | 27.093 | 27.459 | +0.366 | +1.35% | yes |
| Query lifetime peak RSS (MiB) | 4350.219 | 4487.578 | +137.359 | +3.16% | yes |
