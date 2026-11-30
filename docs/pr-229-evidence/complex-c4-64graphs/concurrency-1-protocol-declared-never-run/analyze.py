"""Prints the statistics declared in /tmp/claude-0/cx2/PROTOCOL.md from runs/b<block>-<arm>/, and nothing else."""
import collections, json, os, statistics

ROOT = os.path.dirname(os.path.abspath(__file__))
HERE = os.path.join(ROOT, "runs")
TICK = os.sysconf("SC_CLK_TCK")
NAME = {"A": "A (base 70f908c)", "C": "A' (base copy)", "B": "B (2e68eda)", "D": "D (Attempts 334-336)"}
ARMS = "ACBD"


def rank(values, q):
    ordered = sorted(values)
    return ordered[max(0, -(-len(ordered) * q // 100) - 1)]


runs, hwm, digests, failures = {}, {}, collections.defaultdict(lambda: collections.defaultdict(set)), []
for name in sorted(os.listdir(HERE)):
    block, arm = name[1:].split("-")
    path = os.path.join(HERE, name)
    per = collections.defaultdict(list)
    if os.path.exists(f"{path}/requests.tsv"):
        for line in open(f"{path}/requests.tsv"):
            k, case, ms, ticks, anon, status, digest = line.rstrip("\n").split("\t")
            if status != "200":
                failures.append(f"{name}: {case} {status} {digest}")
                continue
            per[case].append((float(ms), int(ticks) / TICK, int(anon) / 1048576))
            digests[case][arm].add(digest)
    summary = json.load(open(f"{path}/summary.json")) if os.path.exists(f"{path}/summary.json") else {}
    if not summary.get("vmHwmKb"):
        failures.append(f"{name}: server not alive at the end")
    runs[(int(block), arm)] = per
    hwm[(int(block), arm)] = (summary.get("vmHwmKb") or 0) / 1048576
blocks = sorted({b for b, _ in runs})
cases = [c["id"] for c in json.load(open(os.path.join(ROOT, "queries.json")))]
differing = sorted(c for c, d in digests.items() if len(set().union(*d.values())) != 1)
print("## The six complex queries, one request at a time, four arms\n")
print(f"runs {len(runs)} of 16; blocks {blocks}; samples per case and run "
      f"{sorted({len(v) for r in runs.values() for v in r.values()})}; failures: {failures or 'none'}; "
      f"cases whose body hash differs between runs or arms: {differing or 'none'}")
print("\n| Case | Arm | p50 ms | p95 ms | min | max | CPU s / request | RssAnon GiB: median, highest |")
print("| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |")
pooled = {}
for c in cases:
    for arm in ARMS:
        rows = [x for b in blocks for x in runs[(b, arm)][c]]
        ms = [x[0] for x in rows]
        pooled[(c, arm)] = (rank(ms, 50), rank(ms, 95), statistics.mean(x[1] for x in rows))
        print(f"| `{c}` | {NAME[arm]} | {rank(ms, 50):.1f} | {rank(ms, 95):.1f} | {min(ms):.1f} | {max(ms):.1f} | "
              f"{statistics.mean(x[1] for x in rows):.2f} | {statistics.median(x[2] for x in rows):.2f}, "
              f"{max(x[2] for x in rows):.2f} |")
print("\n| Case | Pair | per-run medians, first | per-run medians, second | verdict | blocks second above first "
      "| pooled p50 | pooled p95 | CPU / request |")
print("| --- | --- | --- | --- | --- | ---: | ---: | ---: | ---: |")
for c in cases:
    for first, second in (("A", "C"), ("A", "B"), ("A", "D"), ("B", "D")):
        base = [statistics.median(x[0] for x in runs[(b, first)][c]) for b in blocks]
        cand = [statistics.median(x[0] for x in runs[(b, second)][c]) for b in blocks]
        slower = [[y > x + max(100.0, 0.05 * x) for x in base] for y in cand]
        v = "FAIL" if all(all(r) for r in slower) else "PASS" if not any(any(r) for r in slower) else "INDETERMINATE"
        pf, ps = pooled[(c, first)], pooled[(c, second)]
        print(f"| `{c}` | {first} → {NAME[second]} | {' '.join(f'{x:.0f}' for x in base)} | "
              f"{' '.join(f'{x:.0f}' for x in cand)} | {v} | {sum(y > x for x, y in zip(base, cand))}/{len(blocks)} | "
              f"{100 * (ps[0] / pf[0] - 1):+.2f}% | {100 * (ps[1] / pf[1] - 1):+.2f}% | {100 * (ps[2] / pf[2] - 1):+.2f}% |")
print()
for arm in ARMS:
    v = [hwm[(b, arm)] for b in blocks]
    print(f"- VmHWM {NAME[arm]}: median {statistics.median(v):.2f} GiB, min {min(v):.2f}, max {max(v):.2f}")
