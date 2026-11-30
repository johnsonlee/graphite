"""Self cost per function of a callgrind dump: fn.py <base dump> <head dump> [event index]"""
import re, sys, collections
def load(p, ev):
    names={}; cost=collections.Counter(); cur=None; skip=False; calls=collections.Counter()
    for l in open(p, errors="replace"):
        if l.startswith("fn="):
            m=re.match(r"fn=\((\d+)\)(?: (.*))?", l.rstrip("\n"))
            if m.group(2): names[m.group(1)]=m.group(2)
            cur=names[m.group(1)]; continue
        if l.startswith(("cfn=","cfi=","cob=","fl=","fi=","fe=","ob=")):
            m=re.match(r"(\w+)=\((\d+)\)(?: (.*))?", l.rstrip("\n"))
            if l.startswith("cfn=") and m.group(3): names[m.group(2)]=m.group(3)
            continue
        if l.startswith("calls="):
            skip=True; continue
        if l[:1].isdigit() or l[:1] in "+-*":
            if skip: skip=False; continue
            parts=l.split()
            if cur and len(parts)>1+ev: cost[cur]+=int(parts[1+ev])
    return cost
ev=int(sys.argv[3]) if len(sys.argv)>3 else 0
norm=lambda n: re.sub(r"::h[0-9a-f]{16}","",n)
b=collections.Counter(); h=collections.Counter()
for k,v in load(sys.argv[1],ev).items(): b[norm(k)]+=v
for k,v in load(sys.argv[2],ev).items(): h[norm(k)]+=v
tb,th=sum(b.values()),sum(h.values())
print(f"total base {tb:,} head {th:,} diff {th-tb:+,} ({100*(th/tb-1):+.3f}%)")
rows=sorted(((h[k]-b[k],k) for k in set(b)|set(h)), key=lambda x:-abs(x[0]))
for d,k in rows[:int(sys.argv[4]) if len(sys.argv)>4 else 40]:
    print(f"{d:+15,} {b[k]:>15,} {h[k]:>15,}  {k[:170]}")
