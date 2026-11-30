"""Prints the statistics declared in /tmp/claude-0/c4s3/PROTOCOL.md from runs/b<block>-<arm>/, and nothing else."""
import collections, json, os, statistics, sys

ROOT = os.path.dirname(os.path.abspath(__file__))
HERE = os.path.join(ROOT, sys.argv[1] if len(sys.argv) > 1 else "runs")
NAME = {"A": "A (base 70f908c)", "C": "A' (base copy)", "E": "E (10c6474, Attempt337)", "F": "F (Attempt339)"}
ARMS = "ACEF"
PAIRS = (("A", "C"), ("A", "E"), ("A", "F"), ("E", "F"))
QS = (50, 95, 99)


def rank(values, q):
    ordered = sorted(values)
    return ordered[max(0, -(-len(ordered) * q // 100) - 1)]


def verdict(base, cand, tolerance):
    slower = [[y > x + tolerance(x) for x in base] for y in cand]
    return "FAIL" if all(all(r) for r in slower) else "PASS" if not any(any(r) for r in slower) else "INDETERMINATE"


latency = lambda x: max(100.0, 0.05 * x)
runs, summaries, digests, failures = {}, {}, collections.defaultdict(set), []
position = {}
for name in sorted(os.listdir(HERE)):
    block, arm = name[1:].split("-")
    path = os.path.join(HERE, name)
    per = collections.defaultdict(list)
    for line in open(f"{path}/requests.tsv"):
        stage, k, case, t0, t1, status, digest = line.rstrip("\n").split("\t")
        if status != "200":
            failures.append(f"{name}: {stage} {case} {status} {digest}")
            continue
        digests[case].add(digest)
        if stage == "pressure":
            per[case].append((int(t1) - int(t0)) / 1e6)
            position[(int(block), arm, case, int(k))] = (int(t1) - int(t0)) / 1e6
    if not os.path.exists(f"{path}/summary.json"):
        failures.append(f"{name}: no summary")
        continue
    summary = json.load(open(f"{path}/summary.json"))
    if not summary.get("vmHwmKb"):
        failures.append(f"{name}: server not alive at the end")
    runs[(int(block), arm)] = per
    summaries[(int(block), arm)] = summary
blocks = sorted({b for b, _ in runs})
cases = [c["id"] for c in json.load(open(os.path.join(ROOT, "queries.json")))]
print("## The six complex queries at concurrency 4 over 16 graphs, four arms, the harness's request order\n")
print(f"runs {len(runs)} of 16; blocks {blocks}; pressure samples per case and run "
      f"{sorted({len(v) for r in runs.values() for v in r.values()})}; failures: {failures or 'none'}; "
      f"cases whose body hash differs between requests, runs or arms: "
      f"{sorted(c for c, d in digests.items() if len(d) != 1) or 'none'}")


def resource(key):
    def get(s):
        p, tick = s["stages"][2], s["tick"]
        return {"wall": p["wallSeconds"], "cpu": (p["utime"] + p["stime"]) / tick, "sys": p["stime"] / tick,
                "minflt": p["minflt"] / 1e6, "anon": p["peakRssAnonKb"] / 1048576, "hwm": s["vmHwmKb"] / 1048576}[key]
    return get


print("\n### The pressure stage of a run (600 requests)\n")
print("| Measure | " + " | ".join(NAME[a] for a in ARMS) + " |")
print("| --- |" + " --- |" * len(ARMS))
LABEL = {"wall": "wall s", "cpu": "server CPU s, user+system", "sys": "of it system s", "minflt": "minor faults, millions",
         "anon": "highest RssAnon sampled, GiB", "hwm": "VmHWM at the end, GiB"}
for key, label in LABEL.items():
    f = resource(key)
    cells = []
    for arm in ARMS:
        v = [f(summaries[(b, arm)]) for b in blocks]
        cells.append(f"{statistics.median(v):.2f} ({min(v):.2f} to {max(v):.2f})")
    print(f"| {label}: median (range) of the runs | " + " | ".join(cells) + " |")
print()
for key, label in LABEL.items():
    f = resource(key)
    for first, second in PAIRS:
        base = [f(summaries[(b, first)]) for b in blocks]
        cand = [f(summaries[(b, second)]) for b in blocks]
        per = [100 * (y / x - 1) for x, y in zip(base, cand)]
        line = (f"- {label}, {second if second != 'C' else chr(65) + chr(39)} against {first}, per block: "
                + " ".join(f"{x:+.2f}%" for x in per) + f"; median {statistics.median(per):+.2f}%")
        if key in ("cpu", "anon", "hwm"):
            line += ("; interval verdict at 5%: " + verdict(base, cand, lambda x: 0.05 * x)
                     + ", at 10%: " + verdict(base, cand, lambda x: 0.10 * x))
        print(line)

pooled = {(c, arm): sorted(x for b in blocks for x in runs[(b, arm)][c]) for c in cases for arm in ARMS}
print("\n### Latency per case, pooled over the runs of an arm\n")
print("| Case | Arm | p50 ms | p95 ms | p99 ms | min | max |")
print("| --- | --- | ---: | ---: | ---: | ---: | ---: |")
for c in cases:
    for arm in ARMS:
        v = pooled[(c, arm)]
        print(f"| `{c}` | {NAME[arm]} | " + " | ".join(f"{rank(v, q):.0f}" for q in QS) + f" | {v[0]:.0f} | {v[-1]:.0f} |")
for q in (50, 95):
    print(f"\n### p{q} of each run, interval verdicts\n")
    print(f"| Case | Pair | first arm's runs | second arm's runs | verdict | blocks second above first | pooled p{q} |")
    print("| --- | --- | --- | --- | --- | ---: | ---: |")
    for c in cases:
        for first, second in PAIRS:
            base = [rank(runs[(b, first)][c], q) for b in blocks]
            cand = [rank(runs[(b, second)][c], q) for b in blocks]
            pf, ps = rank(pooled[(c, first)], q), rank(pooled[(c, second)], q)
            print(f"| `{c}` | {first} → {NAME[second]} | {' '.join(f'{x:.0f}' for x in base)} | "
                  f"{' '.join(f'{x:.0f}' for x in cand)} | {verdict(base, cand, latency)} | "
                  f"{sum(y > x for x, y in zip(base, cand))}/{len(blocks)} | {ps - pf:+.0f} ms ({100 * (ps / pf - 1):+.2f}%) |")

print("\n### The same position of the queue in two arms of a block\n")
print("The queue is the same sequence in every run (the six cases in catalog order, 100 times), so the k-th request "
      "of a case in one arm has a counterpart in another. Per block: positions of 100 at which the second arm's "
      "request took longer, and the median of the paired differences in ms.\n")
print("| Case | pair | " + " | ".join(f"block {b}" for b in blocks) + " |")
print("| --- | --- |" + " --- |" * len(blocks))
for c in cases:
    for first, second in PAIRS:
        cells = []
        for b in blocks:
            d = [position[(b, second, c, k)] - position[(b, first, c, k)] for k in range(100)
                 if (b, first, c, k) in position and (b, second, c, k) in position]
            cells.append(f"{sum(1 for x in d if x > 0)} of {len(d)}, {statistics.median(d):+.0f}" if d else "none")
        print(f"| `{c}` | {first}→{second} | " + " | ".join(cells) + " |")
