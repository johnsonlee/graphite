"""Part II of PROTOCOL.md: prints its declared statistics from sustained/b<block>-<arm>/, and nothing else."""
import collections, json, os, statistics

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "sustained")
NAME = {"A": "A (base)", "C": "A' (base copy)", "B": "B (head 2e68eda)"}
QS = (50, 95, 99)


def rank(ordered, q):
    return ordered[max(0, -(-len(ordered) * q // 100) - 1)]


runs, summaries, digests, failures = {}, {}, collections.defaultdict(set), []
for name in sorted(os.listdir(HERE)):
    block, arm = name[1:].split("-")
    path = os.path.join(HERE, name)
    if not os.path.exists(f"{path}/summary.json"):
        failures.append(name)
        continue
    summaries[(int(block), arm)] = json.load(open(f"{path}/summary.json"))
    per = collections.defaultdict(list)
    for line in open(f"{path}/requests.tsv"):
        k, case, t0, t1, status, digest = line.rstrip("\n").split("\t")
        if status != "200":
            failures.append(f"{name}: {case} {status} {digest}")
            continue
        per[case].append((int(t1) - int(t0)) / 1e6)
        digests[case].add(digest)
    runs[(int(block), arm)] = {case: sorted(v) for case, v in per.items()}
blocks = sorted({b for b, _ in runs})
cases = sorted(runs[(blocks[0], "A")])
print("## Part II: sustained closed-loop load, concurrency 4\n")
print(f"runs {len(runs)} of 18; blocks {blocks}; cases {len(cases)}; samples per case and run "
      f"{sorted({len(v) for r in runs.values() for v in r.values()})}; failures: {failures or 'none'}; "
      f"cases whose body hash differs between runs: {sorted(c for c, d in digests.items() if len(d) != 1) or 'none'}")

print("\n| Arm | requests/s | server CPU s | VmHWM MiB |")
print("| --- | --- | --- | --- |")
for arm in "ACB":
    s = [summaries[(b, arm)] for b in blocks]
    rps = [x["recorded"] / x["wallSeconds"] for x in s]
    cpu = [x["cpuSeconds"] for x in s]
    hwm = [x["vmHwmKb"] / 1024 for x in s]
    cell = lambda v, d: f"median {statistics.median(v):.{d}f}, min {min(v):.{d}f}, max {max(v):.{d}f}"
    print(f"| {NAME[arm]} | {cell(rps, 1)} | {cell(cpu, 2)} | {cell(hwm, 1)} |")
for key, label, f in (("rps", "requests/s", lambda x: x["recorded"] / x["wallSeconds"]),
                      ("cpu", "server CPU", lambda x: x["cpuSeconds"]), ("hwm", "VmHWM", lambda x: x["vmHwmKb"])):
    for other in "CB":
        v = [100 * (f(summaries[(b, other)]) / f(summaries[(b, "A")]) - 1) for b in blocks]
        print(f"- {label}, {NAME[other]} / A per block: " + " ".join(f"{x:+.2f}%" for x in v)
              + f"; median {statistics.median(v):+.2f}%")

pooled = {arm: {c: sorted(x for b in blocks for x in runs[(b, arm)][c]) for c in cases} for arm in "ACB"}
for q in QS:
    print(f"\n### p{q}")
    for other in "CB":
        verdicts = collections.Counter()
        listed = []
        all_slower = none_slower = pooled_higher = 0
        ratios = []
        for c in cases:
            base = [rank(runs[(b, "A")][c], q) for b in blocks]
            cand = [rank(runs[(b, other)][c], q) for b in blocks]
            slower_by_t = [[y > x + max(100.0, 0.05 * x) for x in base] for y in cand]
            if all(all(row) for row in slower_by_t):
                v = "FAIL"
            elif not any(any(row) for row in slower_by_t):
                v = "PASS"
            else:
                v = "INDETERMINATE"
            verdicts[v] += 1
            if v != "PASS":
                listed.append((c, v, base, cand))
            paired = [y > x for x, y in zip(base, cand)]
            all_slower += all(paired)
            none_slower += not any(paired)
            pa, pb = rank(pooled["A"][c], q), rank(pooled[other][c], q)
            pooled_higher += pb > pa
            ratios.append(100 * (pb / pa - 1))
        print(f"- {NAME[other]} against A: PASS {verdicts['PASS']}, INDETERMINATE {verdicts['INDETERMINATE']}, "
              f"FAIL {verdicts['FAIL']} of {len(cases)}; without tolerance: above the base of the same block in all "
              f"six blocks {all_slower}, in none {none_slower}; pooled value higher in {pooled_higher}; pooled "
              f"ratio over cases median {statistics.median(ratios):+.2f}%, min {min(ratios):+.2f}%, "
              f"max {max(ratios):+.2f}%")
        for c, v, base, cand in listed:
            print(f"  - {v} `{c}`: base {' '.join(f'{x:.1f}' for x in base)}; candidate "
                  f"{' '.join(f'{x:.1f}' for x in cand)}")

print("\n### Pooled quantiles (3,000 samples per case and arm), cases whose base p50 is 50 ms or more, and the "
      "two named cases\n")
print("| Case | A p50 | A' p50 | B p50 | A p95 | A' p95 | B p95 | A p99 | A' p99 | B p99 |")
print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
for c in cases:
    if rank(pooled["A"][c], 50) >= 50 or c in ("shape-group-count", "shape-with-aggregate"):
        cells = [f"{rank(pooled[arm][c], q):.1f}" for q in QS for arm in "ACB"]
        print(f"| `{c}` | " + " | ".join(cells) + " |")
json.dump({arm: {c: {f"p{q}": rank(pooled[arm][c], q) for q in QS} for c in cases} for arm in "ACB"},
          open(os.path.join(os.path.dirname(HERE), "sustained-pooled.json"), "w"), indent=1)
