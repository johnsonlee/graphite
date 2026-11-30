"""Prints the tables of Attempts 334-336 from the six-case counts and dumps. tables.py <arms...>"""
import json, re, collections, sys
ROOT="/tmp/claude-0/cxcg"
def counts(d): return json.load(open(f"{ROOT}/{d}/counts.json"))
def load(p):
    names={}; cost=collections.Counter(); cur=None; skip=False
    for l in open(p, errors="replace"):
        m=re.match(r"(c?fn)=\((\d+)\)(?: (.*))?$", l.rstrip("\n"))
        if m:
            if m.group(3): names[m.group(2)]=re.sub(r"::h[0-9a-f]{16}","",m.group(3))
            if m.group(1)=="fn": cur=names[m.group(2)]
            continue
        if l.startswith("calls="): skip=True; continue
        if l[:1].isdigit() or l[:1] in "+-*":
            if skip: skip=False; continue
            cost[cur]+=int(l.split()[1])
    return cost
arms=sys.argv[1:]
C={a:counts(a) for a in arms}
print("| Case, 8 graphs, one request | " + " | ".join(arms) + " |")
print("| --- |" + " ---: |"*len(arms))
for i,x in enumerate(C[arms[0]]):
    cells=[f"{x['instructions'][0]:,}"]+[f"{C[a][i]['instructions'][0]:,} ({100*(C[a][i]['instructions'][0]/x['instructions'][0]-1):+.3f}%)" for a in arms[1:]]
    print(f"| `{x['case']}` | " + " | ".join(cells) + " |")
hashes={(i,d[i]['responseSha256'][j]) for d in C.values() for i in range(6) for j in range(len(d[i]['responseSha256']))}
print(f"\nresponses: {len(hashes)} distinct bodies over 6 cases, {len(arms)} arms, two requests each")
FN={"partition_node_offset":"graphite_cypher::engine::partition::partition_node_offset","Graph::call_site_scalar_strings":"<graphite_storage::graph::Graph>::call_site_scalar_strings","Graph::node_tag":"<graphite_storage::graph::Graph>::node_tag","memcmp (libc)":"__memcmp_avx2_movbe"}
for d,name in (("00","bi-caller-dependency-rollup"),("02","bi-two-hop-dataflow"),("04","bi-dataflow-optional-sinks")):
    L={a:load(f"{ROOT}/{a}/dump-{d}-0.out") for a in arms}
    for label,f in FN.items():
        if any(L[a][f] for a in arms): print(f"| `{name}` | `{label}` | " + " | ".join(f"{L[a][f]:,}" for a in arms) + " |")
