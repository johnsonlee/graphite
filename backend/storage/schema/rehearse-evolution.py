#!/usr/bin/env python3
"""A schema evolution, rehearsed for real: one field added, compiled, and round-tripped.

    rehearse-evolution.py [--jvm] [--gradle-offline] [--keep]

`test_generate.py` shows that one schema line reaches the text of every generated codec.
This runs it. In a copy of the Rust workspace it

1. adds one optional name field to Parameter in `schema/legacy-nodes.json` and
   allocates its optional string-ID field in the separate versioned IR binding;
2. runs the generator;
3. gives the field to `NodeKind::Parameter`; the importer model, reader, writer and
   string collection must all follow from the catalogue without hand edits;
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

The copy lives under the workspace's `target/` so its builds are reused between runs;
`--keep` leaves the sources in place for inspection.
Use `--gradle-offline` with `--jvm` after a normal JVM build has resolved dependencies
into the same Gradle user home.
"""
import os
import json
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))
WORK = os.path.join(ROOT, "target", "schema-rehearsal")
MEMBERS = ["Cargo.toml", "Cargo.lock", "backend", "cli", "benchmark", "tck", "schema", "frontend/native", "ir", "frontend/jvm"]
JVM_MEMBERS = ["settings.gradle.kts", "build.gradle.kts", "gradle.properties", "gradlew", "gradle", "detekt.yml"]

EDITS = [
    # The models: what a developer writes by hand after the catalogue field.
    ("backend/storage/src/node.rs",
     "    Parameter {\n        index: i32,\n        param_type: StrId,\n        method: MethodDesc,\n    },",
     "    Parameter {\n        index: i32,\n        param_type: StrId,\n        method: MethodDesc,\n"
     "        name: Option<StrId>,\n    },"),

]

JVM_EDITS = [
    ("frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/core/Node.kt",
     "    val index: Int,\n    val type: TypeDescriptor,\n    val method: MethodDescriptor\n) : ValueNode",
     "    val index: Int,\n    val type: TypeDescriptor,\n    val method: MethodDescriptor,\n"
     "    val name: String? = null\n) : ValueNode"),
]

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
    assert_eq!(loaded.node_version(), graphite_storage::io::CURRENT_FORMAT_VERSION);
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
    assert_eq!(loaded.node_version(), graphite_storage::io::CURRENT_FORMAT_VERSION);
    assert_eq!(parameter(&loaded, 1), (0, Some("orderIdentifier".to_string())));
    assert_eq!(parameter(&loaded, 2), (1, None));
    assert!(matches!(loaded.node(3).unwrap().kind, NodeKind::Return { actual_type: None, .. }));
    println!("read the graph the evolved JVM writer saved");
}
'''

JVM_MAIN = "frontend/jvm/query/src/main/kotlin/io/johnsonlee/graphite/cli/EvolutionRehearsal.kt"
JVM_DONE = "evolution-rehearsal-jvm: spilled, saved, read back, and the Rust import read"
JVM_TEST = r'''// Written by backend/storage/schema/rehearse-evolution.py: the evolved record on the JVM.
package io.johnsonlee.graphite.cli

import io.johnsonlee.graphite.core.LegacyStorageFormat
import io.johnsonlee.graphite.core.MethodDescriptor
import io.johnsonlee.graphite.core.NodeId
import io.johnsonlee.graphite.core.ParameterNode
import io.johnsonlee.graphite.core.ReturnNode
import io.johnsonlee.graphite.core.TypeDescriptor
import io.johnsonlee.graphite.graph.Graph
import io.johnsonlee.graphite.graph.MmapGraphBuilder
import io.johnsonlee.graphite.webgraph.GraphStore
import java.io.DataInputStream
import java.nio.file.Files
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
    for (path in listOf(imported, saved)) {
        DataInputStream(Files.newInputStream(path.resolve("graph.nodedata"))).use {
            check(it.readInt() == (0x47524e00 or LegacyStorageFormat.CURRENT_VERSION))
        }
    }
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


def cargo(source, env, name, said=""):
    out = run(["cargo", "test", "--locked", "-p", "graphite-storage", "--test", "evolution_rehearsal", "--", "--exact",
               "--nocapture", name], cwd=source, env=env)
    if "test result: ok. 1 passed" not in out or said not in out:
        sys.exit(f"rehearse-evolution: {name} did not pass\n{out[-4000:]}")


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
    gradle_offline = "--gradle-offline" in sys.argv[1:]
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
    # The same catalogue drives generated InputNode, collection, spill and record codecs.
    # Only the explicit Rust/Kotlin domain models require a corresponding manual field.
    catalogue_path = os.path.join(source, "schema/legacy-nodes.json")
    with open(catalogue_path, encoding="utf-8") as f:
        catalogue = json.load(f)
    parameter, = [node for node in catalogue if node["tag"] == 10]
    if any(field["name"] == "name" for field in parameter["fields"]):
        sys.exit("rehearse-evolution: Parameter already has the rehearsal field")
    parameter["fields"].append({"name": "name", "wire": "optional-string",
                                "role": {"name": "name", "as": "optional-text"}})
    with open(catalogue_path, "w", encoding="utf-8") as f:
        json.dump(catalogue, f, indent=2)
        f.write("\n")
    # Transport field numbers are a separate versioned binding, not inferred from
    # storage position. Evolve it too; strict role validation remains enabled.
    ir_path = os.path.join(source, "schema/legacy-ir-bindings.json")
    with open(ir_path, encoding="utf-8") as f:
        ir = json.load(f)
    fields = ir["nodes"][parameter["name"]]["fields"]
    if "name" in fields or any(field["field"] == 4 for field in fields.values()):
        sys.exit("rehearse-evolution: Parameter IR field 4 is already allocated")
    fields["name"] = {"field": 4, "wire": "uint32", "read": "string", "presence": "optional"}
    with open(ir_path, "w", encoding="utf-8") as f:
        json.dump(ir, f, indent=2)
        f.write("\n")
    # A changed physical record layout must not be published under the old header.
    # This mutation belongs only to the isolated rehearsal, not the production schema.
    format_path = os.path.join(source, "schema/legacy-storage-format.json")
    with open(format_path, encoding="utf-8") as f:
        storage_format = json.load(f)
    storage_format["currentVersion"] += 1
    with open(format_path, "w", encoding="utf-8") as f:
        json.dump(storage_format, f, indent=2)
        f.write("\n")
    edit(source, EDITS + (JVM_EDITS if jvm else []))
    run([sys.executable, os.path.join(source, "schema/generate_legacy_nodes.py")])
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
        gradle = [os.path.join(source, "gradlew"), ":query:shadowJar", "--no-daemon", "-q"]
        if gradle_offline:
            gradle.append("--offline")
        run(gradle, cwd=source)
        jar = os.path.join(source, "frontend/jvm/query/build/libs/graphite.jar")
        out = run(["java", "-Xmx1g", "-cp", jar, "io.johnsonlee.graphite.cli.EvolutionRehearsalKt", imported, saved])
        if JVM_DONE not in out:
            sys.exit(f"rehearse-evolution: the evolved JVM codecs did not round-trip\n{out[-4000:]}")
        cargo(source, dict(env, GRAPHITE_EVOLVED_JVM_GRAPH=saved), SAVED_BY_JVM,
              said="read the graph the evolved JVM writer saved")
    if not keep:
        clear_sources(source)
        shutil.rmtree(graphs, ignore_errors=True)
    print("rehearse-evolution: one catalogue field with its IR binding and one Rust model field; the evolved record is imported, stored and "
          "read back" + ("; one Kotlin model field: the evolved JVM codecs compile, spill, save and read it, and each "
                         "language reads the graph the other wrote" if jvm else ""))


if __name__ == "__main__":
    sys.path.insert(0, HERE)
    main()
