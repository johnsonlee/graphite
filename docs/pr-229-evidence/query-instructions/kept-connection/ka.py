"""Instructions of a request on a kept connection: ka.py <binary> <out dir> <port>"""
import glob, http.client, json, os, subprocess, sys, time, urllib.request
binary, out, port = sys.argv[1], sys.argv[2], int(sys.argv[3])
os.makedirs(out, exist_ok=True)
G = "/tmp/claude-0/p6/base-corpus/graphs"
graphs = [line.split("\t")[:2] for line in open(f"{G}/graphs.tsv") if line.strip() and not line.startswith("#")][::8]
query = json.load(open("/tmp/claude-0/p6/q-ab/queries.json"))[0]["query"]
args = ["valgrind", "--tool=callgrind", "--instr-atstart=no", f"--callgrind-out-file={out}/cg.out", binary, "serve",
        "--port", str(port), "--load-mode", "MAPPED"]
for gid, path in graphs:
    args += ["--graph", f"{gid}:{path}"]
server = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=open(f"{out}/stderr.log", "w"))
ctl = lambda *f: subprocess.run(["callgrind_control", *f, str(server.pid)], check=True, capture_output=True)
try:
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    while True:
        try:
            opener.open(f"http://127.0.0.1:{port}/api/graphs", timeout=5).read(); break
        except Exception:
            time.sleep(1)
    ctl("-i", "on")
    for f in glob.glob(f"{out}/cg.out*"): os.remove(f)
    body = json.dumps({"query": query, "timeoutMs": 600000})
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=600)
    def post():
        conn.request("POST", "/api/cypher", body, {"Content-Type": "application/json"})
        reply = conn.getresponse(); data = reply.read(); assert reply.status == 200; return data
    for _ in range(3): post()
    counts = []
    for i in range(7):
        ctl("-z"); post(); ctl(f"--dump=k{i}")
        deadline = time.time() + 60
        while True:
            found = sorted(glob.glob(f"{out}/cg.out*"))
            total = [int(l.split()[1]) for f in found for l in open(f, errors="replace") if l.startswith("totals:")]
            if total: break
            assert time.time() < deadline
            time.sleep(0.05)
        counts.append(total[0])
        for f in found: os.replace(f, f"{out}/kept-{i}.out")
    print(os.path.basename(os.path.dirname(binary)), "kept connection, 8 graphs:", counts)
finally:
    server.terminate(); server.wait(60)
