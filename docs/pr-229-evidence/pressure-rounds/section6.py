#!/usr/bin/env python3
"""Prints the performance paragraph of docs/pr-229-acceptance.md, section 6, from the counts and the rounds.
Usage: section6.py <cg dir> <rounds dir>"""
import json, statistics, sys, collections

cg, root = sys.argv[1], sys.argv[2]
count = lambda arm: {r["case"]: statistics.median(r["instructions"]) for r in json.load(open(f"{cg}/{arm}/counts.json"))}
base, parent, final = count("base3"), count("cand3"), count("a333")
rel = lambda arm, c: 100 * (arm[c] / base[c] - 1)
groups = collections.OrderedDict()
for c in base:
    key = c.split("/")[0] + "/*" if "/" in c else ("the four over 300 M instructions" if base[c] > 3e8 else "other `shape-*` and `schema-*`")
    groups.setdefault(key, []).append(c)
print("| Group (cases) | `78762ca` against the base | this head against the base |")
print("| --- | ---: | ---: |")
for key, cases in groups.items():
    print(f"| `{key}` ({len(cases)}) | {statistics.median(rel(parent, c) for c in cases):+.2f}% | {statistics.median(rel(final, c) for c in cases):+.2f}% |".replace("`the four", "the four").replace("instructions`", "instructions").replace("`other", "other").replace("`schema-*``", "`schema-*`"))
for name, arm in (("`78762ca`", parent), ("this head", final)):
    r = [rel(arm, c) for c in base]
    print(f"{name}: median over the 73 cases {statistics.median(r):+.2f}%, from {min(r):+.2f}% to {max(r):+.2f}%; "
          f"{sum(1 for x in r if x > 1)} cases more than 1% above the base, {sum(1 for x in r if x < -1)} more than 1% below, "
          f"{sum(1 for c in base if arm[c] > base[c])} above it at all; sum of the 73 medians {sum(arm.values()) / 1e6:,.1f} M "
          f"against {sum(base.values()) / 1e6:,.1f} M ({100 * (sum(arm.values()) / sum(base.values()) - 1):+.2f}%)")
print()
print("| Case | base, M | `78762ca` | this head |")
print("| --- | ---: | ---: | ---: |")
for c in ("shape-group-count", "shape-with-aggregate", "shape-count-traversal", "schema-relationship-histogram", "shape-equality",
          "shape-traverse-filtered", "targeted/global-wide-four-properties", "dense/global-wide-class-pair", "zero/global-wide-class-pair"):
    print(f"| `{c}` | {base[c] / 1e6:.3f} | {parent[c] / 1e6:.3f} ({rel(parent, c):+.2f}%) | {final[c] / 1e6:.3f} ({rel(final, c):+.2f}%) |")

rounds = [1, 2, 3, 4]
def cells(r, c, o, stage, key):
    data = json.load(open(f"{root}/r{r}-{c}-{o}/report.json"))
    assert data["complete"] and not data["errors"]
    return {t["case"]: (t["base"][key], t["candidate"][key]) for t in data["timings"]
            if t["stage"] == stage and t["base"].get(key) is not None and t["candidate"].get(key) is not None}
print()
print("| | A/A (the base against a copy of itself), rounds 1 to 4 | A/B (the base against this head), rounds 1 to 4 |")
print("| --- | --- | --- |")
summary = {}
for stage in ("pressure", "isolated"):
    for key, name in (("p50Ms", "p50"), ("p95Ms", "p95")):
        row = {}
        for c in ("aa", "ab"):
            slower, faster, per = [], [], {}
            for r in rounds:
                first, second = cells(r, c, "ab", stage, key), cells(r, c, "ba", stage, key)
                common = set(first) & set(second)
                slower.append(sum(1 for k in common if first[k][1] > first[k][0] and second[k][1] > second[k][0]))
                faster.append(sum(1 for k in common if first[k][1] < first[k][0] and second[k][1] < second[k][0]))
                for o, table in (("ab", first), ("ba", second)):
                    for k, v in table.items():
                        per.setdefault(k, []).append(v)
            per = {k: v for k, v in per.items() if len(v) == 8}
            row[c] = (slower, faster, per)
        summary[(stage, name)] = row
        fmt = lambda v: f"slower in both orders {', '.join(map(str, v[0]))}; faster in both {', '.join(map(str, v[1]))}"
        print(f"| {stage} {name}, of {len(row['ab'][2])} cases | {fmt(row['aa'])} | {fmt(row['ab'])} |")
print()
print("| Over the 8 cells of a comparison | A/A | A/B |")
print("| --- | --- | --- |")
for (stage, name), row in summary.items():
    out = []
    for c in ("aa", "ab"):
        per = row[c][2]
        counts = [sum(1 for b, x in v if x > b) for v in per.values()]
        med = statistics.median(statistics.median(x - b for b, x in v) for v in per.values())
        out.append(f"slower in all 8: {counts.count(8)}; in 7: {counts.count(7)}; faster in all 8: {counts.count(0)}; in 7: {counts.count(1)}; "
                   f"median difference over cases {med:+.3f} ms")
    print(f"| {stage} {name} | {out[0]} | {out[1]} |")
print()
for (stage, name), row in summary.items():
    for c, label in (("aa", "A/A"), ("ab", "A/B")):
        per = row[c][2]
        for k, v in sorted(per.items()):
            n = sum(1 for b, x in v if x > b)
            if n >= 7 or n <= 1:
                d = [x - b for b, x in v]
                other = row["ab" if c == "aa" else "aa"][2].get(k)
                print(f"{label} {stage} {name}: `{k}` {'slower' if n >= 7 else 'faster'} in {n if n >= 7 else 8 - n} of 8 cells, median {statistics.median(d):+.3f} ms on "
                      f"{statistics.median(b for b, _ in v):.3f} ms; in the other comparison slower in {sum(1 for b, x in other if x > b) if other else '-'} of 8; "
                      f"instructions {rel(final, k):+.2f}% against the base")
print()
slow = sorted(k for k, v in summary[("pressure", "p50")]["ab"][2].items() if statistics.median(b for b, _ in v) >= 50)
print("| Case, pressure stage | p50: A/A base → copy | p50: A/B base → this head (median difference; cells slower) | p95: A/A | p95: A/B |")
print("| --- | --- | --- | --- | --- |")
for k in slow:
    parts = []
    for name in ("p50", "p95"):
        for c in ("aa", "ab"):
            v = summary[("pressure", name)][c][2][k]
            d = statistics.median(x - b for b, x in v)
            parts.append(f"{statistics.median(b for b, _ in v):.1f} → {statistics.median(x for _, x in v):.1f} ({d:+.1f} ms; {sum(1 for b, x in v if x > b)}/8)")
    print(f"| `{k}` | {parts[0]} | {parts[1]} | {parts[2]} | {parts[3]} |")
print()
print("| Resource, candidate role against base role | A/A, 8 runs | A/B, 8 runs |")
print("| --- | --- | --- |")
for label, path in (("Load CPU", ("loading", "lifetime", "cpuSeconds")), ("Load peak RSS", ("loading", "lifetime", "kernelPeakRssBytes")),
                    ("Query-lifetime CPU", ("queryLifecycle", "cpuSeconds")), ("Query-lifetime peak RSS", ("queryLifecycle", "kernelPeakRssBytes")),
                    ("Pressure-stage CPU", ("pressure", "cpuSeconds"))):
    out = []
    for c in ("aa", "ab"):
        ratios, order = [], {"ab": [], "ba": []}
        for r in rounds:
            for o in ("ab", "ba"):
                data = json.load(open(f"{root}/r{r}-{c}-{o}/report.json"))
                values = []
                for arm in ("base", "candidate"):
                    v = data["arms"][arm]
                    for step in path:
                        v = v[step]
                    values.append(v)
                ratios.append(100 * (values[1] / values[0] - 1)); order[o].append(ratios[-1])
        out.append(f"{min(ratios):+.1f}% to {max(ratios):+.1f}%, median {statistics.median(ratios):+.1f}%; above +5% in {sum(1 for x in ratios if x > 5)}; "
                   f"order ab median {statistics.median(order['ab']):+.1f}%, order ba {statistics.median(order['ba']):+.1f}%")
    print(f"| {label} | {out[0]} | {out[1]} |")
