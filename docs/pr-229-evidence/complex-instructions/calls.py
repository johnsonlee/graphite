"""Call counts per (caller, callee) of two callgrind dumps, largest differences: calls.py <base> <head> [filter]"""
import re, sys, collections
def load(p):
    names={}; cur=None; callee=None; out=collections.Counter()
    for l in open(p, errors="replace"):
        m=re.match(r"(c?fn)=\((\d+)\)(?: (.*))?$", l.rstrip("\n"))
        if m:
            if m.group(3): names[m.group(2)]=re.sub(r"::h[0-9a-f]{16}","",m.group(3))
            if m.group(1)=="fn": cur=names[m.group(2)]
            else: callee=names[m.group(2)]
            continue
        if l.startswith("calls="):
            out[(cur,callee)]+=int(l.split("=")[1].split()[0])
    return out
b,h=load(sys.argv[1]),load(sys.argv[2])
flt=sys.argv[3] if len(sys.argv)>3 else ""
rows=sorted(((h[k]-b[k],k) for k in set(b)|set(h) if flt in k[0] or flt in k[1]), key=lambda x:-abs(x[0]))
for d,(a,c) in rows[:40]:
    print(f"{d:+13,} {b[(a,c)]:>13,} {h[(a,c)]:>13,}  {a[:90]}  ->  {c[:80]}")
