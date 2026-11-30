"""Diagnostic: instructions from start to readiness over chosen graphs. one.py <binary> <graphs.tsv> <out> <ids,...>"""
import glob, os, subprocess, sys, time, urllib.request, urllib.error
binary, manifest, out, ids = sys.argv[1:5]
port = "18110"; os.makedirs(out)
want = ids.split(",")
graphs = [l.split("\t")[:2] for l in open(manifest) if l.strip() and not l.startswith("#")]
graphs = [g for g in graphs if g[0] in want]; assert len(graphs) == len(want)
argv = ["valgrind", "--tool=callgrind", "--vgdb-poll=100", f"--callgrind-out-file={out}/cg.out", binary, "serve", "--port", port, "--load-mode", "MAPPED"]
for gid, path in graphs: argv += ["--graph", f"{gid}:{path}"]
op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
p = subprocess.Popen(argv, stdout=open(f"{out}/stdout.log", "w"), stderr=open(f"{out}/stderr.log", "w"))
while True:
    try: op.open(f"http://127.0.0.1:{port}/api/graphs", timeout=5).read(); break
    except Exception:
        if p.poll() is not None: sys.exit("server exited")
        time.sleep(0.2)
c = subprocess.Popen(["callgrind_control", "--dump=ready", str(p.pid)], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
while c.poll() is None:
    try: op.open(f"http://127.0.0.1:{port}/api/no-such-route", timeout=30).read()
    except Exception: pass
    time.sleep(0.2)
for f in sorted(glob.glob(f"{out}/cg.out*")):
    for line in open(f, errors="replace"):
        if line.startswith("totals:"): print(out, int(line.split()[1]), f); break
p.kill(); p.wait()
