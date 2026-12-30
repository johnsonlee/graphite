"""Exporter tests use synthetic records only to check parsing and validation."""

import hashlib
import itertools
import json
import tempfile
import unittest
from pathlib import Path
from subprocess import CompletedProcess
from unittest.mock import patch

import export_apk as apk
from model import load_data


class SampleArchive:
    """In-memory local evidence with reversed rows and private fields."""

    def __init__(self, recheck=True):
        self.hashes = {}
        self.metrics = []
        self.requests = []
        keys = [f"private-name-{i}" for i in range(5)]
        shas = dict(zip(apk.ARMS, ("a" * 40, "b" * 40, "c" * 40)))
        pins = dict(shas, stableTag="v2.19.0", private="private-host")
        identity = {f"{arm}.bin": sha * 2 for arm, sha in shas.items()}
        identity.update({"main.jar": "new", "stable.jar": "old", "query/run.py": "runner"})
        orders = {
            "v3": [list(p) for p in itertools.permutations(apk.ARMS)],
            "v4": [["head", "main"], ["main", "head"]] * 2,
            "build": [list(apk.ARMS), list(reversed(apk.ARMS))],
        }
        session = dict(keys=keys, pins=pins, identity=identity, orders=orders, start={"utc": "2026-12-30T10:00:00Z"})
        self.docs = {
            "session.json": session,
            "finished.json": {"utc": "2026-12-30T11:00:00Z"},
            "pinned.json": {"pins": pins.copy(), "fixtures": dict.fromkeys(keys, "/private/path")},
            "sources.json": {
                "sourceTrees": {arm: {"sha": sha} for arm, sha in shas.items()},
                "graphs": {fmt: {key: dict(nodes=10, edges=n) for key in keys} for fmt, n in (("v3", 2), ("v4", 3))},
            },
            "audit.json": dict(fullyComplete=True, errors=[], requests=4784, statusCounts={"200": 4784},
                               blocks={k: [len(v), len(v)] for k, v in orders.items()}),
        }
        for scope, blocks in orders.items():
            for i, order in enumerate(blocks):
                for arm in order:
                    if scope == "build":
                        self.build("", i, arm)
                        units = apk.BUILD_METRICS
                        values = {"build-save": 2000 + i, "build-rss": 8, "build-cpu": 3}
                    else:
                        self.query(scope, i, arm)
                        units = apk.QUERY_METRICS
                        values = {k: {"p95": 19, "p50": 10, "first": 1}.get(k.partition(".")[2], 50) + i
                                  for k in units}
                    for k, value in values.items():
                        self.metrics.append(dict(series=scope, revision=arm, sha=shas[arm], metric=k, block=i,
                                                 unit=units[k], value=value))
        if recheck:
            self.docs["recheck/session.json"] = dict(session, orders={"build": [["head", "stable", "main"]]})
            self.docs["recheck/finished.json"] = {"utc": "2026-12-30T12:00:00Z"}
            self.hashes["recheck/session.json"] = "present"
            for arm in apk.ARMS:
                self.build("recheck/", 0, arm)
        self.metrics.reverse()
        self.requests.reverse()

    def query(self, scope, block, arm):
        path = f"query-{scope}/{block}-{arm}"
        binary = self.docs["session.json"]["identity"][arm + ".bin"]
        self.docs[path + "/audit.json"] = dict(status="verified", graphs=5, requests=184, binary=binary, script="runner")
        self.docs[path + "/protocol.json"] = dict(concurrency=4, stages=dict(apk.STAGES), order=list(apk.CASES),
                                                  binarySha256=binary, scriptSha256="runner", host="private-host")
        for stage, reps in apk.STAGES.items():
            for seq in range(reps * 8):
                self.hashes[f"{path}/query/{stage}/{seq:04d}.json"] = "private-response-hash"
                self.requests.append(dict(series=scope, block=block, revision=arm, stage=stage, sequence=seq,
                                          case=apk.CASES[seq % 8], worker=seq % 4, status="200", bytes=7,
                                          passed="True", complete="True", requestMs=seq // 8 + 1 + block,
                                          sha256="private-response-hash"))

    def build(self, prefix, block, arm):
        keys = self.docs["session.json"]["keys"]
        records = [dict(arm=arm, key=k, code=0, complete=True, nodes=10,
                        heap=[["START\t8589934592\t8589934592", "SHUTDOWN"]]) for k in keys]
        self.docs[f"{prefix}build/{block}-{arm}/summary.json"] = dict(
            arm=arm, block=block, keys=keys, records=records, complete=True, readback=True,
            jarSha256="old" if arm == "stable" else "new", wallMs=2000 + block + (500 if prefix else 0),
            cpuSeconds=3, userSeconds=2, systemSeconds=1, peakRssBytes=8 << 20,
        )

    def json(self, name):
        return self.docs[name]

    def rows(self, name):
        return {"metrics.csv": self.metrics, "requests.csv": self.requests}[name]

    def read(self, name):
        return b"private"


class ExportTests(unittest.TestCase):
    def export(self, archive, interference=True, source=None):
        with patch.object(apk, "Archive", return_value=archive):
            return apk.export(Path("test-archive"), interference, source)

    def test_optional_link_preserves_the_measured_sha_and_only_exports_verified_source(self):
        commit = "d" * 40
        trees = ["e"*40, "f"*40, "a"*40]
        results = [CompletedProcess([], 0), CompletedProcess([], 0, stdout="\n".join(trees * 2))]
        with patch.object(apk.subprocess, "run", side_effect=results) as git:
            data = self.export(SampleArchive(), source=commit)
        self.assertEqual(data["revisions"]["head"], "b"*40)
        self.assertEqual(data["comparisonSource"], {"measured": "b"*40, "commit": commit})
        self.assertNotIn("private", json.dumps(data))
        ancestor, compare = [call.args[0] for call in git.call_args_list]
        self.assertEqual(ancestor[-4:], ["merge-base", "--is-ancestor", commit, data["revisions"]["main"]])
        self.assertEqual(compare[-6:], [f"{sha}:{path}" for sha in ("b"*40, commit)
                                       for path in ("backend", "cli", "frontend")])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "data.json"
            path.write_text(json.dumps(data))
            self.assertEqual(load_data(path), data)

    def test_invalid_unreachable_or_mismatched_sources_rejected(self):
        bad_tree = "\n".join(["a"*40] * 5 + ["d"*40])
        for source, responses in [
            ("--help", []),
            ("d"*40, [CompletedProcess([], 1)]),
            ("d"*40, [CompletedProcess([], 0), CompletedProcess([], 0, stdout=bad_tree)]),
            ("d"*40, [CompletedProcess([], 0), CompletedProcess([], 1, stdout="")]),
        ]:
            with self.subTest(source=source, responses=responses), \
                    patch.object(apk.subprocess, "run", side_effect=responses), self.assertRaises(ValueError):
                self.export(SampleArchive(), source=source)

    def test_only_public_fields_and_correct_block_order(self):
        data = self.export(SampleArchive())
        self.assertNotIn("private", json.dumps(data))
        self.assertNotIn("comparisonSource", data)
        self.assertEqual(data["nodes"], 50)
        self.assertEqual(data["edges"], {"v3": 10, "v4": 15})
        self.assertEqual(data["requests"], 4784)
        self.assertIs(data["buildInterference"], True)
        series = data["series"]
        self.assertEqual(series["v3"]["deep.p95"]["main"], [19, 20, 21, 22, 23, 24])
        self.assertEqual(series["v4"]["deep.p50"], {k: [10, 11, 12, 13] for k in ("head", "main")})
        self.assertEqual(series["build"]["build-save"]["head"], [2000, 2001])
        self.assertEqual(series["recheck"]["build-save"]["stable"], [2500])
        self.assertEqual(series["recheck"]["build-rss"]["main"], [8])
        self.assertEqual(series["recheck"]["build-cpu"]["main"], [3])

    def test_recheck_optional_and_interference_explicit(self):
        archive = SampleArchive(recheck=False)
        data = self.export(archive, False)
        self.assertNotIn("recheck", data["series"])
        self.assertIs(data["buildInterference"], False)
        with self.assertRaises(ValueError):
            self.export(archive, None)

    def test_incomplete_or_mismatched_evidence_rejected(self):
        for name, change in [
            ("audit.json", {"fullyComplete": False}),
            ("audit.json", {"statusCounts": {"200": 4783, "500": 1}}),
            ("query-v3/0-main/protocol.json", {"concurrency": 1}),
            ("query-v4/1-main/audit.json", {"binary": "different"}),
            ("build/0-head/summary.json", {"readback": False}),
            ("recheck/build/0-head/summary.json", {"complete": False}),
            ("recheck/session.json", {"pins": {}}),
        ]:
            with self.subTest(name=name, change=change), self.assertRaises(ValueError):
                archive = SampleArchive()
                archive.docs[name].update(change)
                self.export(archive)

    def test_metrics_require_exact_sha_units_values_and_cardinality(self):
        for change in ({"sha": "f" * 40}, {"unit": "bytes"}, {"value": "nan"}, {"metric": "private"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                archive = SampleArchive()
                archive.metrics[0].update(change)
                self.export(archive)
        archive = SampleArchive()
        archive.metrics.pop()
        with self.assertRaisesRegex(ValueError, "missing metric"):
            self.export(archive)
        archive.metrics.append(archive.metrics[0])
        with self.assertRaisesRegex(ValueError, "duplicate metric"):
            self.export(archive)

    def test_request_schedule_status_and_raw_percentiles(self):
        for change in ({"status": "500"}, {"passed": "False"}, {"complete": "False"}, {"sequence": 99}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                archive = SampleArchive()
                archive.requests[0].update(change)
                self.export(archive)
        archive = SampleArchive()
        archive.requests[0] = archive.requests[1]
        with self.assertRaisesRegex(ValueError, "duplicate request"):
            self.export(archive)
        for quantile in ("p50", "p95", "first"):
            with self.subTest(quantile=quantile), self.assertRaisesRegex(ValueError, "incorrect " + quantile):
                archive = SampleArchive()
                next(r for r in archive.metrics if r["metric"] == "deep." + quantile)["value"] += 0.25
                self.export(archive)

    def test_tampering_after_checksums(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "SHA256SUMS").write_text(hashlib.sha256(b"{}").hexdigest() + "  audit.json\n")
            (root / "audit.json").write_text('{"fullyComplete": true}')
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                apk.Archive(root).json("audit.json")


if __name__ == "__main__":
    unittest.main()
