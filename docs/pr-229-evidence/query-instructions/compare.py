#!/usr/bin/env python3
"""Compares the per-case instruction counts of two arms (run.py). Usage: compare.py <base dir> <candidate dir>"""
import json, statistics, sys

base = {r["case"]: r for r in json.load(open(f"{sys.argv[1]}/counts.json"))}
cand = {r["case"]: r for r in json.load(open(f"{sys.argv[2]}/counts.json"))}
assert list(base) == list(cand), "the arms ran different cases"
rows = []
for case, b in base.items():
    c = cand[case]
    same = set(b["responseSha256"]) == set(c["responseSha256"]) and len(set(b["responseSha256"])) == 1
    bm, cm = statistics.median(b["instructions"]), statistics.median(c["instructions"])
    spread = lambda xs: 100 * (max(xs) - min(xs)) / statistics.median(xs)
    rows.append((case, bm, cm, 100 * (cm / bm - 1), min(c["instructions"]) / min(b["instructions"]) * 100 - 100,
                 spread(b["instructions"]), spread(c["instructions"]), same))
print(f"cases {len(rows)}; identical responses in both arms and every repeat: {sum(1 for r in rows if r[7])}")
ratios = [r[3] for r in rows]
print(f"candidate minus base, median of 5 requests per case: median over cases {statistics.median(ratios):+.2f}%, "
      f"min {min(ratios):+.2f}%, max {max(ratios):+.2f}%")
print(f"cases above +1%: {sum(1 for x in ratios if x > 1)}; above +2%: {sum(1 for x in ratios if x > 2)}; "
      f"above +5%: {sum(1 for x in ratios if x > 5)}; below -1%: {sum(1 for x in ratios if x < -1)}")
print(f"total instructions over the 73 cases (sum of medians): base {sum(r[1] for r in rows) / 1e6:.1f} M, "
      f"candidate {sum(r[2] for r in rows) / 1e6:.1f} M ({100 * (sum(r[2] for r in rows) / sum(r[1] for r in rows) - 1):+.2f}%)")
print("\n| Case | base M | candidate M | median | by minimum | spread of 5, base / candidate | same response |")
print("| --- | ---: | ---: | ---: | ---: | --- | --- |")
for r in sorted(rows, key=lambda r: -r[1]):
    print(f"| `{r[0]}` | {r[1] / 1e6:.3f} | {r[2] / 1e6:.3f} | {r[3]:+.2f}% | {r[4]:+.2f}% | {r[5]:.1f}% / {r[6]:.1f}% | {'yes' if r[7] else 'NO'} |")
