"""Prints the statistics declared in PROTOCOL.md from runs/r<n>-<arm>/."""
import collections, json, os, statistics
HERE = os.path.dirname(os.path.abspath(__file__))
def rank(v, q):
    o = sorted(v); return o[max(0, -(-len(o) * q // 100) - 1)]
runs = []
for name in sorted(os.listdir(f"{HERE}/runs"), key=lambda n: int(n[1:].split("-")[0])):
    arm = name.split("-")[1]; per = collections.defaultdict(list); bad = 0; dig = collections.defaultdict(set)
    for l in open(f"{HERE}/runs/{name}/requests.tsv"):
        st, k, case, t0, t1, status, d = l.rstrip("\n").split("\t")
        if status != "200": bad += 1; continue
        dig[case].add(d)
        if st == "pressure": per[case].append((int(t1) - int(t0)) / 1e6)
    s = json.load(open(f"{HERE}/runs/{name}/summary.json")); p = s["stages"][2]
    runs.append((name, arm, per, p["wallSeconds"], (p["utime"] + p["stime"]) / s["tick"], bad, dig))
cases = [c["id"] for c in json.load(open(f"{HERE}/queries.json"))]
print(f"runs {len(runs)}; failed requests {sum(r[5] for r in runs)}; body hashes per case over all runs: "
      f"{ {c: len(set().union(*[r[6][c] for r in runs])) for c in cases} }\n")
print("| Run | wall s | server CPU s | " + " | ".join(f"`{c}` p50 / p95" for c in cases) + " |")
print("| --- | ---: | ---: |" + " --- |" * len(cases))
for name, arm, per, wall, cpu, bad, dig in runs:
    print(f"| {name} | {wall:.1f} | {cpu:.1f} | " + " | ".join(f"{rank(per[c],50):.0f} / {rank(per[c],95):.0f}" for c in cases) + " |")
tol = lambda x: max(100.0, 0.05 * x)
def verdict(base, cand):
    slower = [[y > x + tol(x) for x in base] for y in cand]
    return "FAIL" if all(all(r) for r in slower) else "PASS" if not any(any(r) for r in slower) else "INDETERMINATE"
print()
pairs = [(runs[i], runs[i + 1]) for i in range(0, len(runs) - 1, 2)]
for c in cases:
    for q in (50, 95):
        e = [rank(r[2][c], q) for r in runs if r[1] == "E"]; f = [rank(r[2][c], q) for r in runs if r[1] == "F"]
        pe = rank([x for r in runs if r[1] == "E" for x in r[2][c]], q); pf = rank([x for r in runs if r[1] == "F" for x in r[2][c]], q)
        above = sum(1 for a, b in pairs if rank((b if b[1] == "F" else a)[2][c], q) > rank((a if a[1] == "E" else b)[2][c], q))
        print(f"- `{c}` p{q}: E runs {' '.join(f'{x:.0f}' for x in e)}; F runs {' '.join(f'{x:.0f}' for x in f)}; "
              f"F against E {verdict(e, f)}; pairs with F above E {above}/{len(pairs)}; pooled {pe:.0f} → {pf:.0f} ms ({pf-pe:+.0f}, {100*(pf/pe-1):+.2f}%)")
for label, i in (("wall s", 3), ("server CPU s", 4)):
    e = [r[i] for r in runs if r[1] == "E"]; f = [r[i] for r in runs if r[1] == "F"]
    print(f"- pressure stage {label}: E median {statistics.median(e):.1f} ({min(e):.1f} to {max(e):.1f}), F median {statistics.median(f):.1f} ({min(f):.1f} to {max(f):.1f}), {100*(statistics.median(f)/statistics.median(e)-1):+.2f}%")
