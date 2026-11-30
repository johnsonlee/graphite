"""Part III-b of /tmp/claude-0/cx/PROTOCOL.md: prints its declared statistics from runs/b<block>-<arm>/."""
import collections, json, os, statistics

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "runs")
TICK = os.sysconf("SC_CLK_TCK")
NAME = {"A": "A (base)", "C": "A' (base copy)", "B": "B (head 2e68eda)"}


def rank(values, q):
    ordered = sorted(values)
    return ordered[max(0, -(-len(ordered) * q // 100) - 1)]


runs, hwm, digests, failures = {}, {}, collections.defaultdict(set), []
for name in sorted(os.listdir(HERE)):
    block, arm = name[1:].split("-")
    path = os.path.join(HERE, name)
    per = collections.defaultdict(list)
    for line in open(f"{path}/requests.tsv"):
        k, case, ms, ticks, anon, status, digest = line.rstrip("\n").split("\t")
        if status != "200":
            failures.append(f"{name}: {case} {status} {digest}")
            continue
        per[case].append((float(ms), int(ticks) / TICK, int(anon) / 1048576))
        digests[case].add(digest)
    summary = json.load(open(f"{path}/summary.json")) if os.path.exists(f"{path}/summary.json") else {}
    if not summary.get("vmHwmKb"):
        failures.append(f"{name}: server not alive at the end")
    runs[(int(block), arm)] = per
    hwm[(int(block), arm)] = (summary.get("vmHwmKb") or 0) / 1048576
blocks = sorted({b for b, _ in runs})
cases = list(json.load(open(os.path.join(os.path.dirname(HERE), "queries.json"))))
cases = [c["id"] for c in cases]
print("## Part III-b: the six complex queries, one request at a time\n")
print(f"runs {len(runs)} of 18; blocks {blocks}; samples per case and run "
      f"{sorted({len(v) for r in runs.values() for v in r.values()})}; failures: {failures or 'none'}; "
      f"cases whose body hash differs between runs: {sorted(c for c, d in digests.items() if len(d) != 1) or 'none'}")
print("\n| Case | Arm | p50 ms | p95 ms | min | max | CPU s / request | RssAnon GiB: median, highest |")
print("| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |")
for c in cases:
    for arm in "ACB":
        rows = [x for b in blocks for x in runs[(b, arm)][c]]
        ms = [x[0] for x in rows]
        print(f"| `{c}` | {NAME[arm]} | {rank(ms, 50):.1f} | {rank(ms, 95):.1f} | {min(ms):.1f} | {max(ms):.1f} | "
              f"{statistics.mean(x[1] for x in rows):.2f} | {statistics.median(x[2] for x in rows):.2f}, "
              f"{max(x[2] for x in rows):.2f} |")
print("\n| Case | Pair | per-run medians, base | per-run medians, candidate | verdict | blocks candidate above base |")
print("| --- | --- | --- | --- | --- | ---: |")
for c in cases:
    base = [statistics.median(x[0] for x in runs[(b, "A")][c]) for b in blocks]
    for other in "CB":
        cand = [statistics.median(x[0] for x in runs[(b, other)][c]) for b in blocks]
        slower = [[y > x + max(100.0, 0.05 * x) for x in base] for y in cand]
        v = "FAIL" if all(all(r) for r in slower) else "PASS" if not any(any(r) for r in slower) else "INDETERMINATE"
        print(f"| `{c}` | A → {NAME[other]} | {' '.join(f'{x:.0f}' for x in base)} | "
              f"{' '.join(f'{x:.0f}' for x in cand)} | {v} | {sum(y > x for x, y in zip(base, cand))}/{len(blocks)} |")
print()
for arm in "ACB":
    v = [hwm[(b, arm)] for b in blocks]
    print(f"- VmHWM {NAME[arm]}: median {statistics.median(v):.2f} GiB, min {min(v):.2f}, max {max(v):.2f}")
