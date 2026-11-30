import sys, json, collections, statistics, os
root=sys.argv[1]
def rank(v,q): o=sorted(v); return o[max(0,-(-len(o)*q//100)-1)]
runs={}
for n in sorted(os.listdir(root)):
    per=collections.defaultdict(list); bad=0
    for l in open(f"{root}/{n}/requests.tsv"):
        st,k,case,t0,t1,status,dig=l.rstrip("\n").split("\t")
        if st!="pressure": continue
        if status!="200": bad+=1; continue
        per[case].append((int(t1)-int(t0))/1e6)
    s=json.load(open(f"{root}/{n}/summary.json")); p=s["stages"][2]
    runs[n]=(per,s,p,bad)
    print(f"{n}: wall {p['wallSeconds']:.1f}s cpu {(p['utime']+p['stime'])/s['tick']:.1f}s (sys {p['stime']/s['tick']:.1f}) minflt {p['minflt']:,} peakAnon {p['peakRssAnonKb']/1048576:.2f}GiB VmHWM {s['vmHwmKb']/1048576:.2f}GiB failed {bad}")
cases=list(next(iter(runs.values()))[0])
for c in cases:
    print(f"{c:30s}", "  ".join(f"{n}: p50 {rank(r[0][c],50):7.0f} p95 {rank(r[0][c],95):7.0f}" for n,r in runs.items()))
