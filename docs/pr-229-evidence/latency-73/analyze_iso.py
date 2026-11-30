"""Part I of PROTOCOL.md: prints its declared statistics from iso-A-B.tsv and iso-A-C.tsv, and nothing else."""
import collections, os, statistics

HERE = os.path.dirname(os.path.abspath(__file__))
TICK = os.sysconf("SC_CLK_TCK")
NAMED = ("shape-group-count", "shape-with-aggregate")


def rank(values, q):
    ordered = sorted(values)
    return ordered[max(0, -(-len(ordered) * q // 100) - 1)]


def load(path):
    cases = collections.OrderedDict()
    for line in open(os.path.join(HERE, path)):
        if line.startswith("#"):
            continue
        case, r, name, ms, u, s, status, digest = line.rstrip("\n").split("\t")
        cases.setdefault(case, {}).setdefault(int(r), {})[name] = (float(ms), int(u) + int(s), status, digest)
    return cases


def summarise(path, label):
    cases = load(path)
    table, differing, failed = {}, [], []
    for case, rounds in cases.items():
        x = [v["X"][0] for v in rounds.values()]
        y = [v["Y"][0] for v in rounds.values()]
        diffs = [v["Y"][0] - v["X"][0] for v in rounds.values()]
        digests = {v[n][3] for v in rounds.values() for n in "XY"}
        if len(digests) != 1:
            differing.append(case)
        if any(v[n][2] != "200" for v in rounds.values() for n in "XY"):
            failed.append(case)
        table[case] = dict(n=len(rounds), mx=statistics.median(x), my=statistics.median(y), px=rank(x, 95),
                           py=rank(y, 95), d=statistics.median(diffs), slower=sum(v > 0 for v in diffs),
                           cx=sum(v["X"][1] for v in rounds.values()) / TICK,
                           cy=sum(v["Y"][1] for v in rounds.values()) / TICK)
    n = len(table)
    print(f"\n### {label}: {n} cases, {sorted({t['n'] for t in table.values()})} rounds each")
    print(f"- median higher for Y in {sum(t['my'] > t['mx'] for t in table.values())} of {n} cases; "
          f"p95 higher for Y in {sum(t['py'] > t['px'] for t in table.values())}; "
          f"median paired difference above 0 in {sum(t['d'] > 0 for t in table.values())}; "
          f"above max(1 ms, 2% of X's median) in "
          f"{sum(t['d'] > max(1.0, 0.02 * t['mx']) for t in table.values())}; "
          f"below -max(1 ms, 2%) in {sum(t['d'] < -max(1.0, 0.02 * t['mx']) for t in table.values())}")
    ratios = [100 * (t["my"] / t["mx"] - 1) for t in table.values()]
    print(f"- ratio of medians Y/X over the cases: median {statistics.median(ratios):+.2f}%, "
          f"min {min(ratios):+.2f}%, max {max(ratios):+.2f}%")
    sx, sy = sum(t["mx"] for t in table.values()), sum(t["my"] for t in table.values())
    cx, cy = sum(t["cx"] for t in table.values()), sum(t["cy"] for t in table.values())
    print(f"- sum of the case medians: X {sx:.1f} ms, Y {sy:.1f} ms ({100 * (sy / sx - 1):+.2f}%); "
          f"server CPU over all recorded requests: X {cx:.2f} s, Y {cy:.2f} s ({100 * (cy / cx - 1):+.2f}%)")
    print(f"- body hashes: {'equal in every case' if not differing else 'DIFFER in ' + ', '.join(differing)}; "
          f"non-200: {failed or 'none'}")
    beyond = [(c, t) for c, t in table.items() if abs(t["d"]) > max(1.0, 0.02 * t["mx"])]
    print("\n| Case | X median ms | Y median ms | X p95 | Y p95 | median paired Y−X ms | rounds Y slower | X CPU s | Y CPU s |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    shown = [(c, table[c]) for c in NAMED if c in table] + [(c, t) for c, t in beyond if c not in NAMED]
    for case, t in shown:
        print(f"| `{case}` | {t['mx']:.2f} | {t['my']:.2f} | {t['px']:.2f} | {t['py']:.2f} | {t['d']:+.2f} | "
              f"{t['slower']}/{t['n']} | {t['cx']:.2f} | {t['cy']:.2f} |")
    print(f"\nRows: the two named cases, then every case whose median paired difference is beyond "
          f"max(1 ms, 2% of X's median) in either direction ({len(beyond)} cases).")
    return table


print("## Part I: isolated, interleaved")
ab = summarise("iso-A-B.tsv", "X = A (base), Y = B (head 2e68eda)")
ac = summarise("iso-A-C.tsv", "X = A (base), Y = A' (base copy, control)")
