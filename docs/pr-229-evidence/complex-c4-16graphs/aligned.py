"""Diagnostic, not a protocol run: the peak anonymous memory of four identical requests started together.

    aligned.py <arm> <binary> <out.tsv> [rounds]

One server over the 16 graphs. For each case: one unrecorded round, then <rounds> rounds; a round starts four
requests of the case at the same moment, waits for all four, and then waits 15 s for the allocator to return what
it freed. Recorded per round: RssAnon just before the round, the highest RssAnon a 20 ms sampler saw during it, the
wall time of the round. The overlap is the same in every arm, which the pressure stage's is not.
"""
import http.client, json, os, subprocess, sys, threading, time
arm, binary, out = sys.argv[1:4]
ROUNDS, PORT = int(sys.argv[4]) if len(sys.argv) > 4 else 3, 18108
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


def anon():
    for l in open(f"/proc/{srv.pid}/status"):
        if l.startswith("RssAnon"):
            return int(l.split()[1])


peak, stop = [0], [False]


def sampler():
    while not stop[0]:
        peak[0] = max(peak[0], anon())
        time.sleep(0.02)


threading.Thread(target=sampler, daemon=True).start()


def post(case):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=3600)
    c.request("POST", "/api/cypher", json.dumps({"query": case["query"], "timeoutMs": 3600000}),
              {"Content-Type": "application/json", "Connection": "close"})
    r = c.getresponse(); r.read(); c.close()
    assert r.status == 200


with open(out, "a") as f:
    for case in CASES:
        for k in range(-1, ROUNDS):
            before = anon(); peak[0] = 0; t0 = time.time()
            threads = [threading.Thread(target=post, args=(case,)) for _ in range(4)]
            [t.start() for t in threads]; [t.join() for t in threads]
            wall = time.time() - t0; top = peak[0]
            time.sleep(15)
            if k >= 0:
                f.write(f"{arm}\t{case['id']}\t{k}\t{before}\t{top}\t{wall:.2f}\n"); f.flush()
stop[0] = True
srv.kill(); srv.wait()
