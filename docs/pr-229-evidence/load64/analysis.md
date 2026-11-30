## Part 1: warm page cache

| Arm | n | CPU user+sys (s) | user (s) | system (s) | wall (s) | VmHWM (MiB) |
| --- | --- | --- | --- | --- | --- | --- |
| A (base) | 24 | median 43.31, min 41.33, max 44.61 | median 37.50, min 35.79, max 38.87 | median 5.74, min 5.23, max 6.47 | median 41.51, min 39.64, max 42.97 | median 3784.4, min 3774.1, max 3791.2 |
| A' (base copy) | 24 | median 43.14, min 42.14, max 44.78 | median 37.39, min 36.49, max 39.01 | median 5.74, min 5.27, max 6.27 | median 41.47, min 40.43, max 42.99 | median 3784.1, min 3771.9, max 3789.4 |
| B (head 2e68eda) | 24 | median 43.28, min 42.18, max 44.88 | median 37.63, min 36.56, max 38.87 | median 5.60, min 5.19, max 6.39 | median 41.54, min 40.44, max 43.06 | median 3779.2, min 3771.3, max 3786.9 |

- CPU user+sys, A' (base copy) / A per block (n=24): median -0.01%, min -5.39%, max +3.27%; above 0%: 12, above +5%: 0, above +10%: 0
  values: +3.27% +1.19% +1.03% -2.87% +3.24% +0.35% -0.69% -0.70% -0.94% -5.39% +0.16% +0.36% +1.16% +1.23% -0.18% +0.18% +1.77% -0.83% -1.59% -0.32% -1.34% -1.53% +0.28% -0.53%
- CPU user+sys, B (head 2e68eda) / A per block (n=24): median +0.40%, min -3.82%, max +3.75%; above 0%: 13, above +5%: 0, above +10%: 0
  values: +3.75% +1.65% +1.87% -0.78% +2.91% -1.77% +0.51% -1.49% -0.92% -3.82% +0.97% -0.32% +0.58% -1.50% +1.29% +3.70% -0.95% +0.47% -1.75% +0.99% -1.55% -1.16% +1.34% +0.32%
- user CPU, A' (base copy) / A per block (n=24): median -0.08%, min -3.28%, max +3.52%; above 0%: 10, above +5%: 0, above +10%: 0
- user CPU, B (head 2e68eda) / A per block (n=24): median +0.00%, min -1.98%, max +4.11%; above 0%: 11, above +5%: 0, above +10%: 0
- system CPU, A' (base copy) / A per block (n=24): median -0.52%, min -17.77%, max +9.56%; above 0%: 10, above +5%: 3, above +10%: 0
- system CPU, B (head 2e68eda) / A per block (n=24): median -1.40%, min -18.86%, max +6.75%; above 0%: 10, above +5%: 3, above +10%: 0
- wall, A' (base copy) / A per block (n=24): median -0.02%, min -5.27%, max +3.74%; above 0%: 12, above +5%: 0, above +10%: 0
- wall, B (head 2e68eda) / A per block (n=24): median -0.01%, min -3.87%, max +4.12%; above 0%: 11, above +5%: 0, above +10%: 0
- VmHWM, A' (base copy) / A per block (n=24): median -0.01%, min -0.37%, max +0.26%; above 0%: 12, above +5%: 0, above +10%: 0
- VmHWM, B (head 2e68eda) / A per block (n=24): median -0.07%, min -0.39%, max +0.27%; above 0%: 6, above +5%: 0, above +10%: 0

- CPU user+sys, A' (base copy) against A, limit 5%: INDETERMINATE (candidate 42.14..44.78, base 41.33..44.61)
- CPU user+sys, A' (base copy) against A, limit 10%: PASS (candidate 42.14..44.78, base 41.33..44.61)
- CPU user+sys, B (head 2e68eda) against A, limit 5%: INDETERMINATE (candidate 42.18..44.88, base 41.33..44.61)
- CPU user+sys, B (head 2e68eda) against A, limit 10%: PASS (candidate 42.18..44.88, base 41.33..44.61)
- VmHWM, A' (base copy) against A, limit 5%: PASS (candidate 3771.94..3789.41, base 3774.15..3791.23)
- VmHWM, A' (base copy) against A, limit 10%: PASS (candidate 3771.94..3789.41, base 3774.15..3791.23)
- VmHWM, B (head 2e68eda) against A, limit 5%: PASS (candidate 3771.26..3786.85, base 3774.15..3791.23)
- VmHWM, B (head 2e68eda) against A, limit 10%: PASS (candidate 3771.26..3786.85, base 3774.15..3791.23)

Position of each arm in its block (median CPU s by position 1/2/3):
- A (base): 43.17 (n=8) / 43.02 (n=8) / 43.45 (n=8)
- A' (base copy): 42.66 (n=8) / 43.41 (n=8) / 43.39 (n=8)
- B (head 2e68eda): 43.53 (n=8) / 43.00 (n=8) / 43.26 (n=8)

## Part 2: instructions, start to readiness

