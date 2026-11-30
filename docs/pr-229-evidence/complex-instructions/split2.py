"""Diagnostic: user/system ticks and page faults per request for chosen complex cases, one server."""
import http.client, json, subprocess, sys, time
binary, picks, reps = sys.argv[1], [int(x) for x in sys.argv[2].split(",")], int(sys.argv[3]); PORT = 18106
M = "/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv"
CASES = json.load(open("/tmp/claude-0/cx/queries.json"))
graphs = [l.split("\t")[:2] for l in open(M) if l.strip() and not l.startswith("#")]
argv = [binary, "serve", "--port", str(PORT), "--load-mode", "MAPPED", "--cypher-max-timeout-ms", "3600000"]
for g, p in graphs: argv += ["--graph", f"{g}:{p}"]
srv = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
while True:
    try:
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=5); c.request("GET", "/api/graphs"); c.getresponse().read(); c.close(); break
    except Exception: time.sleep(0.2)
def stat():
    p = open(f"/proc/{srv.pid}/stat").read().rsplit(")", 1)[1].split()
    return int(p[11]), int(p[12]), int(p[7]), int(p[9])
for rep in range(reps):
    for i in picks:
        s0 = stat(); t0 = time.time()
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=3600)
        c.request("POST", "/api/cypher", json.dumps({"query": CASES[i]["query"], "timeoutMs": 3600000}), {"Content-Type": "application/json", "Connection": "close"})
        r = c.getresponse(); r.read(); c.close()
        s1 = stat()
        hwm = [l.split()[1] for l in open(f"/proc/{srv.pid}/status") if l.startswith(("VmHWM", "RssAnon"))]
        print(f"{CASES[i]['id']:30s} rep {rep} wall {time.time()-t0:6.2f} user {(s1[0]-s0[0])/100:6.2f} sys {(s1[1]-s0[1])/100:5.2f} minflt {s1[2]-s0[2]:8d} majflt {s1[3]-s0[3]} VmHWM/RssAnon kB {hwm}", flush=True)
srv.kill(); srv.wait()
