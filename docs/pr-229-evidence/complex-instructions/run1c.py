#!/usr/bin/env python3
"""Instruction counts of the 73-case regression workload over the 64-graph corpus, one arm.

    run.py <binary> <graphs.tsv> <queries.json> <output dir> [port]

The server runs under `valgrind --tool=callgrind --instr-atstart=no`; instrumentation is switched on once it is
ready. Each case is requested once unmeasured (first use), then REPEATS times, each between a zeroing of the counters
and a dump, at concurrency 1. The count of a request is the `totals:` line of its dump: every instruction every thread
of the server executed between the two controls, which no scheduler moves.
"""
import json, os, subprocess, sys, time, urllib.request, urllib.error, glob, re

binary, manifest, queries, out = sys.argv[1:5]
port = int(sys.argv[5]) if len(sys.argv) > 5 else 18731
REPEATS = 1
os.makedirs(out, exist_ok=True)
graphs = [line.split("\t")[:2] for line in open(manifest) if line.strip() and not line.startswith("#")]
cases = json.load(open(queries))
if os.environ.get("CG_SMOKE"):
    graphs, cases = graphs[:2], cases[:3]
assert len(graphs) == (2 if os.environ.get("CG_SMOKE") else 64), len(graphs)
if os.environ.get("CG_PICK"):  # a diagnostic subset: every 8th graph and the named cases, never the reported run
    graphs = graphs[::8]
    cases = [cases[int(i)] for i in os.environ["CG_PICK"].split(",")]
args = ["valgrind", "--tool=callgrind", "--instr-atstart=no", "--cache-sim=yes", "--branch-sim=yes", "--vgdb-poll=100", f"--callgrind-out-file={out}/cg.out",
        binary, "serve", "--port", str(port), "--cypher-max-timeout-ms", "3600000", "--max-concurrent-cypher", "4",
        "--load-mode", "MAPPED"]
for gid, path in graphs:
    args += ["--graph", f"{gid}:{path}"]
server = subprocess.Popen(args, stdout=open(f"{out}/stdout.log", "w"), stderr=open(f"{out}/stderr.log", "w"))
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

def control(*flags):
    subprocess.run(["callgrind_control", *flags, str(server.pid)], check=True, capture_output=True)

def tick():
    """The server handles a control only while it runs: a request for nothing makes it run."""
    try:
        opener.open(f"http://127.0.0.1:{port}/api/no-such-route", timeout=30).read()
    except urllib.error.HTTPError:
        pass


def dumped():
    """The one dump a `-d` produced, once it is complete."""
    deadline = time.time() + 120
    while time.time() < deadline:
        found = sorted(glob.glob(f"{out}/cg.out*"))
        if found:
            assert len(found) == 1, found
            for line in open(found[0], errors="replace"):
                if line.startswith("totals:"):
                    return found[0], int(line.split()[1])
        time.sleep(0.05)
    raise AssertionError("no dump")


def post(query):
    body = json.dumps({"query": query, "timeoutMs": 3600000}).encode()
    request = urllib.request.Request(f"http://127.0.0.1:{port}/api/cypher", body,
                                     {"Content-Type": "application/json", "Connection": "close"})
    with opener.open(request, timeout=3600) as reply:
        data = reply.read()
        assert reply.status == 200, reply.status
        return data

try:
    started = time.time()
    while True:
        assert server.poll() is None, "server exited"
        try:
            with opener.open(f"http://127.0.0.1:{port}/api/graphs", timeout=5) as reply:
                if reply.status == 200:
                    break
        except Exception:
            time.sleep(2)
    print(f"ready after {time.time() - started:.0f}s", flush=True)
    control("-i", "on")
    for stale in glob.glob(f"{out}/cg.out*"):
        os.remove(stale)
    rows = []
    for index, case in enumerate(cases):
        import hashlib
        first = post(case["query"])
        counts, digests = [], [hashlib.sha256(first).hexdigest()]
        for repeat in range(REPEATS):
            assert not glob.glob(f"{out}/cg.out*"), glob.glob(f"{out}/cg.out*")
            control("-z")
            body = post(case["query"])
            control(f"--dump={index}-{repeat}")
            digests.append(hashlib.sha256(body).hexdigest())
            dump, total = dumped()
            counts.append(total)
            os.rename(dump, f"{out}/dump-{index:02d}-{repeat}.out")
        rows.append({"case": case["id"], "instructions": counts, "bytes": len(first), "responseSha256": digests})
        print(f"{index:2d} {case['id']:55s} {counts} {time.time() - started:.0f}s", flush=True)
        json.dump(rows, open(f"{out}/counts.json", "w"), indent=1)
finally:
    server.terminate()
    try:
        server.wait(120)
    except Exception:
        server.kill()
