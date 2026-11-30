"""One C1 run over the six complex cases: complex1.py <arm> <binary> <out dir>. See PROTOCOL.md."""
import hashlib, http.client, json, os, random, subprocess, sys, threading, time
arm, binary, out = sys.argv[1:4]
PASSES, WARM, PORT = 12, 2, 18104
M = "/tmp/claude-0/v15-corpus/graphs/graphs.tsv"
CASES = json.load(open("/tmp/claude-0/cx/queries.json"))
graphs = [l.split("\t")[:2] for l in open(M) if l.strip() and not l.startswith("#")]
assert len(graphs) == 64 and len(CASES) == 6
os.makedirs(out)
argv = [binary, "serve", "--port", str(PORT), "--load-mode", "MAPPED", "--cypher-max-timeout-ms", "3600000"]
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


def ticks():
    parts = open(f"/proc/{srv.pid}/stat").read().rsplit(")", 1)[1].split()
    return int(parts[11]) + int(parts[12])


peak, stop = [0], [False]


def sampler():
    while not stop[0]:
        try:
            peak[0] = max(peak[0], status("RssAnon"))
        except Exception:
            pass
        time.sleep(0.05)


threading.Thread(target=sampler, daemon=True).start()
with open(f"{out}/requests.tsv", "w") as f:
    for k in range(PASSES):
        order = list(range(len(CASES)))
        random.Random(k).shuffle(order)
        for i in order:
            peak[0] = 0
            c0, t0 = ticks(), time.perf_counter_ns()
            try:
                c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=3600)
                c.request("POST", "/api/cypher", json.dumps({"query": CASES[i]["query"], "timeoutMs": 3600000}),
                          {"Content-Type": "application/json", "Connection": "close"})
                r = c.getresponse()
                data = r.read()
                t1 = time.perf_counter_ns()
                c.close()
                row = (k, CASES[i]["id"], (t1 - t0) / 1e6, ticks() - c0, peak[0], r.status,
                       hashlib.sha256(data).hexdigest())
            except Exception as e:
                row = (k, CASES[i]["id"], (time.perf_counter_ns() - t0) / 1e6, -1, peak[0], -1, repr(e)[:80])
            if k >= WARM:
                f.write("\t".join(str(v) for v in row) + "\n"); f.flush()
            else:  # warm-up requests are kept too, in their own file
                with open(f"{out}/warmup.tsv", "a") as w:
                    w.write("\t".join(str(v) for v in row) + "\n")
            if row[5] == -1:
                break
        else:
            continue
        break
stop[0] = True
hwm = status("VmHWM") if srv.poll() is None else None
srv.kill(); srv.wait()
json.dump({"arm": arm, "binary": binary, "vmHwmKb": hwm}, open(f"{out}/summary.json", "w"))
print(arm, "done", hwm)
