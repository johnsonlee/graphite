"""One closed-loop run of the six complex cases at concurrency 4 over the 64 graphs, four of the six cases: pressure.py <arm> <binary> <out dir>.

Stages, as the benchmark harness orders them: every case once at concurrency 1 (first use), then WARM requests per
case and PRESSURE requests per case at concurrency 4, each stage's requests shuffled with a fixed seed and handed
to four workers from one queue. Every request of every stage is written with its stage. See PROTOCOL.md.
"""
import hashlib, http.client, json, os, queue, random, subprocess, sys, threading, time
arm, binary, out = sys.argv[1:4]
WARM, PRESSURE, WORKERS, PORT = 2, 60, 4, 18111
PICKS = (0, 1, 2, 5)  # rollup, global-target-support, two-hop, co-use: the four whose memory fits four at a time
HERE = os.path.dirname(os.path.abspath(__file__))
CASES = json.load(open(f"{HERE}/queries.json"))
graphs = [l.split("\t")[:2] for l in open("/tmp/claude-0/v15-corpus/graphs/graphs.tsv") if l.strip() and not l.startswith("#")]
assert len(graphs) == 64 and len(CASES) == 6
CASES = [CASES[i] for i in PICKS]
os.makedirs(out)
argv = [binary, "serve", "--port", str(PORT), "--load-mode", "MAPPED", "--cypher-max-timeout-ms", "3600000",
        "--max-concurrent-cypher", "4"]
for g, p in graphs:
    argv += ["--graph", f"{g}:{p}"]
srv = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
while True:
    try:
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=5)
        c.request("GET", "/api/graphs"); c.getresponse().read(); c.close(); break
    except Exception:
        assert srv.poll() is None, "server exited"
        time.sleep(0.2)


def status(key):
    for l in open(f"/proc/{srv.pid}/status"):
        if l.startswith(key):
            return int(l.split()[1])


def stat():
    p = open(f"/proc/{srv.pid}/stat").read().rsplit(")", 1)[1].split()
    return {"utime": int(p[11]), "stime": int(p[12]), "minflt": int(p[7]), "majflt": int(p[9])}


peak, stop = [0], [False]


def sampler():
    while not stop[0]:
        try:
            peak[0] = max(peak[0], status("RssAnon"))
        except Exception:
            pass
        time.sleep(0.05)


threading.Thread(target=sampler, daemon=True).start()
lock = threading.Lock()
rows = open(f"{out}/requests.tsv", "w")


def post(stage, k, case):
    t0 = time.perf_counter_ns()
    try:
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=3600)
        c.request("POST", "/api/cypher", json.dumps({"query": case["query"], "timeoutMs": 3600000}),
                  {"Content-Type": "application/json", "Connection": "close"})
        r = c.getresponse()
        data = r.read()
        t1 = time.perf_counter_ns()
        c.close()
        row = (stage, k, case["id"], t0, t1, r.status, hashlib.sha256(data).hexdigest())
    except Exception as e:
        row = (stage, k, case["id"], t0, time.perf_counter_ns(), -1, repr(e)[:80])
    with lock:
        rows.write("\t".join(str(v) for v in row) + "\n"); rows.flush()


def stage(name, per_case, workers, seed):
    tasks = [(k, c) for k in range(per_case) for c in CASES]
    random.Random(seed).shuffle(tasks)
    q = queue.Queue()
    for t in tasks:
        q.put(t)

    def work():
        while True:
            try:
                k, c = q.get_nowait()
            except queue.Empty:
                return
            post(name, k, c)

    peak[0] = 0
    s0, t0 = stat(), time.perf_counter_ns()
    threads = [threading.Thread(target=work) for _ in range(workers)]
    [t.start() for t in threads]; [t.join() for t in threads]
    s1 = stat()
    return {"stage": name, "requests": len(tasks), "wallSeconds": (time.perf_counter_ns() - t0) / 1e9,
            "peakRssAnonKb": peak[0], **{k: s1[k] - s0[k] for k in s0}}


summary = {"arm": arm, "binary": binary, "tick": os.sysconf("SC_CLK_TCK"), "stages": [],
           "pressureSeed": int(os.environ.get("C4S_SEED", "3"))}
summary["stages"].append(stage("first-use", 1, 1, 1))
summary["stages"].append(stage("warmup", WARM, WORKERS, 2))
summary["stages"].append(stage("pressure", PRESSURE, WORKERS, int(os.environ.get("C4S_SEED", "3"))))
stop[0] = True
summary["vmHwmKb"] = status("VmHWM") if srv.poll() is None else None
srv.kill(); srv.wait()
json.dump(summary, open(f"{out}/summary.json", "w"), indent=1)
print(arm, "done", summary["vmHwmKb"], f"{summary['stages'][2]['wallSeconds']:.0f}s")
