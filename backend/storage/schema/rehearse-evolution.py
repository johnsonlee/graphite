#!/usr/bin/env python3
"""A schema evolution, rehearsed for real: one field added, compiled, and round-tripped.

    rehearse-evolution.py [--keep]

`test_generate.py` shows that one schema line reaches the text of every generated codec.
This runs it. In a copy of the Rust workspace it

1. adds an optional name to a parameter, one schema line
   (`kind 10 Parameter ... method:method name:sid?`);
2. runs the generator;
3. gives the field to the two Rust models the compiler then names, `NodeKind::Parameter`
   and the importer's `InputNode::Parameter`, and touches nothing else: no reader, no
   writer, no string collection;
4. compiles `graphite-storage` and runs a test that imports a graph whose parameter carries
   a name no other record holds, loads it, and reads the name back (and an absent one).

Step 4 is the regression for a gap the review of #229 reproduced: the importer's string
collection was written by hand, so the generated writer looked the new string up in a
dictionary that never held it and the import panicked. A codec the generator does not
write, or a string it does not collect, fails here at compile time or at run time.

The copy lives under the workspace's `target/` so its build is reused between runs; `--keep`
leaves it in place for inspection.
"""
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))
WORK = os.path.join(ROOT, "target", "schema-rehearsal")
MEMBERS = ["Cargo.toml", "Cargo.lock", "backend", "cli", "benchmark", "tck"]

EDITS = [
    ("backend/storage/schema/node-records.txt",
     "kind 10 Parameter index:i32 type:type method:method",
     "kind 10 Parameter index:i32 type:type method:method name:sid?"),
    # The models: what a developer writes by hand after the schema line.
    ("backend/storage/src/node.rs",
     "    Parameter {\n        index: i32,\n        param_type: StrId,\n        method: MethodDesc,\n    },",
     "    Parameter {\n        index: i32,\n        param_type: StrId,\n        method: MethodDesc,\n"
     "        name: Option<StrId>,\n    },"),
    ("backend/storage/src/interchange.rs",
     "    Parameter {\n        index: i32,\n        param_type: String,\n        method: Method,\n    },",
     "    Parameter {\n        index: i32,\n        param_type: String,\n        method: Method,\n"
     "        #[serde(default)]\n        name: Option<String>,\n    },"),
]

TEST = r'''//! Written by backend/storage/schema/rehearse-evolution.py: the evolved record, end to end.
use graphite_storage::{Graph, NodeKind};
use serde_json::json;

#[test]
fn a_field_added_to_the_schema_is_imported_stored_and_read_back() {
    let dir = std::env::temp_dir().join(format!("graphite-evolution-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let method = json!({"declaringClass": "app.Orders", "name": "find", "parameterTypes": ["int", "int"], "returnType": "void"});
    // "orderIdentifier" is in no other record: only the new field can put it in the string table.
    let graph = json!({"version": 1, "methods": [method], "edges": [], "nodes": [
        {"id": 0, "kind": "Parameter", "index": 0, "paramType": "int", "method": method, "name": "orderIdentifier"},
        {"id": 1, "kind": "Parameter", "index": 1, "paramType": "int", "method": method},
        {"id": 2, "kind": "Return", "method": method},
    ]});
    graphite_storage::interchange::import_json(graph.to_string().as_bytes(), &dir).unwrap();
    let loaded = Graph::load(&dir).unwrap();
    let name_of = |id| match loaded.node(id).unwrap().kind {
        NodeKind::Parameter { name, index, .. } => (index, name.map(|n| loaded.str(n).to_string())),
        other => panic!("parameter expected, found {other:?}"),
    };
    assert_eq!(name_of(0), (0, Some("orderIdentifier".to_string())));
    assert_eq!(name_of(1), (1, None));
    // The record after the evolved one still decodes: the new field has its place in the layout.
    assert!(matches!(loaded.node(2).unwrap().kind, NodeKind::Return { actual_type: None, .. }));
    std::fs::remove_dir_all(&dir).unwrap();
}
'''


def run(argv, **kwargs):
    done = subprocess.run(argv, capture_output=True, text=True, **kwargs)
    if done.returncode != 0:
        sys.exit(f"rehearse-evolution: {' '.join(argv)} failed ({done.returncode})\n{(done.stdout + done.stderr)[-4000:]}")
    return done.stdout


def main():
    keep = "--keep" in sys.argv[1:]
    listed = run(["git", "ls-files", "-co", "--exclude-standard", "-z", "--"] + MEMBERS, cwd=ROOT).split("\0")
    source = os.path.join(WORK, "workspace")
    shutil.rmtree(source, ignore_errors=True)
    for path in filter(None, listed):
        if os.path.isfile(os.path.join(ROOT, path)):
            target = os.path.join(source, path)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            shutil.copyfile(os.path.join(ROOT, path), target)
    # The generator writes the Kotlin codecs too; they are not compiled here.
    for generated in (__import__("importlib").import_module("generate").WEBGRAPH,
                      __import__("importlib").import_module("generate").SPILL):
        os.makedirs(os.path.dirname(os.path.join(source, generated)), exist_ok=True)
    for path, old, new in EDITS:
        target = os.path.join(source, path)
        text = open(target, encoding="utf-8").read()
        if text.count(old) != 1:
            sys.exit(f"rehearse-evolution: {path} no longer holds the text this rehearsal edits:\n{old}")
        with open(target, "w", encoding="utf-8") as f:
            f.write(text.replace(old, new))
    run([sys.executable, os.path.join(source, "backend/storage/schema/generate.py")])
    tests = os.path.join(source, "backend/storage/tests")
    os.makedirs(tests, exist_ok=True)
    with open(os.path.join(tests, "evolution_rehearsal.rs"), "w", encoding="utf-8") as f:
        f.write(TEST)
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(WORK, "target"))
    out = run(["cargo", "test", "--locked", "-p", "graphite-storage", "--test", "evolution_rehearsal"], cwd=source, env=env)
    if "test result: ok. 1 passed" not in out:
        sys.exit(f"rehearse-evolution: the evolved record did not round-trip\n{out[-4000:]}")
    if not keep:
        shutil.rmtree(source, ignore_errors=True)
    print("rehearse-evolution: one schema line and two model fields; the evolved record is imported, stored and read back")


if __name__ == "__main__":
    sys.path.insert(0, HERE)
    main()
