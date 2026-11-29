import re, subprocess, sys
def load(p):
    out = subprocess.run(["callgrind_annotate", "--threshold=100", p], capture_output=True, text=True).stdout
    d = {}
    for line in out.split("\n"):
        m = re.match(r"\s*([\d,]+)\s+\([^)]*\)\s+(.*)$", line)
        if not m: continue
        n = int(m.group(1).replace(",", "")); name = m.group(2).strip()
        name = re.sub(r"::h[0-9a-f]{16}", "", name); name = re.sub(r"\s*\[.*$", "", name)
        name = re.sub(r"^\S*/[^:]*:", "", name)
        d[name] = d.get(name, 0) + n
    return d
b, c = load(sys.argv[1]), load(sys.argv[2])
tb, tc = b.pop("PROGRAM TOTALS", 0), c.pop("PROGRAM TOTALS", 0)
print(f"totals {tb} -> {tc} ({tc - tb:+d})")
rows = sorted(((c.get(k, 0) - b.get(k, 0), b.get(k, 0), c.get(k, 0), k) for k in set(b) | set(c)), key=lambda r: -abs(r[0]))
for r in rows[:int(sys.argv[3]) if len(sys.argv) > 3 else 40]:
    print(f"{r[0]:+10d} {r[1]:10d} {r[2]:10d} {r[3][:170]}")
