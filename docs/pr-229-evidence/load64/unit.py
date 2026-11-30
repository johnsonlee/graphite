"""One load unit: prints arm, user ticks, system ticks, wall, VmHWM kB, RssAnon kB, RssFile kB, minflt, majflt."""
import os, subprocess, sys, time, urllib.request
arm, binary, manifest = sys.argv[1:4]
port = "18095"
graphs = [line.split("\t")[:2] for line in open(manifest) if line.strip() and not line.startswith("#")]
assert len(graphs) == 64
argv = [binary, "serve", "--port", port, "--load-mode", "MAPPED"]
for gid, path in graphs:
    argv += ["--graph", f"{gid}:{path}"]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
start = time.time()
p = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
while True:
    try:
        opener.open(f"http://127.0.0.1:{port}/api/graphs", timeout=1).read(); break
    except Exception:
        if p.poll() is not None:
            print(f"{arm}\tFAILED exit={p.returncode}"); sys.exit(1)
        time.sleep(0.01)
wall = time.time() - start
parts = open(f"/proc/{p.pid}/stat").read().rsplit(")", 1)[1].split()
status = dict(l.split(":", 1) for l in open(f"/proc/{p.pid}/status") if ":" in l)
kb = lambda k: status[k].split()[0]
print("\t".join([arm, parts[11], parts[12], f"{wall:.3f}", kb("VmHWM"), kb("RssAnon"), kb("RssFile"), parts[7], parts[9]]))
p.kill(); p.wait()
