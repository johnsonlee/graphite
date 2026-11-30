"""Diagnostic: where four identical simultaneous requests spend their time. aligned2.py <arm> <binary> <out.tsv> <cases> <rounds>

Per round (four requests of one case started together): wall of the round, the four request walls, the server's
user and system seconds, minor faults, and voluntary and involuntary context switches summed over its threads.
"""
import glob, http.client, json, os, subprocess, sys, threading, time
arm, binary, out = sys.argv[1:4]
picks, ROUNDS, PORT = [int(x) for x in sys.argv[4].split(",")], int(sys.argv[5]), 18109
N = int(os.environ.get("ALIGNED_N", "4"))
HERE = os.path.dirname(os.path.abspath(__file__))
CASES = json.load(open(f"{HERE}/queries.json"))
graphs = [l.split("\t")[:2] for l in open(f"{HERE}/graphs16.tsv") if l.strip()]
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
        time.sleep(0.2)
TICK = os.sysconf("SC_CLK_TCK")


def stat():
    p = open(f"/proc/{srv.pid}/stat").read().rsplit(")", 1)[1].split()
    vol = inv = 0
    for f in glob.glob(f"/proc/{srv.pid}/task/*/status"):
        try:
            for l in open(f):
                if l.startswith("voluntary_ctxt_switches"): vol += int(l.split()[1])
                elif l.startswith("nonvoluntary_ctxt_switches"): inv += int(l.split()[1])
        except OSError:
            pass
    return int(p[11]) / TICK, int(p[12]) / TICK, int(p[7]), vol, inv


def post(case, walls, i):
    t0 = time.time()
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=3600)
    c.request("POST", "/api/cypher", json.dumps({"query": case["query"], "timeoutMs": 3600000}),
              {"Content-Type": "application/json", "Connection": "close"})
    r = c.getresponse(); r.read(); c.close()
    assert r.status == 200
    walls[i] = time.time() - t0


with open(out, "a") as f:
    for i in picks:
        case = CASES[i]
        for k in range(-1, ROUNDS):
            walls = [0.0] * N
            s0, t0 = stat(), time.time()
            threads = [threading.Thread(target=post, args=(case, walls, j)) for j in range(N)]
            [t.start() for t in threads]; [t.join() for t in threads]
            wall, s1 = time.time() - t0, stat()
            time.sleep(3)
            if k >= 0:
                f.write(f"{arm}\t{N}\t{case['id']}\t{k}\t{wall:.3f}\t{' '.join(f'{w:.3f}' for w in sorted(walls))}\t"
                        f"{s1[0]-s0[0]:.2f}\t{s1[1]-s0[1]:.2f}\t{s1[2]-s0[2]}\t{s1[3]-s0[3]}\t{s1[4]-s0[4]}\n"); f.flush()
srv.kill(); srv.wait()
