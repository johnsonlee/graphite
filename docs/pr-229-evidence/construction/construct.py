"""Runs Fixture64BuildBenchmark.buildAndSaveDistinctRealGraphs once (the reviewer's protocol)
and samples the JMH fork's memory from /proc.

    construct.py <label> <jmh.jar> <fixtures-dir> <out-dir> [extra jvm args...]
"""
import json, os, subprocess, sys, threading, time

label, jar, fixtures, out = sys.argv[1:5]
extra = sys.argv[5:]
os.makedirs(out, exist_ok=True)
graphs = os.path.join(out, "graphs")
props = ["-Xmx4g", "-XX:+UseG1GC", "-Dgraphite.correctness.only=true", "-XX:+ExitOnOutOfMemoryError",
         f"-Dgraphite.fixture64.output={graphs}"]
for f, p in [("android.jar", "android"), ("tika.jar", "tika"), ("hive.jar", "hive"),
             ("kotlin-compiler.jar", "kotlin.compiler")]:
    props.append(f"-D{p}.jar.path={os.path.join(fixtures, f)}")
props += extra
argv = ["java", "-Xmx4g", "-cp", jar, "org.openjdk.jmh.Main",
        r".*Fixture64BuildBenchmark\.buildAndSaveDistinctRealGraphs$",
        "-f", "1", "-wi", "0", "-i", "1", "-bm", "ss", "-bs", "1", "-to", "7200s", "-tu", "ms",
        "-foe", "true", "-rf", "json", "-rff", os.path.join(out, "jmh.json"), "-jvmArgs", " ".join(props)]
env = {k: v for k, v in os.environ.items() if k not in ("_JAVA_OPTIONS", "JDK_JAVA_OPTIONS")}
env["JAVA_TOOL_OPTIONS"] = "-Xmx4g -XX:+UseG1GC -XX:+ExitOnOutOfMemoryError"

def status(pid):
    fields = {}
    with open(f"/proc/{pid}/status") as f:
        for line in f:
            k, _, v = line.partition(":")
            if k in ("VmHWM", "VmRSS", "RssAnon", "RssFile", "RssShmem"):
                fields[k] = int(v.split()[0]) * 1024
    with open(f"/proc/{pid}/stat") as f:
        parts = f.read().rsplit(")", 1)[1].split()
    tick = os.sysconf("SC_CLK_TCK")
    fields["cpu_s"] = (int(parts[11]) + int(parts[12])) / tick
    return fields

def fork_pid():
    for pid in os.listdir("/proc"):
        if not pid.isdigit():
            continue
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as f:
                if b"ForkedMain" in f.read():
                    return int(pid)
        except OSError:
            pass
    return None

samples, peak = [], {}
done = threading.Event()

def sample():
    pid = None
    start = time.time()
    while not done.is_set():
        pid = pid or fork_pid()
        if pid:
            try:
                s = status(pid)
            except (OSError, IndexError):
                pid = None
                continue
            s["t"] = round(time.time() - start, 1)
            samples.append(s)
            for k, v in s.items():
                if k != "t" and v > peak.get(k, -1):
                    peak[k] = v
                    if k == "VmRSS":
                        peak["at_peak_rss"] = dict(s)
        time.sleep(0.5)

t = threading.Thread(target=sample)
t.start()
started = time.time()
with open(os.path.join(out, "jmh.log"), "w") as log:
    rc = subprocess.run(argv, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
done.set()
t.join()
result = {"label": label, "exit": rc, "wall_s": round(time.time() - started, 1), "peak": peak,
          "samples": len(samples)}
with open(os.path.join(out, "samples.json"), "w") as f:
    json.dump(samples, f)
with open(os.path.join(out, "result.json"), "w") as f:
    json.dump(result, f, indent=1)
gib = lambda b: round(b / 2**30, 3)
print(label, "exit", rc, "wall", result["wall_s"], "s; fork peak VmHWM", gib(peak.get("VmHWM", 0)),
      "GiB; at peak RSS: anon", gib(peak.get("at_peak_rss", {}).get("RssAnon", 0)),
      "file", gib(peak.get("at_peak_rss", {}).get("RssFile", 0)),
      "; max anon", gib(peak.get("RssAnon", 0)), "max file", gib(peak.get("RssFile", 0)),
      "; fork cpu", peak.get("cpu_s"))
