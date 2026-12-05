#!/usr/bin/env python3
"""Build and reopen matched frontend fixtures. Writes correctness evidence, no timing data."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

REPO = Path(__file__).resolve().parents[2]
APPLE = REPO / "frontend/apple/Fixtures/AcmeShop"
NATIVE = REPO / "frontend/native/tests/fixtures"
QUERIES = (
    "MATCH (n) RETURN labels(n) AS labels, count(*) AS count ORDER BY labels",
    "MATCH (c:CallSite) RETURN c.id AS id, properties(c) AS p ORDER BY id",
    "MATCH (s)-[r]->(d) RETURN s.id AS source, type(r) AS relation, r.kind AS kind, d.id AS target ORDER BY source, relation, target",
    "MATCH (p:Parameter) RETURN p.id AS id, p.method AS method ORDER BY id",
)
JS = {
    "entry.mjs": ("import {f} from './a.mjs'; export function outer(){function unused(){}}; "
                  "f();f(undefined);f(...[]);f(...[2,2]);f(...xs);console.log('Ω');\n"),
    "a.mjs": "export function f(a=7){return a}; export function unusedAgain(){};\n",
    "bad.js": "function unfinished( {\n",
}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="fresh evidence directory")
    for revision in ("baseline", "candidate"):
        for component in ("cli", "jvm", "js", "apple"):
            parser.add_argument(f"--{revision}-{component}", type=Path, required=True)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    js = out / "js-input"
    js.mkdir()
    for name, body in JS.items():
        (js / name).write_text(body, encoding="utf-8")
    configs = {}
    tools = {}
    for rev in ("baseline", "candidate"):
        paths = {key: getattr(args, rev + "_" + key).resolve(strict=True) for key in ("cli", "jvm", "js", "apple")}
        configs[rev] = (paths["cli"], dict(os.environ, JAVA_TOOL_OPTIONS="-Xmx8g",
                            **{f"GRAPHITE_FRONTEND_{k.upper()}": str(paths[k]) for k in ("jvm", "js", "apple")}))
        tools[rev] = {k: {"path": str(v), "sha256": digest(v)} for k, v in paths.items()}
    fixtures = [*sorted(js.iterdir()), APPLE / "Package.swift", *sorted((APPLE / "Sources").rglob("*.swift")),
                NATIVE / "checkout-elf.bin", NATIVE / "sectionless-elf.bin"]
    report = {"tools": tools, "inputs": {str(p): digest(p) for p in fixtures}, "queries": QUERIES, "public_rows": {}}

    def run(label, rev, *argv):
        cli, env = configs[rev]
        cmd = [str(cli), *map(str, argv)]
        with (out / "commands.jsonl").open("a") as log:
            print(json.dumps({"label": label, "reader": rev, "argv": cmd}), file=log)
        result = subprocess.run(cmd, env=env, capture_output=True)
        (out / (label + ".out")).write_bytes(result.stdout)
        (out / (label + ".err")).write_bytes(result.stderr)
        if result.returncode:
            raise RuntimeError(f"{label} failed; see {out / (label + '.err')}")
        return result.stdout

    for lang, source in (("js", js), ("swift", APPLE)):
        expected = {}
        for producer in configs:
            graph = out / f"{lang}-{producer}.graphite"
            unpacked = out / f"{lang}-{producer}-directory"
            # Build once to prepare the package index, then reuse those exact source/index inputs.
            flags = ["--skip-build"] if lang == "swift" and producer == "candidate" else []
            run(f"{lang}-{producer}-build", producer, "build", "--lang", lang, source, "-o", graph, *flags)
            run(f"{lang}-{producer}-verify", producer, "verify", graph)
            run(f"{lang}-{producer}-unpack", producer, "unpack", graph, unpacked)
            for reader in configs:
                for form, path in (("archive", graph), ("dir", unpacked)):
                    for i, query in enumerate(QUERIES):
                        label = f"{lang}-{producer}-{reader}-{form}-q{i}"
                        answer = json.loads(run(label, reader, "query", path, query, "--format", "json"))
                        public = (answer["columns"], answer["rows"])
                        if i in expected and expected[i] != public:
                            raise ValueError(f"Public result differs at {label}; see raw JSON in {out}")
                        expected[i] = public
            if producer == "candidate":
                for form, path in (("archive", graph), ("dir", unpacked)):
                    inventory = json.loads(run(f"{lang}-facts-{form}", "candidate", "facts", "inventory", path))["inventory"]
                    if form == "archive":
                        archive_inventory = inventory
                    elif archive_inventory != inventory:
                        raise ValueError(f"{lang} semantic inventory changed after unpack")
                for item in archive_inventory["families"]:
                    family = item["definition"]["id"]
                    answers = []
                    for form, path in (("archive", graph), ("dir", unpacked)):
                        raw = run(f"{lang}-{family['namespace']}-{family['name']}-{form}", "candidate",
                                  "facts", "select", path, "--namespace", family["namespace"],
                                  "--name", family["name"], "--version", family["version"])
                        rows = [json.loads(line) for line in raw.splitlines()]
                        assert rows[-1]["execution_complete"] and len(rows) - 1 == item["count"]
                        answers.append(([r["record"] for r in rows[:-1]], rows[-1]["coverage"]))
                    assert answers[0] == answers[1], family
                    if lang == "js" and family["name"] == "FunctionDeclaration":
                        names = {r["roles"].get("name", {}).get("value") for r in answers[0][0]}
                        assert {"unused", "unusedAgain"} <= names
                        assert any(c["coverage"]["kind"] == "partial" for c in answers[0][1])
                if lang == "swift":
                    subprocess.run(["python3", str(REPO / ".github/scripts/check-apple-dataset.py"),
                                    str(configs["candidate"][0]), str(graph)], check=True)
        report["public_rows"][lang] = [len(expected[i][1]) for i in range(len(QUERIES))]
    for filename in ("checkout-elf.bin", "sectionless-elf.bin"):
        graph = out / (filename + ".graphite")
        unpacked = out / (filename + "-directory")
        run(filename + "-build", "candidate", "build", "--input-format", "elf", NATIVE / filename, "-o", graph)
        run(filename + "-verify", "candidate", "verify", graph)
        run(filename + "-unpack", "candidate", "unpack", graph, unpacked)
        for name in ("Symbol", "Relocation", "LibraryRequest"):
            answers = []
            for form, path in (("archive", graph), ("dir", unpacked)):
                raw = run(f"{filename}-{name}-{form}", "candidate", "facts", "select", path,
                          "--namespace", "graphite.native", "--name", name, "--version", "1")
                rows = [json.loads(line) for line in raw.splitlines()]
                assert rows[-1]["execution_complete"]
                answers.append(([r["record"] for r in rows[:-1]], rows[-1]["coverage"]))
            assert answers[0] == answers[1], filename + "/" + name
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(out / "report.json")


if __name__ == "__main__":
    main()
