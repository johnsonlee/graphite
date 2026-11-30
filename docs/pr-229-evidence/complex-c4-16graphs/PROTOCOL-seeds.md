# Part 2: the peak resident memory of the pressure stage under other request orders

Declared 2026-11-30T08:57Z after reading Part 1 (PROTOCOL.md, analysis.md), before any run of this part.

Part 1 has D's highest sampled RssAnon above A's in all four blocks (5.36 to 5.57 GiB against 4.93 to 5.27; the
control A' 5.08 to 5.33, B 5.11 to 5.35). Part 1 shuffled every run's pressure stage with the same seed, so the 600
requests were handed out in the same order in all 16 runs, and an arm whose requests take a different time meets a
different set of coincidences, the same ones in each of its runs. A diagnostic with identical overlap (aligned.py,
aligned.tsv: four identical requests started together, one server per arm, three rounds a case) has D's increase
over its idle level equal to A's or below it for every case, and D's idle level 0.13 GiB higher in that process.
Neither separates a property of D from a property of one order.

- Arms A and D as in PROTOCOL.md; pressure.py with the pressure stage's shuffle seed taken from C4S_SEED (the only
  change to the driver; without the variable it is seed 3 as before).
- Seeds 11, 12, 13, 14; for each seed the two arms, in the orders "A D", "D A", "A D", "D A". Eight runs.
- Statistics, printed by analyze_seeds.py: per run the highest RssAnon sampled in the pressure stage and VmHWM;
  per seed D against A; over the four seeds the number in which D is above A, the median and range of the ratio,
  and the same interval verdicts as Part 1 at 5% and 10%. Wall, CPU and minor faults of the pressure stage per
  run, and per case the pooled p50 and p95 per arm, are printed beside them and judged as in Part 1.
- What would count: D above A in all four seeds by more than the control spread of Part 1 is a property of D and
  is to be attributed to one of Attempts 334 to 336 and removed; D above A in some seeds and below in others is the
  order.
