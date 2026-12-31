"""Compile small Go programs, remove their sources and test the shipped CLI in isolation."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


MODULE = "example.org/graphite/orders"
TARGETS = (("linux", "amd64", "elf"), ("darwin", "arm64", "macho"), ("windows", "amd64", "pe"))
SOURCE = '''package main

type Sink interface { Message() string }
type Event struct { Tag string `json:"tag"` }
func (e Event) Message() string { return e.Tag }

//go:noinline
func deliver(s Sink) { println(s.Message()) }

//go:noinline
func record(key string, code int) { println(key, code) }

//go:noinline
func neverLinked() { println("not in the executable") }

func next(code int) int { return code + 1 }

func main() {
    go func() { println("started") }()
    deliver(Event{Tag: "order"})
    record("invoice/ready", next(730))
}
'''
CALL_LINE = next(i for i, line in enumerate(SOURCE.splitlines(), 1) if 'record("' in line)


def compile_pair(source, root, target):
    goos, arch, _ = target
    env = dict(os.environ, GOARCH=arch, GOOS=goos, CGO_ENABLED="0", GOWORK="off",
               GOFLAGS="", GOPROXY="off", GOTOOLCHAIN="local")
    cases = []
    for variant, flags in (("plain", []), ("stripped", ["-trimpath", "-ldflags=-s -w"])):
        folder = root / f"{goos}-{arch}-{variant}"
        folder.mkdir()
        binary = folder / "orders"
        subprocess.run(["go", "build", "-buildvcs=false", *flags, "-o", binary, "."],
                       check=True, cwd=source, env=env)
        cases.append((binary, target, variant))
    return cases


def check_types(query):
    rows = query("type", "f.address AS addr, f.kind AS kind", "f.name = 'main.Event'")
    assert len(rows) == 1 and rows[0]["kind"] == "struct", rows
    owner = rows[0]["addr"]
    assert int(owner, 16) > 0, owner
    fields = query("field", "f.owner.key.address AS addr, f.name AS name, f.type AS ty, f.tag AS tag",
                   "f.owner.key.name = 'main.Event'")
    assert fields == [dict(addr=owner, name="Tag", ty="string", tag='json:"tag"')], fields
    links = query("implementation", "f.itab AS itab",
                  "f.interface.key.name = 'main.Sink' AND f.concrete.key.name = 'main.Event'")
    assert len(links) == 1 and int(links[0]["itab"], 16) > 0, links


def check(cli, version, case):
    binary, (_, arch, fmt), variant = case
    folder = binary.parent

    def run(*args):
        p = subprocess.run([cli, *args], cwd=folder, env={"PATH": "", "HOME": str(folder)},
                           capture_output=True, text=True)
        if p.returncode:
            raise AssertionError(f"{folder.name} {args} exited {p.returncode}: {p.stderr}")
        return p.stdout

    graph = "orders.graphite"
    # Let the CLI inspect the binary on every platform, and cover both language spellings.
    selectors = {"elf": ["--lang=go"], "macho": ["--lang", "golang"]}
    language = selectors.get(fmt, []) if variant == "stripped" else []
    run("build", *language, binary.name, "-o", "orders")
    assert (folder / f"{graph}.sha256").is_file()
    run("verify", graph)

    def query(family, projection, predicate=None):
        cypher = f"UNWIND facts('go','{family}',1) AS g UNWIND g.records AS f "
        if predicate:
            cypher += f"WITH f WHERE {predicate} "
        return json.loads(run("query", "-f", "json", graph, cypher + "RETURN " + projection))["rows"]

    image = query("binary", "f.sha256 AS sha, f.format AS fmt, f.arch AS arch, "
                  "f.go_version AS toolchain, f.path AS path")
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    assert image == [dict(sha=digest, fmt=fmt, arch=arch, toolchain=version, path=MODULE)], image
    modules = query("module", "f.path AS path, f.main AS root")
    assert modules == [dict(path=MODULE, root=True)], modules

    symbols = query("function", "f.entry AS entry, f.end AS stop, f.symbol AS symbol",
                    "f.symbol IN ['main.main', 'main.record', 'main.next', 'main.neverLinked']")
    functions = {row["symbol"]: row for row in symbols}
    assert len(symbols) == 2 and set(functions) == {"main.main", "main.record"}, symbols
    assert query("function", "f.package AS pkg", "f.symbol = 'main.main'") == [dict(pkg="main")]
    launches = query("call-site", "f.runtime_operation AS op",
                     "f.caller.key.symbol = 'main.main' AND f.callee.key.symbol = 'runtime.newproc'")
    assert launches == [dict(op="goroutine-start")], launches
    for family in ("call-site", "branch"):
        assert not query(family, "f.pc AS pc", "f.caller.key.symbol = 'go:buildid'")
    caller, callee = functions["main.main"], functions["main.record"]
    calls = query("call-site", "f.pc AS pc, f.kind AS kind, f.caller.key.entry AS caller, "
                  "f.callee.key.entry AS callee, f.target_pc AS target, f.file AS file, f.line AS line",
                  "f.caller.key.symbol = 'main.main' AND f.callee.key.symbol = 'main.record'")
    assert len(calls) == 1, calls
    call = calls[0]
    assert call["kind"] == "direct" and call["caller"] == caller["entry"], call
    assert call["callee"] == call["target"] == callee["entry"], call
    assert int(caller["entry"], 16) <= int(call["pc"], 16) < int(caller["stop"], 16), call
    assert call["file"].replace("\\", "/").endswith("/main.go") and call["line"] == CALL_LINE, call

    # An interface table establishes conformance, not which implementation ran.
    dynamic = query("call-site", "f.kind AS kind, keys(f) AS fields, f.line AS line",
                    "f.caller.key.symbol = 'main.deliver' AND f.kind = 'indirect'")
    assert len(dynamic) == 1 and dynamic[0]["kind"] == "indirect", dynamic
    assert not {"callee", "target_pc"}.intersection(dynamic[0]["fields"]), dynamic
    assert "s.Message()" in SOURCE.splitlines()[dynamic[0]["line"] - 1], dynamic

    registers = query("call-register", "f.slot AS slot, f.integer AS number, f.utf8_candidate AS text",
                      f"f.site.key.pc = '{call['pc']}'")
    slots = {row["slot"]: row for row in registers}
    assert slots[0]["text"] == "invoice/ready", registers
    assert slots[1]["number"] == len("invoice/ready") and slots[2]["number"] == 731, registers
    if version.startswith(("go1.22.", "go1.23.", "go1.24.", "go1.25.", "go1.26.")):
        check_types(query)
    print(f"PASS {folder.name} ({version})", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("graphite", type=Path)
    cli = parser.parse_args().graphite.resolve(strict=True)
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        with TemporaryDirectory(dir=root) as source, ThreadPoolExecutor(max_workers=2) as pool:
            source = Path(source)
            (source / "go.mod").write_text(f"module {MODULE}\n\ngo 1.22\n", encoding="utf-8")
            (source / "main.go").write_text(SOURCE, encoding="utf-8")
            version = subprocess.check_output(["go", "env", "GOVERSION"], text=True, cwd=source,
                                              env=dict(os.environ, GOTOOLCHAIN="local", GOWORK="off")).strip()
            jobs = [pool.submit(compile_pair, source, root, target) for target in TARGETS]
            cases = [case for job in jobs for case in job.result()]
        # Nothing from the source tree or the toolchain is available on the CLI's PATH.
        with ThreadPoolExecutor(max_workers=2) as pool:
            checks = [pool.submit(check, cli, version, case) for case in cases]
            for job in checks:
                job.result()


if __name__ == "__main__":
    main()
