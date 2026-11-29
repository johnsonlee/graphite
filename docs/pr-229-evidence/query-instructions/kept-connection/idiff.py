import re, subprocess, sys
def load(p):
    out = subprocess.run(["callgrind_annotate", "--inclusive=yes", "--threshold=100", p], capture_output=True, text=True).stdout
    d = {}
    for line in out.split("\n"):
        m = re.match(r"\s*([\d,]+)\s+\([^)]*\)\s+(.*)$", line)
        if not m: continue
        n = int(m.group(1).replace(",", "")); name = m.group(2).strip()
        name = re.sub(r"::h[0-9a-f]{16}", "", name); name = re.sub(r"\s*\[.*$", "", name); name = re.sub(r"^\S*/[^:]*:", "", name)
        d[name] = max(d.get(name, 0), n)
    return d
b, c = load(sys.argv[1]), load(sys.argv[2])
rows = sorted(((c.get(k, 0) - b.get(k, 0), b.get(k, 0), c.get(k, 0), k) for k in set(b) | set(c)), key=lambda r: -abs(r[0]))
for r in rows:
    if "graphite" in r[3] and abs(r[0]) >= 400:
        print(f"{r[0]:+8d} {r[1]:8d} {r[2]:8d} {r[3][:200]}")
