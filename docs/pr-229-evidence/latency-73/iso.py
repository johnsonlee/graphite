"""Isolated request latency and CPU of two servers over the 64-graph corpus, one request at a time.

    iso.py <binary X> <binary Y> <out.tsv> <rounds>

Both servers load the corpus and stay up. For every case of the regression workload: three unrecorded requests to
each server, then <rounds> rounds; a round sends the case once to each server, X first in even rounds and Y first in
odd ones. Per request: wall milliseconds (send to last body byte, `Connection: close`, as the pressure harness
sends it), the server process's user and system ticks spent meanwhile, and the SHA-256 of the body.
"""
import hashlib, http.client, json, os, subprocess, sys, time

x, y, out, rounds = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
M = "/tmp/claude-0/p6/base-corpus/graphs/graphs.tsv"
CASES = json.load(open("/tmp/claude-0/p6/rounds2/r1-ab-ab/queries.json"))
graphs = [l.split("\t")[:2] for l in open(M) if l.strip() and not l.startswith("#")]
assert len(graphs) == 64 and len(CASES) == 73


def start(binary, port):
    argv = [binary, "serve", "--port", str(port), "--load-mode", "MAPPED", "--cypher-max-timeout-ms", "3600000"]
    for g, p in graphs:
        argv += ["--graph", f"{g}:{p}"]
    return subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def ready(port, proc):
    while True:
        try:
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            c.request("GET", "/api/graphs"); c.getresponse().read(); c.close(); return
        except Exception:
            assert proc.poll() is None, "server exited"
            time.sleep(0.2)


def ticks(pid):
    parts = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return int(parts[11]), int(parts[12])


def post(port, pid, query):
    body = json.dumps({"query": query, "timeoutMs": 3600000})
    u0, s0 = ticks(pid)
    t0 = time.perf_counter_ns()
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=3600)
    c.request("POST", "/api/cypher", body, {"Content-Type": "application/json", "Connection": "close"})
    r = c.getresponse()
    data = r.read()
    t1 = time.perf_counter_ns()
    c.close()
    u1, s1 = ticks(pid)
    return (t1 - t0) / 1e6, u1 - u0, s1 - s0, r.status, hashlib.sha256(data).hexdigest()


servers = {"X": (start(x, 18101), 18101), "Y": (start(y, 18102), 18102)}
for proc, port in servers.values():
    ready(port, proc)
with open(out, "w") as f:
    f.write(f"# X={x} Y={y} rounds={rounds}\n")
    for case in CASES:
        for name in "XY":
            proc, port = servers[name]
            for _ in range(3):
                post(port, proc.pid, case["query"])
        for r in range(rounds):
            for name in ("XY" if r % 2 == 0 else "YX"):
                proc, port = servers[name]
                ms, u, s, status, digest = post(port, proc.pid, case["query"])
                f.write(f"{case['id']}\t{r}\t{name}\t{ms:.3f}\t{u}\t{s}\t{status}\t{digest}\n")
        f.flush()
for proc, _ in servers.values():
    proc.kill(); proc.wait()
print("done", out)
