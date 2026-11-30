"""Instructions from the first instruction to readiness: cg.py <binary> <manifest> <out dir>."""
import glob, os, subprocess, sys, time, urllib.request, urllib.error
binary, manifest, out = sys.argv[1:4]
port = "18096"
os.makedirs(out)
graphs = [line.split("\t")[:2] for line in open(manifest) if line.strip() and not line.startswith("#")]
assert len(graphs) == 64
argv = ["valgrind", "--tool=callgrind", "--vgdb-poll=100", f"--callgrind-out-file={out}/cg.out",
        binary, "serve", "--port", port, "--load-mode", "MAPPED"]
for gid, path in graphs:
    argv += ["--graph", f"{gid}:{path}"]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
p = subprocess.Popen(argv, stdout=open(f"{out}/stdout.log", "w"), stderr=open(f"{out}/stderr.log", "w"))
start = time.time()
while True:
    try:
        opener.open(f"http://127.0.0.1:{port}/api/graphs", timeout=5).read(); break
    except Exception:
        if p.poll() is not None: sys.exit("server exited")
        time.sleep(0.2)
c = subprocess.Popen(["callgrind_control", "--dump=ready", str(p.pid)], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
while c.poll() is None:
    try: opener.open(f"http://127.0.0.1:{port}/api/no-such-route", timeout=30).read()
    except urllib.error.HTTPError: pass
    except Exception: pass
    time.sleep(0.2)
found = sorted(glob.glob(f"{out}/cg.out*"))
total, source = None, None
for f in found:
    for line in open(f, errors="replace"):
        if line.startswith("totals:"):
            total, source = int(line.split()[1]), f; break
    if total is not None: break
print(f"{binary}\t{total}\t{source}\t{time.time()-start:.0f}s")
p.kill(); p.wait()
