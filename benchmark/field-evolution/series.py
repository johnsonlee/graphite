"""Separate process and repeated all-graph HTTP receipts for the field experiment on macOS."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import ctypes as ct
import hashlib
from http.client import HTTPConnection
import json
from math import ceil
import os
from pathlib import Path
import platform
import re
from queue import Queue
import subprocess
import sys
from threading import Barrier, Thread
from time import monotonic_ns

from projection import canonical, expected, truth, unique


def file_sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def runtime_pin(cp):
    """Bind the ordered classpath, including absent Gradle outputs that may appear later."""
    entries = []
    for raw in cp.read_text().strip().split(os.pathsep):
        path = Path(raw)
        if not path.is_absolute() or path.is_symlink() or "*" in raw:
            raise ValueError("expected explicit absolute classpath")
        if path.suffix == ".jar" and not path.is_file():
            raise ValueError(f"missing runtime JAR {path.name}")
        if path.is_dir():
            files = {}
            for f in sorted(path.rglob("*")):
                if f.is_symlink():
                    raise ValueError("linked classpath member")
                if f.is_file():
                    files[str(f.relative_to(path))] = file_sha(f)
            entries.append([raw, files])
        else:
            entries.append([raw, file_sha(path) if path.exists() else None])
    return hashlib.sha256(json.dumps(entries).encode()).hexdigest()


def verify_pins(mode, scope, pins, actual):
    labels = {label[0] for label in arms(mode, scope)}
    if set(pins) != labels or set(actual) != labels:
        raise ValueError("missing or unexpected build provenance")
    for label in labels:
        if (not re.fullmatch("[0-9a-f]{40}", pins[label]["revision"])
                or actual[label] != pins[label]["runtime"]):
            raise ValueError(f"wrong locked runtime for {label}")


def record(path, value):
    with path.open("x") as stream:
        json.dump(value, stream, sort_keys=True, allow_nan=False)


def inventory(root, rows):
    result = {}
    for graph in rows:
        folder = root / graph
        if folder.is_symlink() or folder.resolve().parent != root.resolve():
            raise ValueError("expected a direct graph directory")
        for member in sorted(folder.rglob("*")):
            if member.is_symlink():
                raise ValueError("linked graph member")
            if member.is_file():
                result[str(member.relative_to(root))] = file_sha(member)
    return result


def snapshot(pid):
    # Darwin rusage_info_v2 starts with UUID, user time, system time, ...
    lib = ct.CDLL(None, use_errno=True)
    tb = (ct.c_uint32 * 2)()
    data = (ct.c_uint64 * 20)()
    if lib.mach_timebase_info(ct.byref(tb)) or lib.proc_pid_rusage(pid, 2, ct.byref(data)):
        raise OSError(ct.get_errno(), "process accounting failed")
    return dict(pid=pid, ns=monotonic_ns(), timebase=list(tb), user=data[2], system=data[3],
                cpuNs=(data[2] + data[3]) * tb[0] / tb[1], rssBytes=data[8])


def concurrency(intervals, count, clients):
    """Count client calls in flight over half-open intervals, excluding validation."""
    if count < clients or count % clients or len(intervals) != count:
        raise ValueError("incomplete batch")
    lanes = [[] for _ in range(clients)]
    events = []
    for lane, start, end in intervals:
        if not 0 <= lane < clients or start >= end:
            raise ValueError("invalid client interval")
        lanes[lane].append((start, end))
        events.extend(((start, 1), (end, -1)))
    for lane in lanes:
        lane.sort()
        if len(lane) != count // clients or any(y > z for (_, y), (z, _) in zip(lane, lane[1:])):
            raise ValueError("invalid serial client schedule")
    active = peak = 0
    for _, delta in sorted(events):
        active += delta
        peak = max(peak, active)
    if peak != clients:
        raise ValueError(f"observed only {peak} of {clients} clients in flight together")
    return peak


def batch(dest, port, pid, count, clients, oracle):
    dest.mkdir()
    barrier = Barrier(clients, timeout=90)

    def worker(index):
        barrier.wait()
        samples = []
        for i in range(index, count, clients):
            with closing(HTTPConnection("127.0.0.1", port, timeout=90)) as client:
                start = monotonic_ns()
                client.request("GET", "/test/projection", headers={"Connection": "close"})
                response = client.getresponse()
                body = response.read()
                end = monotonic_ns()
            (dest / f"{i}.body").write_bytes(body)
            receipt = dict(client=index, begin=start, end=end, status=response.status,
                           bytes=len(body), sha256=hashlib.sha256(body).hexdigest())
            record(dest / f"{i}.json", receipt)
            if response.status != 200 or canonical(json.loads(body, object_pairs_hook=unique)) != oracle:
                raise ValueError(f"invalid projection {dest}/{i}")
            samples.append((index, start, end))
        return samples

    start = snapshot(pid)
    with ThreadPoolExecutor(max_workers=clients) as pool:
        intervals = [row for group in pool.map(worker, range(clients)) for row in group]
    end = snapshot(pid)
    peak = concurrency(intervals, count, clients)
    values = sorted(b - a for _, a, b in intervals)
    result = dict(before=start, after=end, cpuNs=end["cpuNs"] - start["cpuNs"],
                  wallNs=end["ns"] - start["ns"], count=count, clients=clients, peakInFlight=peak)
    if count > 1:
        for p in (50, 95):
            result[f"p{p}Ns"] = values[ceil(count * p / 100) - 1]
    record(dest / "receipt.json", result)


def run(dest, cmd, oracle, workload):
    dest.mkdir()
    record(dest / "command.json", [str(x) for x in cmd])
    with (dest / "server.log").open("xb") as log:
        launch = monotonic_ns()
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log)
        ready = Queue()

        def drain():
            for line in proc.stdout:
                log.write(line)
                if line.startswith(b"READY64 "):
                    ready.put(int(line.split()[1]))
            ready.put(None)

        thread = Thread(target=drain, daemon=True)
        thread.start()
        try:
            port = ready.get(timeout=180)
            if not port:
                raise RuntimeError("no readiness")
            start = snapshot(proc.pid)
            record(dest / "ready.json", dict(launch=launch, ready=start, elapsedNs=start["ns"] - launch))
            if workload != "startup":
                batch(dest / "first", port, proc.pid, 1, 1, oracle)
                batch(dest / "warmup", port, proc.pid, 2, 1, oracle)
                clients, count = {"pressure": (4, 80), "isolated": (1, 40)}[workload]
                batch(dest / workload, port, proc.pid, count, clients, oracle)
        finally:
            proc.stdin.close()
            pid, status, usage = os.wait4(proc.pid, 0)
            proc.returncode = os.waitstatus_to_exitcode(status)
            thread.join(5)
            record(dest / "exit.json", dict(pid=pid, exit=proc.returncode, user=usage.ru_utime,
                                             system=usage.ru_stime, peakBytes=usage.ru_maxrss))
        if proc.returncode or thread.is_alive() or b"OutOfMemoryError:" in (dest / "server.log").read_bytes():
            raise RuntimeError("server did not exit cleanly")


def arms(mode, scope):
    groups = {"shared-v3": ["M0", "V0", "H0"], "native-v4": ["M0", "H0"],
              "fields": ["H0", "H1", "H2"]}
    if mode not in ("formal", "daily") or scope not in groups:
        raise ValueError("unknown measurement mode or comparison")
    return [x for x in groups[scope] if mode == "formal" or x.startswith("H")]


def schedule(mode, scope, variants):
    labels = arms(mode, scope)
    if set(variants) != set(labels):
        raise ValueError("missing or unexpected arm")
    for label, item in variants.items():
        if item["state"] != "S" + label[1]:
            raise ValueError("incorrect field path")
    if scope == "fields" and len({v["classpath"] for v in variants.values()}) != 1:
        raise ValueError("different candidate binaries between states")
    if mode == "daily":
        return labels
    result = []
    for i in range(3 if len(labels) == 3 else 1):
        rotated = labels[i:] + labels[:i]
        result.extend(rotated)
        result.extend(reversed(rotated))
    return result


def main(plan, dest):
    if platform.system() != "Darwin":
        raise RuntimeError("requires macOS process counters")
    config = json.loads(plan.read_text(), object_pairs_hook=unique)
    if config["order"] != schedule(config["mode"], config["scope"], config["variants"]):
        raise ValueError("order differs from the declared schedule")
    if config["scope"] == "fields" and Path(config["plain"]).samefile(config["added"]):
        raise ValueError("plain and extended inputs alias")
    if config["mode"] == "formal" and not config.get("stableTag"):
        raise ValueError("missing stable tag")
    def verify_inputs():
        actual = {k[0]: runtime_pin(Path(v["classpath"]))
                  for k, v in config["variants"].items() if k.endswith("0")}
        verify_pins(config["mode"], config["scope"], config["pins"], actual)
        for name in ("java", "oracle"):
            if file_sha(Path(config[name])) != config[name + "Sha256"]:
                raise ValueError(f"changed {name}")
    verify_inputs()
    rows = truth(Path(config["oracle"]))
    dest.mkdir()
    record(dest / "plan.json", config)
    keys = dest / "keys.tsv"
    keys.write_text("".join(f"{g}\t{v[0][0]}\t{v[1][0]}\n" for g, v in rows.items()))
    for index, arm in enumerate(config["order"]):
        variant = config["variants"][arm]
        state = variant["state"]
        if state not in {"S0", "S1", "S2"}:
            raise ValueError("unknown projection state")
        root = Path(config["plain" if state == "S0" else "added"])
        seal = config["seals"][str(root)]
        oracle = canonical(expected(rows, state, False))
        cmd = [config["java"], "-Xms4g", "-Xmx4g", "-XX:+UseG1GC", "-XX:+ExitOnOutOfMemoryError",
               "-cp", Path(variant["classpath"]).read_text().strip(),
               "io.johnsonlee.graphite.cli.FieldProjectionServer", root, keys, state]
        for workload in ("startup", "pressure", "isolated"):
            out = dest / f"{index:03}-{arm}-{workload}"
            verify_inputs()
            if inventory(root, rows) != seal:
                raise ValueError("changed input before launch")
            run(out, cmd, oracle, workload)
            verify_inputs()
            if inventory(root, rows) != seal:
                raise ValueError("changed input during run")
            print(out.name, "verified", flush=True)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
