"""Export numeric results from a completed local five-APK benchmark archive."""

import argparse
import csv
import hashlib
import itertools
import json
import math
import re
import subprocess
from collections import defaultdict
from datetime import datetime
from pathlib import Path

from model import ARMS, METRICS, require, unique, unit

CASES = ("fanout", "count-all", "deep", "callsite-count", "skew", "zero", "generic-return", "activity")
STAGES = {"firstUse": 1, "warmup": 2, "pressure": 20}
CONCURRENCY = 4
REQUESTS_PER_RUN = sum(STAGES.values()) * len(CASES)
BLOCKS = {"v3": 6, "v4": 4, "build": 2}
QUERY_METRICS = {key: unit(key) for key in METRICS}
# The site displays build time in seconds. Keep original milliseconds in the export.
BUILD_METRICS = {"build-save": "ms", "build-cpu": "s", "build-rss": "MiB"}


class Archive:
    """Only read known evidence files. Never execute scripts or follow paths from the manifest."""

    def __init__(self, root):
        self.root = root
        self.hashes = {}
        for line in (root / "SHA256SUMS").read_text(encoding="utf-8").splitlines():
            digest, name = line.split("  ", 1)
            require(name not in self.hashes, "duplicate checksum")
            self.hashes[name] = digest

    def read(self, name):
        data = (self.root / name).read_bytes()
        require(self.hashes.get(name) == hashlib.sha256(data).hexdigest(), f"checksum mismatch for {name}")
        return data

    def json(self, name):
        return json.loads(self.read(name), object_pairs_hook=unique)

    def rows(self, name):
        return csv.DictReader(self.read(name).decode("utf-8").splitlines())


def finite(value):
    require(type(value) in (float, int) and math.isfinite(value) and value > 0, "invalid measurement")
    return value


def validate_session(session, pinned, sources):
    pins = session["pins"]
    require(pins == pinned["pins"], "revision pins changed")
    require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", pins["stableTag"]), "invalid stable tag")
    for arm in ARMS:
        require(re.fullmatch("[0-9a-f]{40}", pins[arm]) and
                sources["sourceTrees"][arm]["sha"] == pins[arm], "invalid commit SHA")
    keys = session["keys"]
    require(len(keys) == len(set(keys)) == 5 and set(keys) == pinned["fixtures"].keys(), "invalid graph set")
    for fmt in ("v3", "v4"):
        graphs = sources["graphs"][fmt]
        require(graphs.keys() == set(keys), "missing graph")
        for key, graph in graphs.items():
            require(all(type(graph[k]) is int and graph[k] > 0 for k in ("nodes", "edges"))
                    and graph["nodes"] == sources["graphs"]["v3"][key]["nodes"], "invalid graph counts")
    orders = session["orders"]
    require({k: len(v) for k, v in orders.items()} == BLOCKS, "incomplete schedule")
    require(set(map(tuple, orders["v3"])) == set(itertools.permutations(ARMS)), "invalid v3 schedule")
    for fmt, arms in (("v4", ARMS[1:]), ("build", ARMS)):
        first = orders[fmt][0]
        require(sorted(first) == sorted(arms) and orders[fmt] == [first, first[::-1]] * (BLOCKS[fmt] // 2),
                "unmatched paired blocks")


def read_metrics(archive, pins):
    # Index by block number, never by CSV row order. Missing values must not turn into zero.
    series = {}
    for fmt, blocks in BLOCKS.items():
        arms = ARMS[1:] if fmt == "v4" else ARMS
        metrics = BUILD_METRICS if fmt == "build" else QUERY_METRICS
        series[fmt] = {key: {arm: [None] * blocks for arm in arms} for key in metrics}
    for row in archive.rows("metrics.csv"):
        fmt, key, arm = row["series"], row["metric"], row["revision"]
        block = int(row["block"])
        units = BUILD_METRICS if fmt == "build" else QUERY_METRICS
        require(fmt in series and key in units and row["unit"] == units[key], "unknown metric or unit")
        require(arm in series[fmt][key] and row["sha"] == pins[arm], "unmatched metric revision")
        values = series[fmt][key][arm]
        require(0 <= block < len(values) and values[block] is None, "invalid or duplicate metric block")
        values[block] = finite(float(row["value"]))
    require(all(None not in values for metrics in series.values() for arms in metrics.values()
                for values in arms.values()), "missing metric")
    return series


def check_queries(archive, session, series):
    runs = {}
    for fmt in ("v3", "v4"):
        for block, order in enumerate(session["orders"][fmt]):
            for arm in order:
                folder = f"query-{fmt}/{block}-{arm}"
                protocol = archive.json(f"{folder}/protocol.json")
                audit = archive.json(f"{folder}/audit.json")
                require(protocol["concurrency"] == CONCURRENCY and protocol["stages"] == STAGES
                        and protocol["order"] == list(CASES), "unexpected request schedule")
                require(audit["status"] == "verified" and audit["graphs"] == len(session["keys"])
                        and audit["requests"] == REQUESTS_PER_RUN
                        and audit["binary"] == protocol["binarySha256"] == session["identity"][arm + ".bin"]
                        and audit["script"] == protocol["scriptSha256"] == session["identity"]["query/run.py"],
                        "unverified query run")
                runs[fmt, block, arm] = folder

    durations = defaultdict(list)
    seen = set()
    for row in archive.rows("requests.csv"):
        run = row["series"], int(row["block"]), row["revision"]
        stage, seq = row["stage"], int(row["sequence"])
        require(run in runs and stage in STAGES and 0 <= seq < len(CASES) * STAGES[stage]
                and row["case"] == CASES[seq % len(CASES)] and 0 <= int(row["worker"]) < CONCURRENCY,
                "unexpected request")
        require(row["status"] == "200" and row["passed"] == row["complete"] == "True", "failed request")
        require((run, stage, seq) not in seen, "duplicate request")
        seen.add((run, stage, seq))
        response = f"{runs[run]}/query/{stage}/{seq:04d}.json"
        require(row["sha256"] == archive.hashes.get(response) and len(archive.read(response)) == int(row["bytes"]),
                "response hash or size mismatch")
        durations[run, stage, row["case"]].append(finite(float(row["requestMs"])))

    count = len(runs) * REQUESTS_PER_RUN
    require(len(seen) == count, "incomplete request log")
    for run in runs:
        fmt, block, arm = run
        for case in CASES:
            pressure = sorted(durations[run, "pressure", case])
            # Nearest ranks 10 and 19 of 20 requests, independently for each case and block.
            expected = {"first": durations[run, "firstUse", case][0], "p50": pressure[9], "p95": pressure[18]}
            for stat, value in expected.items():
                require(series[fmt][case + "." + stat][arm][block] == value, f"incorrect {stat}")
    return count


def build_values(archive, prefix, session, nodes, block, arm):
    summary = archive.json(f"{prefix}build/{block}-{arm}/summary.json")
    jar = "stable.jar" if arm == "stable" else "main.jar"
    require(summary["arm"] == arm and summary["block"] == block and summary["complete"] is True
            and summary["readback"] is True and not summary.get("error")
            and summary["jarSha256"] == session["identity"][jar], "unverified build")
    records = summary["records"]
    require([r["key"] for r in records] == summary["keys"] == session["keys"], "incomplete build")
    for record in records:
        require(record["complete"] is True and record["arm"] == arm and record["code"] == 0
                and record["nodes"] == nodes[record["key"]]
                and record["heap"] == [["START\t8589934592\t8589934592", "SHUTDOWN"]], "invalid JVM receipt")
    require(math.isclose(summary["cpuSeconds"], summary["userSeconds"] + summary["systemSeconds"]),
            "inconsistent build CPU")
    return {"build-save": finite(summary["wallMs"]), "build-cpu": finite(summary["cpuSeconds"]),
            "build-rss": finite(summary["peakRssBytes"]) / 2**20}


def comparison_source(pins, commit):
    """Link only a reachable copy of the measured source directories, never relabel a run."""
    require(re.fullmatch('[0-9a-f]{40}', commit), "expected a full comparison source commit")
    git = ["git", "--no-replace-objects", "-C", str(Path(__file__).resolve().parents[2])]
    history = subprocess.run([*git, "merge-base", "--is-ancestor", commit, pins["main"]])
    require(history.returncode == 0, "comparison source must belong to the measured main history")
    paths = ("backend", "cli", "frontend")
    trees = subprocess.run([*git, "rev-parse", *[f"{sha}:{path}" for sha in (pins["head"], commit)
                                                 for path in paths]], capture_output=True, text=True)
    hashes = trees.stdout.splitlines()
    require(trees.returncode == 0 and len(hashes) == 2 * len(paths)
            and hashes[:len(paths)] == hashes[len(paths):], "comparison source directories do not match")
    return {"measured": pins["head"], "commit": commit}


def export(root, build_interference, source_commit=None):
    require(type(build_interference) is bool, "specify build interference")
    archive = Archive(root)
    session = archive.json("session.json")
    sources = archive.json("sources.json")
    validate_session(session, archive.json("pinned.json"), sources)
    start = datetime.fromisoformat(session["start"]["utc"])
    require(datetime.fromisoformat(archive.json("finished.json")["utc"]) >= start, "invalid session end")
    audit = archive.json("audit.json")
    require(audit["fullyComplete"] is True and audit["errors"] == []
            and audit["blocks"] == {k: [n, n] for k, n in BLOCKS.items()}, "incomplete audit")
    pins = session["pins"]
    series = read_metrics(archive, pins)
    count = check_queries(archive, session, series)
    require(audit["requests"] == count and audit["statusCounts"] == {"200": count}, "invalid request totals")

    graphs = sources["graphs"]
    nodes = {key: graph["nodes"] for key, graph in graphs["v3"].items()}
    for block, order in enumerate(session["orders"]["build"]):
        for arm in order:
            for key, value in build_values(archive, "", session, nodes, block, arm).items():
                require(series["build"][key][arm][block] == value, "incorrect build metric")
    if (root / "recheck").exists() or "recheck/session.json" in archive.hashes:
        extra = archive.json("recheck/session.json")
        require(all(extra[k] == session[k] for k in ("pins", "identity", "keys"))
                and extra["orders"] == {"build": [["head", "stable", "main"]]}
                and archive.json("recheck/finished.json")["utc"], "incomplete or mismatched recheck")
        series["recheck"] = {key: {} for key in BUILD_METRICS}
        for arm in ARMS:
            for key, value in build_values(archive, "recheck/", session, nodes, 0, arm).items():
                series["recheck"][key][arm] = [value]

    # Build the public document from known fields. No archive metadata or raw requests are copied.
    report = {
        "schema": 1, "date": start.date().isoformat(), "stableTag": pins["stableTag"],
        "revisions": {arm: pins[arm] for arm in ARMS}, "graphs": len(nodes), "nodes": sum(nodes.values()),
        "edges": {fmt: sum(g["edges"] for g in graphs[fmt].values()) for fmt in ("v3", "v4")},
        # Never export archive keys, package metadata, paths, hashes or source order.
        "sizes": sorted([nodes[k], graphs["v3"][k]["edges"], graphs["v4"][k]["edges"]] for k in nodes),
        "concurrency": CONCURRENCY, "pressure": STAGES["pressure"], "requests": count,
        "buildInterference": build_interference, "series": series,
    }
    if source_commit is not None:
        report["comparisonSource"] = comparison_source(pins, source_commit)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--comparison-source", help="Full commit SHA on measured main with matching product sources")
    interference = parser.add_mutually_exclusive_group(required=True)
    interference.add_argument("--build-interference", action="store_true")
    interference.add_argument("--no-build-interference", dest="build_interference", action="store_false")
    args = parser.parse_args()
    try:
        report = export(args.archive, args.build_interference, args.comparison_source)
        payload = json.dumps(report, indent=2, sort_keys=True, allow_nan=False) + "\n"
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(payload, encoding="utf-8")
    except (OSError, ValueError, KeyError, TypeError, OverflowError, csv.Error) as error:
        parser.error(f"cannot export APK benchmark: {error}")


if __name__ == "__main__":
    main()
