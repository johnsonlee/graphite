"""Prints the statistics declared in PROTOCOL-seeds.md from seeds/s<seed>-<arm>/, and nothing else."""
import collections, json, os, statistics
ROOT = os.path.dirname(os.path.abspath(__file__)); HERE = os.path.join(ROOT, "seeds")
def rank(v, q):
    o = sorted(v); return o[max(0, -(-len(o) * q // 100) - 1)]
def verdict(base, cand, lim):
    s = [[y > x * (1 + lim) for x in base] for y in cand]
    return "FAIL" if all(all(r) for r in s) else "PASS" if not any(any(r) for r in s) else "INDETERMINATE"
runs, lat, failures = {}, collections.defaultdict(list), []
for name in sorted(os.listdir(HERE)):
    seed, arm = name[1:].split("-")
    s = json.load(open(f"{HERE}/{name}/summary.json")); p = s["stages"][2]
    assert s["pressureSeed"] == int(seed)
    runs[(int(seed), arm)] = {"anon": p["peakRssAnonKb"] / 1048576, "hwm": (s["vmHwmKb"] or 0) / 1048576,
                              "wall": p["wallSeconds"], "cpu": (p["utime"] + p["stime"]) / s["tick"], "minflt": p["minflt"] / 1e6}
    for line in open(f"{HERE}/{name}/requests.tsv"):
        stage, k, case, t0, t1, status, digest = line.rstrip("\n").split("\t")
        if status != "200": failures.append(f"{name} {case} {status}")
        elif stage == "pressure": lat[(case, arm)].append((int(t1) - int(t0)) / 1e6)
seeds = sorted({s for s, _ in runs})
print(f"## Part 2: other request orders\n\nruns {len(runs)} of 8; seeds {seeds}; failures: {failures or 'none'}\n")
print("| Seed | " + " | ".join(f"{m} A | {m} D | D/A" for m in ("highest RssAnon GiB", "VmHWM GiB", "wall s", "CPU s", "minor faults M")) + " |")
print("| --- |" + " ---: |" * 15)
for s in seeds:
    cells = []
    for k in ("anon", "hwm", "wall", "cpu", "minflt"):
        a, d = runs[(s, "A")][k], runs[(s, "D")][k]
        cells += [f"{a:.2f}", f"{d:.2f}", f"{100 * (d / a - 1):+.2f}%"]
    print(f"| {s} | " + " | ".join(cells) + " |")
print()
for k, label in (("anon", "highest RssAnon"), ("hwm", "VmHWM"), ("cpu", "server CPU")):
    a = [runs[(s, "A")][k] for s in seeds]; d = [runs[(s, "D")][k] for s in seeds]
    r = [100 * (y / x - 1) for x, y in zip(a, d)]
    print(f"- {label}, D against A: above A in {sum(x > 0 for x in r)} of {len(r)} seeds; ratio median {statistics.median(r):+.2f}%, "
          f"from {min(r):+.2f}% to {max(r):+.2f}%; interval verdict at 5%: {verdict(a, d, 0.05)}, at 10%: {verdict(a, d, 0.10)}")
print("\n| Case | A p50 | D p50 | A p95 | D p95 |\n| --- | ---: | ---: | ---: | ---: |")
for c in [x["id"] for x in json.load(open(f"{ROOT}/queries.json"))]:
    print(f"| `{c}` | {rank(lat[(c, 'A')], 50):.0f} | {rank(lat[(c, 'D')], 50):.0f} | {rank(lat[(c, 'A')], 95):.0f} | {rank(lat[(c, 'D')], 95):.0f} |")
