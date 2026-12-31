#!/usr/bin/env python3
"""A schema evolution, rehearsed for real: one field added, compiled, and round-tripped.

    rehearse-evolution.py [--jvm] [--keep] [--old-reader=<graphite binary>]...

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

`--jvm` carries the same field through the other language and across the boundary, which the
Rust steps cannot show (review of #229: "evolved Kotlin is not compiled by this rehearsal"):

5. gives the field to the one Kotlin model, `ParameterNode`, and touches nothing else: the
   generated `graph.nodedata` writer, reader and string collection and the generated build
   spill then compile against it, in a build of every JVM module (`:query:shadowJar`);
6. runs the evolved jar: the nodes go through the build spill, are saved by `GraphStore`
   and read back eagerly and mapped, and the graph the evolved Rust importer wrote in step 4
   is read by the evolved JVM reader in both modes;
7. reads the graph the evolved JVM writer saved with the evolved Rust reader.

Then the version boundary a later kind would rely on. No kind is added: an existing one is
moved to a format later than any this tree knows, which proves the boundary and nothing
about a new kind's meaning. (The class literal's real format, 4, is the tree's own: that
released readers refuse it is checked against real released binaries, not here.)

8. moves the class literal's kind from format 4 to format 5, one `format` line, and
   regenerates; the evolved importer writes a graph without a class literal as format 3,
   byte for byte the header it had, and a graph with one as format 5, and reads both;
9. for each `--old-reader`, a `graphite` binary that predates format 5 (the tree's own
   build, a released one, a baseline revision's): it answers the first graph and refuses
   the second by the file and the version, where skipping the records it cannot decode
   would have answered "no rows".

The copy lives under the workspace's `target/` so its builds are reused between runs;
`--keep` leaves the sources in place for inspection.
"""
import json
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))
WORK = os.path.join(ROOT, "target", "schema-rehearsal")
MEMBERS = ["Cargo.toml", "Cargo.lock", "backend", "frontend/native", "cli", "benchmark", "tck"]
JVM_MEMBERS = ["settings.gradle.kts", "build.gradle.kts", "gradle.properties", "gradlew", "gradle", "detekt.yml",
               "frontend/jvm", "ir"]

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

JVM_EDITS = [
    ("frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/core/Node.kt",
     "    val index: Int,\n    val type: TypeDescriptor,\n    val method: MethodDescriptor\n) : ValueNode",
     "    val index: Int,\n    val type: TypeDescriptor,\n    val method: MethodDescriptor,\n"
     "    val name: String? = null\n) : ValueNode"),
    # The Graph IR: the generated importer reads every field of the schema from its message, so the field is one
    # line of the proto; without it the importer does not compile.
    ("ir/graphite_ir.proto",
     "message Parameter {\n  uint32 index = 1;\n  TypeRef type = 2;\n  MethodRef method = 3;\n}",
     "message Parameter {\n  uint32 index = 1;\n  TypeRef type = 2;\n  MethodRef method = 3;\n"
     "  optional uint32 name = 4;\n}"),
]

# The second rehearsal: the version boundary a kind added after today would rely on. The class literal already has
# a node format of its own (4); here it is moved to a later one (5) by its `format` line, and nothing else is
# edited. That exercises the writer's choice of format and the readers' refusal for a format later than any this
# tree knows, so the tree's own build is an older reader of it; it does not add a kind, and proves nothing about one.
FORMAT_EDIT = ("backend/storage/schema/node-records.txt", "format 4 16-16\n", "format 5 16-16\n")
REHEARSED_FORMAT = 5
KNOWN_KINDS_QUERY = "MATCH (n) RETURN labels(n)[0] AS kind, n.value AS value ORDER BY kind"
KNOWN_KINDS_ANSWER = {
    "columns": ["kind", "value"],
    "rows": [{"kind": "IntConstant", "value": 7}, {"kind": "StringConstant", "value": "seven"}],
    "rowCount": 2,
}
NEWER_KIND_QUERY = "MATCH (c:ClassConstant) RETURN c.value AS value"

IMPORTED = "a_field_added_to_the_schema_is_imported_stored_and_read_back"
SAVED_BY_JVM = "the_graph_the_evolved_jvm_writer_saved_is_read_by_the_evolved_rust_reader"

TEST = r'''//! Written by backend/storage/schema/rehearse-evolution.py: the evolved record, end to end.
use graphite_storage::{Graph, NodeKind};
use serde_json::json;

fn parameter(loaded: &Graph, id: u32) -> (i32, Option<String>) {
    match loaded.node(id).unwrap().kind {
        NodeKind::Parameter { name, index, .. } => (index, name.map(|n| loaded.str(n).to_string())),
        other => panic!("parameter expected, found {other:?}"),
    }
}

#[test]
fn a_field_added_to_the_schema_is_imported_stored_and_read_back() {
    // With GRAPHITE_EVOLVED_IMPORT the import is left there, for the evolved JVM reader to open.
    let kept = std::env::var_os("GRAPHITE_EVOLVED_IMPORT").map(std::path::PathBuf::from);
    let dir = kept
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("graphite-evolution-{}", std::process::id())));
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
    assert_eq!(parameter(&loaded, 0), (0, Some("orderIdentifier".to_string())));
    assert_eq!(parameter(&loaded, 1), (1, None));
    // The record after the evolved one still decodes: the new field has its place in the layout.
    assert!(matches!(loaded.node(2).unwrap().kind, NodeKind::Return { actual_type: None, .. }));
    if kept.is_none() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn the_graph_the_evolved_jvm_writer_saved_is_read_by_the_evolved_rust_reader() {
    let Some(dir) = std::env::var_os("GRAPHITE_EVOLVED_JVM_GRAPH") else {
        return; // The Rust-only rehearsal runs the other test by name and never this one.
    };
    let loaded = Graph::load(std::path::Path::new(&dir)).unwrap();
    assert_eq!(parameter(&loaded, 1), (0, Some("orderIdentifier".to_string())));
    assert_eq!(parameter(&loaded, 2), (1, None));
    assert!(matches!(loaded.node(3).unwrap().kind, NodeKind::Return { actual_type: None, .. }));
    println!("read the graph the evolved JVM writer saved");
}
'''

FORMAT_TEST = r'''//! Written by backend/storage/schema/rehearse-evolution.py: a kind on a node format of its own.
use graphite_storage::node::TAG_CLASS_CONSTANT;
use graphite_storage::Graph;
use serde_json::json;

fn import(name: &str, nodes: serde_json::Value) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(std::env::var_os("GRAPHITE_FORMAT_GRAPHS").unwrap()).join(name);
    let graph = json!({"version": 1, "methods": [], "edges": [], "nodes": nodes});
    graphite_storage::interchange::import_json(graph.to_string().as_bytes(), &dir).unwrap();
    dir
}

#[test]
fn a_graph_is_written_as_the_newest_format_among_the_kinds_it_holds() {
    let known = import("known-kinds", json!([
        {"id": 0, "kind": "IntConstant", "value": 7},
        {"id": 1, "kind": "StringConstant", "value": "seven"},
    ]));
    let newer = import("newer-kind", json!([
        {"id": 0, "kind": "IntConstant", "value": 7},
        {"id": 1, "kind": "ClassConstant", "value": "Lsample/Owner;"},
    ]));
    // The writer that knows the later kind writes a graph without one exactly as before.
    assert_eq!(std::fs::read(known.join("graph.nodedata")).unwrap()[3], 3);
    assert_eq!(std::fs::read(newer.join("graph.nodedata")).unwrap()[3], 5);
    // And reads both itself.
    assert_eq!(Graph::load(&known).unwrap().node_count(), 2);
    assert_eq!(Graph::load(&newer).unwrap().ids_by_tag(TAG_CLASS_CONSTANT), &[1]);
}
'''

JVM_MAIN = "frontend/jvm/query/src/main/kotlin/io/johnsonlee/graphite/cli/EvolutionRehearsal.kt"
JVM_DONE = "evolution-rehearsal-jvm: spilled, saved, read back, and the Rust import read"
JVM_TEST = r'''// Written by backend/storage/schema/rehearse-evolution.py: the evolved record on the JVM.
package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MmapGraphBuilder
import io.johnsonlee.graphite.webgraph.GraphStore
import java.nio.file.Path

private val EXPECTED = listOf(0 to "orderIdentifier", 1 to null)

private fun names(graph: Graph, first: Int): List<Pair<Int, String?>> =
    listOf(first, first + 1).map { id -> (graph.node(NodeId(id)) as ParameterNode).let { it.index to it.name } }

private fun held(what: String, graph: Graph, first: Int) {
    check(names(graph, first) == EXPECTED) { "$what: ${names(graph, first)}" }
    // The record after the evolved one still decodes: the new field has its place in the layout.
    check((graph.node(NodeId(first + 2)) as ReturnNode).actualType == null) { "$what: the return node" }
    (graph as? AutoCloseable)?.close()
}

fun main(args: Array<String>) {
    val (imported, saved) = args.map(Path::of)
    val int = TypeDescriptor("int")
    val method = MethodDescriptor(TypeDescriptor("app.Orders"), "find", listOf(int, int), TypeDescriptor("void"))
    // "orderIdentifier" is in no other record: only the new field can put it in the string table.
    val builder = MmapGraphBuilder()
    builder.addNode(ParameterNode(NodeId(1), 0, int, method, "orderIdentifier"))
    builder.addNode(ParameterNode(NodeId(2), 1, int, method))
    builder.addNode(ReturnNode(NodeId(3), method))
    val spilled = builder.build()
    check(names(spilled, 1) == EXPECTED) { "the build spill: ${names(spilled, 1)}" }
    GraphStore.save(spilled, saved)
    (spilled as? AutoCloseable)?.close()
    held("saved by the JVM, read eagerly", GraphStore.load(saved, GraphStore.LoadMode.EAGER), 1)
    held("saved by the JVM, read mapped", GraphStore.load(saved, GraphStore.LoadMode.MAPPED), 1)
    held("imported by Rust, read eagerly by the JVM", GraphStore.load(imported, GraphStore.LoadMode.EAGER), 0)
    held("imported by Rust, read mapped by the JVM", GraphStore.load(imported, GraphStore.LoadMode.MAPPED), 0)
    println("JVM_DONE")
}
'''.replace("JVM_DONE", JVM_DONE)


def run(argv, **kwargs):
    done = subprocess.run(argv, capture_output=True, text=True, **kwargs)
    if done.returncode != 0:
        sys.exit(f"rehearse-evolution: {' '.join(argv)} failed ({done.returncode})\n{(done.stdout + done.stderr)[-4000:]}")
    return done.stdout


def cargo(source, env, name, said="", test="evolution_rehearsal"):
    out = run(["cargo", "test", "--locked", "-p", "graphite-storage", "--test", test, "--", "--exact",
               "--nocapture", name], cwd=source, env=env)
    if "test result: ok. 1 passed" not in out or said not in out:
        sys.exit(f"rehearse-evolution: {name} did not pass\n{out[-4000:]}")


def rehearse_format(source, env, graphs, readers):
    """An existing kind promoted to a node format of its own: the evolved writer names the format only for a graph
    that holds the kind, and each of `readers` (a `graphite` binary that predates the format) answers the graph
    without it, row for row, and refuses the graph with it. A refusal is an error exit that names the file and the
    version; an answer of no rows would be the defect this guards against."""
    os.makedirs(graphs)
    edit(source, [FORMAT_EDIT])
    run([sys.executable, os.path.join(source, "backend/storage/schema/generate.py")])
    with open(os.path.join(source, "backend/storage/tests/format_rehearsal.rs"), "w", encoding="utf-8") as f:
        f.write(FORMAT_TEST)
    cargo(source, dict(env, GRAPHITE_FORMAT_GRAPHS=graphs), "a_graph_is_written_as_the_newest_format_among_the_kinds_it_holds",
          test="format_rehearsal")
    known, newer = os.path.join(graphs, "known-kinds"), os.path.join(graphs, "newer-kind")
    for reader in readers:
        answered = subprocess.run(
            [reader, "query", "--format", "json", known, KNOWN_KINDS_QUERY], capture_output=True, text=True)
        try:
            answer = json.loads(answered.stdout)
        except ValueError:
            answer = None
        if answered.returncode != 0 or answer != KNOWN_KINDS_ANSWER:
            sys.exit(f"rehearse-evolution: {reader} did not answer a graph of the kinds it knows, written by the evolved "
                     f"writer ({answered.returncode})\n{answered.stdout}{answered.stderr}")
        refused = subprocess.run(
            [reader, "query", "--format", "json", newer, NEWER_KIND_QUERY], capture_output=True, text=True)
        said = refused.stdout + refused.stderr
        if refused.returncode == 0 or "graph.nodedata" not in said or f"version {REHEARSED_FORMAT}" not in said:
            sys.exit(f"rehearse-evolution: {reader} did not refuse a graph that holds a kind of a format it does not know "
                     f"({refused.returncode})\n{said}")
        print(f"rehearse-evolution: {reader} answered the graph of known kinds exactly and refused the newer one: "
              f"{said.strip().splitlines()[-1]}")


def edit(source, edits):
    for path, old, new in edits:
        target = os.path.join(source, path)
        with open(target, encoding="utf-8") as f:
            text = f.read()
        if text.count(old) != 1:
            sys.exit(f"rehearse-evolution: {path} no longer holds the text this rehearsal edits:\n{old}")
        with open(target, "w", encoding="utf-8") as f:
            f.write(text.replace(old, new))


def clear_sources(source):
    """Removes the copied sources and keeps what a build left (Gradle's `build` and `.gradle`), so an unchanged
    module is up to date in the next rehearsal."""
    for directory, names, files in os.walk(source, topdown=True):
        names[:] = [name for name in names if name not in ("build", ".gradle")]
        for name in files:
            os.remove(os.path.join(directory, name))
    for directory, names, files in os.walk(source, topdown=False):
        if directory != source and not os.listdir(directory):
            os.rmdir(directory)


def main():
    keep, jvm = "--keep" in sys.argv[1:], "--jvm" in sys.argv[1:]
    readers = [os.path.abspath(arg.split("=", 1)[1]) for arg in sys.argv[1:] if arg.startswith("--old-reader=")]
    for reader in readers:
        if not os.path.isfile(reader):
            sys.exit(f"rehearse-evolution: no reader at {reader}")
    members = MEMBERS + (JVM_MEMBERS if jvm else [])
    listed = run(["git", "ls-files", "-co", "--exclude-standard", "-z", "--"] + members, cwd=ROOT).split("\0")
    source = os.path.join(WORK, "workspace")
    if os.path.isdir(source):
        clear_sources(source)
    for path in filter(None, listed):
        if os.path.isfile(os.path.join(ROOT, path)):
            target = os.path.join(source, path)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            shutil.copy(os.path.join(ROOT, path), target)  # with the mode: gradlew is run from the copy
    # The generator writes the Kotlin codecs too; without --jvm they are not compiled.
    generate = __import__("importlib").import_module("generate")
    for generated in (generate.WEBGRAPH, generate.SPILL, generate.KOTLIN_PROJECTION, generate.KOTLIN_IR):
        os.makedirs(os.path.dirname(os.path.join(source, generated)), exist_ok=True)
    edit(source, EDITS + (JVM_EDITS if jvm else []))
    run([sys.executable, os.path.join(source, "backend/storage/schema/generate.py")])
    tests = os.path.join(source, "backend/storage/tests")
    os.makedirs(tests, exist_ok=True)
    with open(os.path.join(tests, "evolution_rehearsal.rs"), "w", encoding="utf-8") as f:
        f.write(TEST)
    graphs = os.path.join(WORK, "graphs")
    shutil.rmtree(graphs, ignore_errors=True)
    os.makedirs(graphs)
    imported, saved = os.path.join(graphs, "imported-by-rust"), os.path.join(graphs, "saved-by-jvm")
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(WORK, "target"))
    env.pop("GRAPHITE_EVOLVED_JVM_GRAPH", None)
    if jvm:
        env["GRAPHITE_EVOLVED_IMPORT"] = imported
    cargo(source, env, IMPORTED)
    if jvm:
        with open(os.path.join(source, JVM_MAIN), "w", encoding="utf-8") as f:
            f.write(JVM_TEST)
        run([os.path.join(source, "gradlew"), ":query:shadowJar", "--no-daemon", "-q"], cwd=source)
        jar = os.path.join(source, "frontend/jvm/query/build/libs/graphite.jar")
        out = run(["java", "-Xmx1g", "-cp", jar, "io.johnsonlee.graphite.cli.EvolutionRehearsalKt", imported, saved])
        if JVM_DONE not in out:
            sys.exit(f"rehearse-evolution: the evolved JVM codecs did not round-trip\n{out[-4000:]}")
        cargo(source, dict(env, GRAPHITE_EVOLVED_JVM_GRAPH=saved), SAVED_BY_JVM,
              said="read the graph the evolved JVM writer saved")
    rehearse_format(source, env, os.path.join(graphs, "formats"), readers)
    if not keep:
        clear_sources(source)
        shutil.rmtree(graphs, ignore_errors=True)
    print("rehearse-evolution: one schema line and two Rust model fields; the evolved record is imported, stored and "
          "read back" + ("; one Kotlin model field: the evolved JVM codecs compile, spill, save and read it, and each "
                         "language reads the graph the other wrote" if jvm else "")
          + "; a kind on a node format of its own is written as that format only where a graph holds it"
          + (f", and {len(readers)} older reader(s) answered the one graph and refused the other" if readers else ""))


if __name__ == "__main__":
    sys.path.insert(0, HERE)
    main()
