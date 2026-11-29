"""Load-only CPU of a graphite binary over the 64-graph corpus: user+system seconds until the server answers."""
import os, subprocess, sys, time, urllib.request
binary, manifest, port = sys.argv[1], sys.argv[2], "18095"
graphs = [line.split("\t")[:2] for line in open(manifest) if line.strip() and not line.startswith("#")]
argv = [binary, "serve", "--port", port, "--load-mode", "MAPPED"]
for gid, path in graphs:
    argv += ["--graph", f"{gid}:{path}"]
extra = sys.argv[3:]
env = dict(os.environ, **dict(e.split("=", 1) for e in extra))
start = time.time()
p = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
while True:
    try:
        urllib.request.urlopen(f"http://127.0.0.1:{port}/api/graphs", timeout=1).read(); break
    except Exception:
        if p.poll() is not None: sys.exit("server exited")
        time.sleep(0.05)
wall = time.time() - start
parts = open(f"/proc/{p.pid}/stat").read().rsplit(")", 1)[1].split()
tick = os.sysconf("SC_CLK_TCK")
print(f"{(int(parts[11]) + int(parts[12])) / tick:.2f} {wall:.2f}")
p.kill(); p.wait()
