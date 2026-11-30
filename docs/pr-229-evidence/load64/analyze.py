"""Prints every statistic PROTOCOL.md declares, and nothing else, from timing.tsv, cg.tsv and cold.tsv."""
import os, statistics, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
TICK = os.sysconf("SC_CLK_TCK")
NAME = {"A": "A (base)", "C": "A' (base copy)", "B": "B (head 2e68eda)"}


def units(path):
    rows = []
    for line in open(os.path.join(HERE, path)):
        f = line.rstrip("\n").split("\t")
        if len(f) != 10:
            print(f"FAILED UNIT RETAINED: {line.rstrip()}")
            continue
        rows.append(dict(block=int(f[0]), arm=f[1], user=int(f[2]) / TICK, sys=int(f[3]) / TICK, wall=float(f[4]),
                         hwm=int(f[5]) / 1024, anon=int(f[6]) / 1024, file=int(f[7]) / 1024, minflt=int(f[8]),
                         majflt=int(f[9])))
    for r in rows:
        r["cpu"] = r["user"] + r["sys"]
    return rows


def spread(values, unit, digits=2):
    return (f"median {statistics.median(values):.{digits}f}{unit}, min {min(values):.{digits}f}, "
            f"max {max(values):.{digits}f}")


def per_arm(rows):
    print("| Arm | n | CPU user+sys (s) | user (s) | system (s) | wall (s) | VmHWM (MiB) |")
    print("| --- | --- | --- | --- | --- | --- | --- |")
    for arm in "ACB":
        mine = [r for r in rows if r["arm"] == arm]
        cells = [spread([r[k] for r in mine], "", d) for k, d in
                 (("cpu", 2), ("user", 2), ("sys", 2), ("wall", 2), ("hwm", 1))]
        print(f"| {NAME[arm]} | {len(mine)} | " + " | ".join(cells) + " |")


def ratios(rows, key):
    out = {}
    blocks = sorted({r["block"] for r in rows})
    for other in "CB":
        values = []
        for b in blocks:
            cell = {r["arm"]: r[key] for r in rows if r["block"] == b}
            if "A" in cell and other in cell:
                values.append(cell[other] / cell["A"] - 1)
        out[other] = values
    return out


def per_block(rows, key, label, listing=False):
    for other, values in ratios(rows, key).items():
        pct = [100 * v for v in values]
        line = (f"- {label}, {NAME[other]} / A per block (n={len(pct)}): median {statistics.median(pct):+.2f}%, "
                f"min {min(pct):+.2f}%, max {max(pct):+.2f}%; above 0%: {sum(v > 0 for v in pct)}, "
                f"above +5%: {sum(v > 5 for v in pct)}, above +10%: {sum(v > 10 for v in pct)}")
        print(line)
        if listing:
            print("  values: " + " ".join(f"{v:+.2f}%" for v in pct))


def verdict(rows, key, label):
    base = [r[key] for r in rows if r["arm"] == "A"]
    for other in "CB":
        cand = [r[key] for r in rows if r["arm"] == other]
        for limit in (0.05, 0.10):
            if max(cand) <= (1 + limit) * min(base):
                v = "PASS"
            elif min(cand) > (1 + limit) * max(base):
                v = "FAIL"
            else:
                v = "INDETERMINATE"
            print(f"- {label}, {NAME[other]} against A, limit {limit:.0%}: {v} "
                  f"(candidate {min(cand):.2f}..{max(cand):.2f}, base {min(base):.2f}..{max(base):.2f})")


print("## Part 1: warm page cache\n")
warm = units("timing.tsv")
per_arm(warm)
print()
for key, label in (("cpu", "CPU user+sys"), ("user", "user CPU"), ("sys", "system CPU"), ("wall", "wall"),
                   ("hwm", "VmHWM")):
    per_block(warm, key, label, listing=key == "cpu")
print()
verdict(warm, "cpu", "CPU user+sys")
verdict(warm, "hwm", "VmHWM")
print("\nPosition of each arm in its block (median CPU s by position 1/2/3):")
for arm in "ACB":
    by = {1: [], 2: [], 3: []}
    order = {}
    for r in warm:
        order.setdefault(r["block"], []).append(r["arm"])
    for r in warm:
        if r["arm"] == arm:
            by[order[r["block"]].index(arm) + 1].append(r["cpu"])
    print(f"- {NAME[arm]}: " + " / ".join(f"{statistics.median(v):.2f} (n={len(v)})" for v in by.values()))

if os.path.exists(os.path.join(HERE, "cg.tsv")):
    print("\n## Part 2: instructions, start to readiness\n")
    totals = {}
    for line in open(os.path.join(HERE, "cg.tsv")):
        binary, total, source, took = line.rstrip("\n").split("\t")
        arm = "A" if "base-bin" in binary else "B"
        totals.setdefault(arm, []).append((int(total), source, took))
        print(f"- {NAME[arm]}: {int(total):,} instructions ({source}, {took})")
    if "A" in totals and "B" in totals:
        a = statistics.mean(t[0] for t in totals["A"])
        b = statistics.mean(t[0] for t in totals["B"])
        for arm in "AB":
            counts = [t[0] for t in totals[arm]]
            if len(counts) > 1:
                print(f"- spread between the two runs of {NAME[arm]}: {100 * (max(counts) / min(counts) - 1):.4f}%")
        print(f"- B / A: {100 * (b / a - 1):+.3f}% ({b - a:+,.0f} instructions)")

        def functions(source):
            text = subprocess.run(["callgrind_annotate", "--threshold=100", "--show-percs=no", source],
                                  capture_output=True, text=True).stdout
            out = {}
            for line in text.splitlines():
                parts = line.strip().split(None, 1)
                if len(parts) == 2 and parts[0].replace(",", "").isdigit() and ":" in parts[1]:
                    name = parts[1].split(":", 1)[1].split(" [")[0].strip()
                    out[name] = out.get(name, 0) + int(parts[0].replace(",", ""))
            return out
        fa, fb = functions(totals["A"][0][1]), functions(totals["B"][0][1])
        ta, tb = totals["A"][0][0], totals["B"][0][0]
        print("\n| Function (exclusive) | A | B | B − A | share of A's total |")
        print("| --- | --- | --- | --- | --- |")
        shown = 0
        for name in sorted(set(fa) | set(fb), key=lambda n: -abs(fb.get(n, 0) - fa.get(n, 0))):
            d = fb.get(name, 0) - fa.get(name, 0)
            if abs(d) <= 0.0005 * ta:
                break
            print(f"| `{name[:110]}` | {fa.get(name, 0):,} | {fb.get(name, 0):,} | {d:+,} | {100 * d / ta:+.3f}% |")
            shown += 1
        print(f"\n{shown} functions differ by more than 0.05% of A's total; totals of the two dumps compared: "
              f"{ta:,} and {tb:,}.")

if os.path.exists(os.path.join(HERE, "cold.tsv")):
    print("\n## Part 3: cold page cache (three blocks, no verdict)\n")
    cold = units("cold.tsv")
    per_arm(cold)
    print()
    for key, label in (("cpu", "CPU user+sys"), ("sys", "system CPU"), ("wall", "wall"), ("hwm", "VmHWM")):
        per_block(cold, key, label, listing=True)
