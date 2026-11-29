#!/usr/bin/env python3
"""Reads the rounds of PROTOCOL.md and prints its statistics. Usage: analyze.py <rounds dir> [rounds...]

Every sentence of the acceptance document about these runs is a line this prints."""
import json, os, statistics, sys

root = sys.argv[1]
rounds = [int(r) for r in sys.argv[2:]] or [1, 2, 3, 4]
SLOW_MS = 50.0


def report(r, comparison, order):
    path = f"{root}/r{r}-{comparison}-{order}/report.json"
    data = json.load(open(path))
    assert data["complete"] and not data["errors"], path
    return data


def cells(data, stage, key):
    return {t["case"]: (t["base"][key], t["candidate"][key]) for t in data["timings"]
            if t["stage"] == stage and t["base"].get(key) is not None and t["candidate"].get(key) is not None}


runs = {(r, c, o): report(r, c, o) for r in rounds for c in ("aa", "ab") for o in ("ab", "ba")}
print(f"rounds {rounds}; runs {len(runs)}, all complete, no errors")
for key, name in (("p50Ms", "p50"), ("p95Ms", "p95")):
    for stage in ("pressure", "isolated"):
        print(f"\n## {stage} {name}")
        print("\n1. Cases slower / faster in both orders of a round (no tolerance), and those whose direction follows the order:")
        print("| Round | A/A slower | A/A faster | A/A mixed | A/B slower | A/B faster | A/B mixed |")
        print("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
        totals = {"aa": [], "ab": []}
        for r in rounds:
            row = []
            for c in ("aa", "ab"):
                first, second = cells(runs[(r, c, "ab")], stage, key), cells(runs[(r, c, "ba")], stage, key)
                common = sorted(set(first) & set(second))
                slower = sum(1 for case in common if first[case][1] > first[case][0] and second[case][1] > second[case][0])
                faster = sum(1 for case in common if first[case][1] < first[case][0] and second[case][1] < second[case][0])
                row += [slower, faster, len(common) - slower - faster]
                totals[c].append((slower, faster, len(common)))
            print(f"| {r} | " + " | ".join(str(v) for v in row) + " |")
        for c, label in (("aa", "A/A"), ("ab", "A/B")):
            s = [t[0] for t in totals[c]]
            f = [t[1] for t in totals[c]]
            print(f"{label}: slower in both orders {s} (mean {statistics.mean(s):.1f}), faster in both {f} "
                  f"(mean {statistics.mean(f):.1f}), of {sorted(set(t[2] for t in totals[c]))} cases")
        print(f"\n2. Over the {2 * len(rounds)} cells of a comparison:")
        per = {}
        for c in ("aa", "ab"):
            table = {}
            for r in rounds:
                for o in ("ab", "ba"):
                    for case, (base, cand) in cells(runs[(r, c, o)], stage, key).items():
                        table.setdefault(case, []).append((base, cand))
            per[c] = {case: v for case, v in table.items() if len(v) == 2 * len(rounds)}
            always_slower = sorted(case for case, v in per[c].items() if all(cand > base for base, cand in v))
            always_faster = sorted(case for case, v in per[c].items() if all(cand < base for base, cand in v))
            label = "A/A" if c == "aa" else "A/B"
            print(f"{label}: {len(per[c])} cases in every cell; repeatedly slower {len(always_slower)}, repeatedly faster {len(always_faster)}")
            for case in always_slower + always_faster:
                d = [cand - base for base, cand in per[c][case]]
                base_median = statistics.median(base for base, _ in per[c][case])
                print(f"   {'slower' if d[0] > 0 else 'faster'} {case}: median {statistics.median(d):+.3f} ms on {base_median:.3f} ms; "
                      f"cells {' '.join(f'{x:+.2f}' for x in d)}")
            slower_counts = [sum(1 for base, cand in v if cand > base) for v in per[c].values()]
            histogram = [slower_counts.count(k) for k in range(2 * len(rounds) + 1)]
            print(f"   cases by number of cells in which the candidate role is slower (0..{2 * len(rounds)}): {histogram}")
            deltas = [statistics.median(cand - base for base, cand in v) for v in per[c].values()]
            relative = [statistics.median((cand - base) / base for base, cand in v) for v in per[c].values() if all(b > 0 for b, _ in v)]
            print(f"   median over cases of the per-case median difference: {statistics.median(deltas):+.4f} ms, {100 * statistics.median(relative):+.2f}%")
        if stage == "pressure":
            slow = sorted(case for case, v in per["ab"].items() if statistics.median(base for base, _ in v) >= SLOW_MS)
            print(f"\n3. Cases with a base pressure p50 of {SLOW_MS:.0f} ms or more are listed for {name}:" if key == "p50Ms" else
                  f"\n3. The same cases, {name}:")
            if key == "p50Ms":
                globals()["SLOW_CASES"] = slow
            print("| Case | A/A base → copy, median (cells slower) | A/B base → candidate, median (cells slower) | A/B median difference |")
            print("| --- | --- | --- | --- |")
            for case in globals().get("SLOW_CASES", slow):
                parts = []
                for c in ("aa", "ab"):
                    v = per[c][case]
                    parts.append(f"{statistics.median(b for b, _ in v):.1f} → {statistics.median(x for _, x in v):.1f} "
                                 f"({sum(1 for b, x in v if x > b)}/{len(v)})")
                v = per["ab"][case]
                d = statistics.median(x - b for b, x in v)
                print(f"| `{case}` | {parts[0]} | {parts[1]} | {d:+.1f} ms ({100 * d / statistics.median(b for b, _ in v):+.1f}%) |")

print("\n## 5. Resources per arm (base role → candidate role), every run")
print("| Run | load CPU s | load peak RSS GiB | query-lifetime CPU s | query-lifetime peak RSS GiB |")
print("| --- | --- | --- | --- | --- |")
summary = {}
for (r, c, o), data in sorted(runs.items()):
    row = []
    for path, scale, name in ((("loading", "lifetime", "cpuSeconds"), 1.0, "load CPU"),
                              (("loading", "lifetime", "kernelPeakRssBytes"), 2.0 ** 30, "load peak RSS"),
                              (("queryLifecycle", "cpuSeconds"), 1.0, "query-lifetime CPU"),
                              (("queryLifecycle", "kernelPeakRssBytes"), 2.0 ** 30, "query-lifetime peak RSS")):
        values = []
        for arm in ("base", "candidate"):
            v = data["arms"][arm]
            for step in path:
                v = v[step]
            values.append(v / scale)
        summary.setdefault((c, name), []).append(values)
        row.append(f"{values[0]:.2f} → {values[1]:.2f} ({100 * (values[1] / values[0] - 1):+.1f}%)")
    print(f"| r{r} {'A/A' if c == 'aa' else 'A/B'} {o} | " + " | ".join(row) + " |")
for (c, name), values in sorted(summary.items()):
    ratios = [100 * (cand / base - 1) for base, cand in values]
    print(f"{'A/A' if c == 'aa' else 'A/B'} {name}: per run {' '.join(f'{x:+.1f}%' for x in ratios)}; median {statistics.median(ratios):+.1f}%; "
          f"runs above +5%: {sum(1 for x in ratios if x > 5)} of {len(ratios)}")
