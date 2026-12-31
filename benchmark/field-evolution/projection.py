"""Four-client correctness gate for the test-only JVM projection. No timing verdict."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.client import HTTPConnection
import json
from pathlib import Path
import subprocess
import threading

KINDS = ("ASSIGN", "PARAMETER_PASS", "RETURN_VALUE", "FIELD_STORE", "FIELD_LOAD",
         "ARRAY_STORE", "ARRAY_LOAD", "CAST", "PHI")


def truth(path):
    rows = {}
    for line in path.read_text().splitlines():
        graph, *numbers = line.split("\t")
        node, argc, edge, count, methods, types, population = map(int, numbers)
        if graph in rows or count <= 0 or population <= 0:
            raise ValueError("bad source row")
        rows[graph] = [(node, argc), (edge, count), (0, methods), (0, types), (12, population)]
    if len(rows) != 64:
        raise ValueError("expected 64 distinct graphs")
    return rows


def expected(rows, state, changed):
    result = []
    reads = int(state == "S2")
    for i, (graph, columns) in enumerate(rows.items()):
        edge = columns[1][0]
        values = []
        for family, (key, number) in enumerate(columns, 1):
            if changed and reads and i == 0 and family == 3:
                number += 1
            values.append(dict(family=family, key=key, value=number, reads=reads, hits=reads))
        result.append(dict(graphId=graph, source=edge >> 33, target=(edge >> 4) & 0x1fffffff,
                           kind=KINDS[edge & 15], values=values))
    return dict(rows=result, rowCount=len(result))


def canonical(value):
    return json.dumps(value, sort_keys=True, allow_nan=False, separators=(",", ":"))


def unique(items):
    obj = dict(items)
    if len(items) != len(obj):
        raise ValueError("duplicate response key")
    return obj


def consume(port, oracle, path):
    with closing(HTTPConnection("127.0.0.1", port, timeout=90)) as client:
        client.request("GET", "/test/projection", headers={"Connection": "close"})
        response = client.getresponse()
        body = response.read()
    path.write_bytes(body)
    if response.status != 200 or canonical(json.loads(body, object_pairs_hook=unique)) != oracle:
        raise ValueError(f"wrong status or projection in {path}")


def verify(args, rows, state, changed):
    out = args.output / (state + ("-change" if changed else ""))
    out.mkdir()
    data = args.data / ("plain" if state == "S0" else "added")
    cmd = [args.java, "-Xms4g", "-Xmx4g", "-XX:+UseG1GC", "-XX:+ExitOnOutOfMemoryError",
           "-cp", args.classpath.read_text().strip(), "io.johnsonlee.graphite.cli.FieldProjectionServer",
           data, args.output / "keys.tsv", state]
    if changed:
        cmd.append(args.data / "changed")
    oracle = canonical(expected(rows, state, changed))
    with (out / "server.log").open("xb") as log:
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log)
        try:
            for line in proc.stdout:
                log.write(line)
                if line.startswith(b"READY64 "):
                    port = int(line.split()[1])
                    break
            else:
                raise RuntimeError(f"no readiness in {out}")
            consume(port, oracle, out / "first.json")
            barrier = threading.Barrier(4, timeout=90)

            def request(i):
                barrier.wait()
                consume(port, oracle, out / f"request-{i}.json")

            with ThreadPoolExecutor(max_workers=4) as workers:
                list(workers.map(request, range(16)))
        finally:
            proc.stdin.close()
            proc.wait(timeout=120)
        if proc.returncode:
            raise RuntimeError(f"server exited {proc.returncode}")
    print(out.name, "verified 17 responses", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("java", "classpath", "oracle", "data", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    rows = truth(args.oracle)
    args.output.mkdir()
    keys = "".join(f"{g}\t{v[0][0]}\t{v[1][0]}\n" for g, v in rows.items())
    (args.output / "keys.tsv").write_text(keys)
    for state in ("S0", "S1", "S2"):
        verify(args, rows, state, False)
    for state in ("S1", "S2"):
        verify(args, rows, state, True)


if __name__ == "__main__":
    main()
