"""Prints the statistics PROTOCOL.md declares from run-<n>-<arm>/result.json."""
import glob, json, os, statistics
HERE = os.path.dirname(os.path.abspath(__file__))
runs = {"A": [], "B": []}
for path in sorted(glob.glob(f"{HERE}/run-*-*/result.json"), key=lambda p: int(p.split("run-")[1].split("-")[0])):
    r = json.load(open(path)); arm = os.path.basename(os.path.dirname(path)).split("-")[2]
    runs[arm].append(r)
    print(f"- {r['label']}: exit {r['exit']}, peak VmHWM {r['peak']['VmHWM']:,} B ({r['peak']['VmHWM']/2**30:.3f} GiB), "
          f"fork CPU {r['peak']['cpu_s']:.1f} s, wall {r['wall_s']:.1f} s")
NAME = {"A": "A (base 70f908c)", "B": "B (head 2e68eda)"}
for key, label, f, unit, scale in (("hwm", "peak VmHWM", lambda r: r["peak"]["VmHWM"], "GiB", 2**30),
                                   ("cpu", "fork CPU", lambda r: r["peak"]["cpu_s"], "s", 1),
                                   ("wall", "wall", lambda r: r["wall_s"], "s", 1)):
    v = {arm: [f(r) / scale for r in runs[arm]] for arm in "AB"}
    for arm in "AB":
        print(f"- {label}, {NAME[arm]} (n={len(v[arm])}): median {statistics.median(v[arm]):.3f} {unit}, "
              f"min {min(v[arm]):.3f}, max {max(v[arm]):.3f}; max/min {100*(max(v[arm])/min(v[arm])-1):+.1f}%")
    print(f"- {label}, ratio of medians B/A: {100*(statistics.median(v['B'])/statistics.median(v['A'])-1):+.2f}%")
    if key != "wall":
        for limit in (0.05, 0.10):
            verdict = ("PASS" if max(v["B"]) <= (1 + limit) * min(v["A"]) else
                       "FAIL" if min(v["B"]) > (1 + limit) * max(v["A"]) else "INDETERMINATE")
            print(f"- {label}, limit {limit:.0%}: {verdict}")
