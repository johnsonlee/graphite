"""Judges the AB and BA pressure reports by the repository's rules (CLAUDE.md): latency tolerance 100 ms or 5%,
p50 and p95 as intervals over the two base and two candidate cells, a cheap case's tail from the isolated stage with the
pressure p95 as a collision bound, CPU and RSS within 5%."""
import json, sys
runs = {o: json.load(open(f"/tmp/claude-0/p6/q-{o}/report.json")) for o in ("ab", "ba")}
def cells(stage, key):
    out = {}
    for o, r in runs.items():
        for t in r["timings"]:
            if t["stage"] == stage and t["base"].get(key) is not None and t["candidate"].get(key) is not None:
                out.setdefault(t["case"], {"base": [], "candidate": []})
                out[t["case"]]["base"].append(t["base"][key]); out[t["case"]]["candidate"].append(t["candidate"][key])
    return out
tol = lambda b: max(100.0, 0.05 * b)
def verdict(base, cand, over=lambda c, b: c > b + tol(b)):
    pairs = [over(c, b) for c in cand for b in base]
    return "FAIL" if all(pairs) else "PASS" if not any(pairs) else "INDETERMINATE"
p50, p95 = cells("pressure", "p50Ms"), cells("pressure", "p95Ms")
iso95 = cells("isolated", "p95Ms")
rows, counts = [], {}
for case in sorted(p50):
    b50, c50 = p50[case]["base"], p50[case]["candidate"]
    v50 = verdict(b50, c50)
    cheap = max(b50) < 50.0 and case in iso95
    if cheap:
        v95 = verdict(iso95[case]["base"], iso95[case]["candidate"])
        vc = verdict(p95[case]["base"], p95[case]["candidate"], lambda c, b: c > max(2 * b, b + 250.0))
    else:
        v95, vc = verdict(p95[case]["base"], p95[case]["candidate"]), "-"
    rows.append((case, b50, c50, p95[case]["base"], p95[case]["candidate"], cheap, v50, v95, vc))
    for name, v in (("p50", v50), ("p95", v95), ("collision", vc)):
        counts.setdefault(name, {}).setdefault(v, 0); counts[name][v] += 1
print("cases", len(rows), "complete", [r["complete"] for r in runs.values()], "errors", [len(r["errors"]) for r in runs.values()])
print("verdict counts", json.dumps(counts))
fmt = lambda xs: "/".join(f"{x:.1f}" for x in xs)
print("\nnot PASS:")
for row in rows:
    if row[6] != "PASS" or row[7] != "PASS" or row[8] not in ("PASS", "-"):
        print(f"  {row[0]}: p50 {fmt(row[1])} -> {fmt(row[2])} [{row[6]}]; p95 {fmt(row[3])} -> {fmt(row[4])} [{row[7]}{' isolated' if row[5] else ''}]; collision [{row[8]}]")
print("\nslowest cases (base pressure p50 >= 50 ms), ms, base AB/BA -> candidate AB/BA:")
for row in rows:
    if max(row[1]) >= 50:
        print(f"  {row[0]:38s} p50 {fmt(row[1])} -> {fmt(row[2])}   p95 {fmt(row[3])} -> {fmt(row[4])}   {row[6]}/{row[7]}")
for case in ("shape-group-count", "shape-count-traversal", "shape-with-aggregate"):
    if case in iso95: print(f"  isolated p95 {case}: {fmt(iso95[case]['base'])} -> {fmt(iso95[case]['candidate'])}")
# The stricter reading (no tolerance): where the candidate is slower than the base in both orders.
print("\nwithout a tolerance: cases slower in both orders, ms (AB, BA):")
for name, table in (("p50", p50), ("p95", p95)):
    slower = [(c, [cand - base for base, cand in zip(v["base"], v["candidate"])]) for c, v in sorted(table.items())
              if all(cand > base for base, cand in zip(v["base"], v["candidate"]))]
    faster = sum(1 for v in table.values() if all(cand < base for base, cand in zip(v["base"], v["candidate"])))
    print(f"  pressure {name}: slower in both orders {len(slower)}, faster in both {faster}, direction follows the order {len(table) - len(slower) - faster}")
    for c, d in sorted(slower, key=lambda x: -min(x[1]))[:12]:
        print(f"    {c:44s} +{d[0]:.2f} +{d[1]:.2f}   base {fmt(table[c]['base'])}")
print("\nresources (base AB/BA -> candidate AB/BA):")
def res(path, scale=1.0):
    out = {"base": [], "candidate": []}
    for o, r in runs.items():
        for arm in out:
            v = r["arms"][arm]
            for k in path: v = v[k]
            out[arm].append(v * scale)
    return out
for name, path, scale, unit in (("load CPU", ("loading", "lifetime", "cpuSeconds"), 1, "s"),
                                ("load peak RSS", ("loading", "lifetime", "kernelPeakRssBytes"), 1 / 2**30, "GiB"),
                                ("query-lifetime CPU", ("queryLifecycle", "cpuSeconds"), 1, "s"),
                                ("query-lifetime peak RSS", ("queryLifecycle", "kernelPeakRssBytes"), 1 / 2**30, "GiB"),
                                ("pressure CPU", ("pressure", "cpuSeconds"), 1, "s"),
                                ("pressure wall", ("pressure", "wallMs"), 1 / 1000, "s")):
    r = res(path, scale)
    deltas = [f"{(c / b - 1) * 100:+.1f}%" for b, c in zip(r["base"], r["candidate"])]
    limit = verdict(r["base"], r["candidate"], lambda c, b: c > b * 1.05)
    print(f"  {name:24s} {'/'.join(f'{x:.2f}' for x in r['base'])} -> {'/'.join(f'{x:.2f}' for x in r['candidate'])} {unit}  per order {'/'.join(deltas)}  within +5%: {limit}")

# The isolated stage (one worker, 40 samples a case): the engine's own latency, without collisions.
import statistics
print("\nisolated stage, candidate minus base, ms:")
for key in ("p50Ms", "p95Ms"):
    iso = {c: v for c, v in cells("isolated", key).items() if len(v["base"]) == 2 and len(v["candidate"]) == 2}
    d_ab = [v["candidate"][0] - v["base"][0] for v in iso.values()]
    d_ba = [v["candidate"][1] - v["base"][1] for v in iso.values()]
    both_slower = sum(1 for a, b in zip(d_ab, d_ba) if a > 0 and b > 0)
    both_faster = sum(1 for a, b in zip(d_ab, d_ba) if a < 0 and b < 0)
    print(f"  {key}: cases {len(iso)}; median delta AB {statistics.median(d_ab):+.3f} BA {statistics.median(d_ba):+.3f}; "
          f"mean AB {statistics.mean(d_ab):+.3f} BA {statistics.mean(d_ba):+.3f}; slower in both {both_slower}, faster in both {both_faster}")
    base_med = statistics.median([b for v in iso.values() for b in v["base"]])
    print(f"    median base {key} {base_med:.3f}")
worst = sorted(((min(v["candidate"][i] - v["base"][i] for i in (0, 1)), c, v) for c, v in cells("isolated", "p50Ms").items()
                if len(v["base"]) == 2 and len(v["candidate"]) == 2), reverse=True)[:8]
for d, c, v in worst:
    print(f"    {c:46s} p50 {fmt(v['base'])} -> {fmt(v['candidate'])}")
