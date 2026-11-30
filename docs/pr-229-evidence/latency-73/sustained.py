"""One sustained closed-loop run: sustained.py <arm> <binary> <out dir>. See PROTOCOL.md, Part II."""
import hashlib, http.client, json, os, random, subprocess, sys, threading, time

arm, binary, out = sys.argv[1:4]
PASSES, WARM, WORKERS, PORT = 505, 5, 4, 18103
M = "/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv"
CASES = json.load(open("/tmp/claude-0/p6/rounds2/r1-ab-ab/queries.json"))
graphs = [l.split("\t")[:2] for l in open(M) if l.strip() and not l.startswith("#")]
assert len(graphs) == 64 and len(CASES) == 73
os.makedirs(out)
argv = [binary, "serve", "--port", str(PORT), "--load-mode", "MAPPED", "--cypher-max-timeout-ms", "3600000"]
for g, p in graphs:
    argv += ["--graph", f"{g}:{p}"]
server = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
while True:
    try:
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=5)
        c.request("GET", "/api/graphs"); c.getresponse().read(); c.close(); break
    except Exception:
        assert server.poll() is None, "server exited"
        time.sleep(0.2)

sequence = []
for k in range(PASSES):
    order = list(range(len(CASES)))
    random.Random(k).shuffle(order)
    sequence += [(k, i) for i in order]
bodies = [json.dumps({"query": c["query"], "timeoutMs": 3600000}) for c in CASES]
lock = threading.Lock()
cursor = [0]
rows = [None] * len(sequence)
marks = {}


def ticks():
    parts = open(f"/proc/{server.pid}/stat").read().rsplit(")", 1)[1].split()
    return int(parts[11]) + int(parts[12])


def worker():
    while True:
        with lock:
            n = cursor[0]
            if n >= len(sequence):
                return
            cursor[0] = n + 1
            if n == WARM * len(CASES):
                marks["start"] = (time.perf_counter_ns(), ticks())
        k, i = sequence[n]
        t0 = time.perf_counter_ns()
        try:
            c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=3600)
            c.request("POST", "/api/cypher", bodies[i], {"Content-Type": "application/json", "Connection": "close"})
            r = c.getresponse()
            data = r.read()
            t1 = time.perf_counter_ns()
            c.close()
            rows[n] = (k, CASES[i]["id"], t0, t1, r.status, hashlib.sha256(data).hexdigest())
        except Exception as e:  # retained as a failure
            rows[n] = (k, CASES[i]["id"], t0, time.perf_counter_ns(), -1, repr(e)[:80])


threads = [threading.Thread(target=worker) for _ in range(WORKERS)]
for t in threads: t.start()
for t in threads: t.join()
end = (time.perf_counter_ns(), ticks())
status = dict(l.split(":", 1) for l in open(f"/proc/{server.pid}/status") if ":" in l)
server.kill(); server.wait()
with open(f"{out}/requests.tsv", "w") as f:
    for row in rows:
        if row[0] >= WARM:
            f.write("\t".join(str(v) for v in row) + "\n")
tick = os.sysconf("SC_CLK_TCK")
summary = {"arm": arm, "binary": binary, "recorded": sum(1 for r in rows if r[0] >= WARM),
           "failed": sum(1 for r in rows if r[0] >= WARM and r[4] != 200),
           "wallSeconds": (end[0] - marks["start"][0]) / 1e9, "cpuSeconds": (end[1] - marks["start"][1]) / tick,
           "vmHwmKb": int(status["VmHWM"].split()[0])}
json.dump(summary, open(f"{out}/summary.json", "w"))
print(json.dumps(summary))
