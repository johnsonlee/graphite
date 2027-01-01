#!/usr/bin/env python3
"""Generates every codec of the node record, in both languages, from its one definition.

    generate.py            write the generated files
    generate.py --check    fail when a generated file is not what this would write

Inputs, all in this directory:

    node-records.txt       the record: kinds, fields, encodings, node formats (the definition)
    field-ids.txt          permanent IDs for native fields and optional columns in all five families
    projection.txt         what a query sees of a record: labels, pattern names, properties
    graph-files.txt        the files every graph writer produces
    bindings.kotlin.txt    where the Kotlin model does not follow the schema's names
    bindings.rust.txt      where the Rust model does not follow the schema's names
    bindings.ir.txt        where the Graph IR's messages do not follow the schema's names
    edge-labels.txt        the edge label: the five families, their kinds, relationship type
                           names and the two bit layouts
    fact-definitions.txt   the fact definitions a reader derives from a graph's own metadata:
                           identity and roles

Outputs:

    backend/storage/src/field_ids.rs                   stable IDs and wire lookup for Rust
    frontend/jvm/webgraph/.../GraphFieldIds.kt          stable IDs and wire lookup for Kotlin
    backend/storage/src/facts_definitions_generated.rs  those definitions for the Rust reader
    frontend/jvm/ir/.../GeneratedFactDefinitions.kt     those definitions for the JVM reader
    backend/storage/src/edges_generated.rs              the edge kind tables of the Rust reader and
                                                        importer (the relationship type names go to
                                                        props_generated.rs)
    frontend/jvm/webgraph/.../GeneratedEdgeLabels.kt    the label constants of the JVM codec
    frontend/jvm/webgraph/.../GeneratedNodeRecords.kt   graph.nodedata: tag, strings, writer, reader;
                                                        the node formats, the classes by tag, the
                                                        required-file list
    frontend/jvm/core/.../GeneratedNodeSpill.kt         the build spill: writer, reader
    backend/storage/src/schema_generated.rs             tags, node formats, the reader, the
                                                        fixed-offset string fields, the required-file list
    backend/storage/src/interchange_generated.rs        the JSON importer's writer
    backend/cypher/src/engine/props_generated.rs        the Rust engine's projection: property reads,
                                                        property maps, labels, label lookup
    frontend/jvm/cypher/.../GeneratedNodeProjection.kt  the Kotlin engine's projection
    frontend/jvm/ir/.../GeneratedIrNodes.kt             the Graph IR importer's node mapping

A field added to a `kind` line reaches all of them at the next run. What stays written by
hand is each language's model (the Kotlin node classes, Rust's `NodeKind` and `InputNode`),
and the generated code names the field there, so a model that has not taken it does not
compile. A field whose model name is not the schema's is one line in a bindings file.

The generated text is plain code, shaped like the codecs it replaced: one function per kind,
the same reads and writes in the same order.
"""
import argparse
import collections
import os
import re
import sys

if __package__:
    from . import field_registry
else:
    import field_registry

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))

WEBGRAPH = "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/GeneratedNodeRecords.kt"
SPILL = "frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/graph/GeneratedNodeSpill.kt"
RUST = "backend/storage/src/schema_generated.rs"
RUST_FIELD_IDS = "backend/storage/src/field_ids.rs"
KOTLIN_FIELD_IDS = os.path.join(os.path.dirname(WEBGRAPH), "GraphFieldIds.kt")
RUST_INTERCHANGE = "backend/storage/src/interchange_generated.rs"
RUST_PROJECTION = "backend/cypher/src/engine/props_generated.rs"
KOTLIN_PROJECTION = "frontend/jvm/cypher/src/main/kotlin/io/johnsonlee/graphite/cypher/GeneratedNodeProjection.kt"
KOTLIN_IR = "frontend/jvm/ir/src/main/kotlin/io/johnsonlee/graphite/ir/GeneratedIrNodes.kt"
RUST_EDGES = "backend/storage/src/edges_generated.rs"
KOTLIN_EDGES = "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/GeneratedEdgeLabels.kt"
RUST_FACTS = "backend/storage/src/facts_definitions_generated.rs"
KOTLIN_FACTS = "frontend/jvm/ir/src/main/kotlin/io/johnsonlee/graphite/ir/GeneratedFactDefinitions.kt"

# Width in bytes of an encoding that always takes the same room; the others are absent.
FIXED_WIDTH = {"i32": 4, "i64": 8, "f32": 4, "f64": 8, "bool": 1, "sid": 4, "type": 4, "i32?": 4, "id?": 4, "i32?min": 4}
ENCODINGS = set(FIXED_WIDTH) | {"sid?", "type?", "ids", "method", "value", "values", "pairs"}
STRING_ID = {"sid", "type"}

KOTLIN_KEYWORDS = {
    "as", "break", "class", "continue", "do", "else", "false", "for", "fun", "if", "in", "interface", "is", "null",
    "object", "package", "return", "super", "this", "throw", "true", "try", "typealias", "typeof", "val", "var",
    "when", "while",
}
RUST_KEYWORDS = {
    "as", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl",
    "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where", "while",
}


class SchemaError(Exception):
    pass


class Field:
    def __init__(self, name, encoding, carried=False):
        self.name, self.encoding, self.carried = name, encoding, carried


class Kind:
    def __init__(self, tag, name):
        self.tag, self.name, self.model = tag, name, name
        self.fields = []  # the record's fields, then the carried ones
        self.format = None  # the node format that introduced the kind

    @property
    def record(self):
        return [f for f in self.fields if not f.carried]

    @property
    def constant(self):
        return upper_snake(self.model)


def upper_snake(name):
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", name).upper()


def camel(name):
    head, *rest = name.split("_")
    return head + "".join(part.capitalize() for part in rest)


def fields_of(words, where, carried=False):
    out = []
    for word in words:
        name, sep, encoding = word.partition(":")
        if not sep or not re.fullmatch(r"[a-z][a-z0-9_]*", name):
            raise SchemaError(f"{where}: `{word}` is not <name>:<encoding>")
        if encoding not in ENCODINGS:
            raise SchemaError(f"{where}: `{word}` has no known encoding ({', '.join(sorted(ENCODINGS))})")
        out.append(Field(name, encoding, carried))
    return out


def parse_schema(text):
    kinds = {}
    formats = []
    for number, line in enumerate(text.splitlines(), 1):
        words = line.split("#")[0].split()
        if not words or words[0] not in ("kind", "model", "carried", "format"):
            continue
        where = f"node-records.txt:{number}"
        if words[0] == "format":
            span = re.fullmatch(r"(\d+)-(\d+)", words[2]) if len(words) == 3 and words[1].isdigit() else None
            if span is None:
                raise SchemaError(f"{where}: expected `format <version> <first tag>-<last tag>`")
            formats.append((int(words[1]), int(span.group(1)), int(span.group(2)), where))
            continue
        if len(words) < 3 or not words[1].isdigit():
            raise SchemaError(f"{where}: expected `{words[0]} <tag> ...`")
        tag = int(words[1])
        if words[0] == "kind":
            if tag in kinds:
                raise SchemaError(f"{where}: tag {tag} is already {kinds[tag].name}")
            if not re.fullmatch(r"[A-Z][A-Za-z0-9]*", words[2]):
                raise SchemaError(f"{where}: `{words[2]}` is not a kind name")
            kinds[tag] = Kind(tag, words[2])
            kinds[tag].fields = fields_of(words[3:], where)
        elif tag not in kinds:
            raise SchemaError(f"{where}: no kind {tag} above this line")
        elif words[0] == "model":
            kinds[tag].model = words[2]
        else:
            kinds[tag].fields += fields_of(words[2:], where, carried=True)
    if sorted(kinds) != list(range(len(kinds))):
        raise SchemaError(f"node-records.txt: tags are not 0..{len(kinds) - 1}: {sorted(kinds)}")
    for kind in kinds.values():
        names = [f.name for f in kind.fields]
        for name in names:
            if names.count(name) > 1:
                raise SchemaError(f"node-records.txt: {kind.name} names `{name}` twice")
    names = [kind.name for kind in kinds.values()]
    for name in names:
        if names.count(name) > 1:
            raise SchemaError(f"node-records.txt: two kinds are named {name}")
    # The formats partition the tags in ascending order: a newer format only adds kinds behind the older ones.
    expected, newest = 0, 0
    for version, first, last, where in formats:
        if version <= newest or version > 255:
            raise SchemaError(f"{where}: format {version} does not follow format {newest}")
        if first != expected or last < first:
            raise SchemaError(f"{where}: format {version} must start at tag {expected}")
        for tag in range(first, min(last, len(kinds) - 1) + 1):
            kinds[tag].format = version
        expected, newest = last + 1, version
    for kind in kinds.values():
        if kind.format is None:
            raise SchemaError(
                f"node-records.txt: tag {kind.tag} ({kind.name}) is on no `format` line; a kind added to the "
                "schema names the node format that introduces it")
    if expected != len(kinds):
        raise SchemaError(
            f"node-records.txt: the `format` lines name tags up to {expected - 1}, the kinds end at {len(kinds) - 1}")
    return [kinds[tag] for tag in sorted(kinds)]


def parse_required(text):
    files = [line.split()[1] for line in text.splitlines() if line.startswith("required ")]
    if not files or len(set(files)) != len(files):
        raise SchemaError("graph-files.txt: expected distinct `required <file>` lines")
    return files


class Bindings:
    """`<verb> <Kind>.<field> <text>` and `<verb> <Kind> <text>` rows of a bindings file."""

    def __init__(self, text, name, kinds, verbs, free=()):
        """`free` verbs name something other than a kind or a field: their target is not checked here."""
        self.rows = {}
        known = {kind.name: {f.name for f in kind.fields} for kind in kinds}
        for number, line in enumerate(text.splitlines(), 1):
            words = line.split("#")[0].split(None, 2)
            if not words:
                continue
            where = f"{name}:{number}"
            if words[0] not in verbs or len(words) < 2:
                raise SchemaError(f"{where}: expected one of {', '.join(sorted(verbs))}")
            if words[0] in ("interchange", "bounded"):
                self.rows[(words[0], None)] = line.split("#")[0].split()[1:]
                targets = [(k, None) for k in self.rows[(words[0], None)]]
            elif words[0] in free:
                self.rows[(words[0], words[1])] = words[2] if len(words) > 2 else ""
                targets = []
            else:
                kind, _, field = words[1].partition(".")
                self.rows[(words[0], words[1])] = words[2] if len(words) > 2 else ""
                targets = [(kind, field or None)]
            for kind, field in targets:
                if kind not in known or (field is not None and field not in known[kind]):
                    raise SchemaError(f"{where}: the schema has no `{kind}{'.' + field if field else ''}`")

    def get(self, verb, kind, field=None):
        return self.rows.get((verb, kind.name + ("." + field.name if field else "")))

    def has(self, verb, kind, field=None):
        return self.get(verb, kind, field) is not None


# ---------------------------------------------------------------------------------------------------------------
# Kotlin
# ---------------------------------------------------------------------------------------------------------------

def kotlin_local(field):
    name = camel(field.name)
    return name + "Value" if name in KOTLIN_KEYWORDS else name


def kotlin_access(kind, field, bindings):
    return "node." + (bindings.get("access", kind, field) or camel(field.name))


def kotlin_construct(kind, bindings, values):
    template = bindings.get("construct", kind)
    if template is None:
        return f"{kind.model}({', '.join(['id'] + [values[f.name] for f in kind.fields])})"
    for field in kind.fields:
        if "{" + field.name + "}" not in template:
            raise SchemaError(f"bindings.kotlin.txt: construct {kind.name} does not use {{{field.name}}}")
    return re.sub(r"\{(\w+)\}", lambda m: values[m.group(1)], template)


# How graph.nodedata holds each encoding: `v` is the value's expression.
NODEDATA_WRITE = {
    "i32": "dos.writeInt({v})",
    "i64": "dos.writeLong({v})",
    "f32": "dos.writeFloat({v})",
    "f64": "dos.writeDouble({v})",
    "bool": "dos.writeBoolean({v})",
    "sid": "dos.writeInt(strings.idOf({v}))",
    "type": "dos.writeInt(strings.idOf({v}.className))",
    "sid?": "{v}.let { dos.writeBoolean(it != null); if (it != null) dos.writeInt(strings.idOf(it)) }",
    "type?": "{v}.let { dos.writeBoolean(it != null); if (it != null) dos.writeInt(strings.idOf(it.className)) }",
    "i32?": "dos.writeInt({v} ?: -1)",
    "id?": "dos.writeInt({v}?.value ?: -1)",
    "ids": "{v}.let { ids -> dos.writeInt(ids.size); for (id in ids) dos.writeInt(id.value) }",
    "method": "writeGraphMethodDescriptor(dos, {v}, strings)",
    "value": "writeGraphValue(dos, {v}, strings)",
    "values": "{v}.let { values -> dos.writeInt(values.size); for (value in values) writeGraphValue(dos, value, strings) }",
    "pairs": "{v}.let { pairs ->\n    dos.writeInt(pairs.size)\n    for ((key, value) in pairs) {\n"
             "        dos.writeInt(strings.idOf(key))\n        writeGraphValue(dos, value, strings)\n    }\n}",
}
NODEDATA_READ = {
    "i32": "dis.readInt()",
    "i64": "dis.readLong()",
    "f32": "dis.readFloat()",
    "f64": "dis.readDouble()",
    "bool": "dis.readBoolean()",
    "sid": "strings.get(dis.readInt())",
    "type": "TypeDescriptor(strings.get(dis.readInt()))",
    "sid?": "if (dis.readBoolean()) strings.get(dis.readInt()) else null",
    "type?": "if (dis.readBoolean()) TypeDescriptor(strings.get(dis.readInt())) else null",
    "i32?": "dis.readInt().let { if (it == -1) null else it }",
    "id?": "dis.readInt().let { if (it == -1) null else NodeId(it) }",
    "ids": "(0 until dis.readInt()).map { NodeId(dis.readInt()) }",
    "method": "readGraphMethodDescriptor(dis, strings)",
    "value": "readGraphValue(dis, strings, formatVersion)",
    "values": "(0 until dis.readInt()).map { readGraphValue(dis, strings, formatVersion) }",
    "pairs": "readPairs(dis.readInt(), { strings.get(dis.readInt()) }) { readGraphAnnotationValue(dis, strings, formatVersion) }",
}
NODEDATA_STRINGS = {
    "sid": "dest.add({v})",
    "type": "dest.add({v}.className)",
    "sid?": "{v}?.let(dest::add)",
    "type?": "{v}?.let { dest.add(it.className) }",
    "method": "collectGraphMethodStrings({v}, dest)",
    "value": "collectGraphValueString({v}, dest)",
    "values": "collectGraphValueStrings({v}, dest)",
    "pairs": "for ((key, value) in {v}) {\n    dest.add(key)\n    collectGraphValueString(value, dest)\n}",
}
# How the build spill holds each encoding: strings inline, types and methods by their number in the build.
SPILL_WRITE = {
    "i32": "dos.writeInt({v})",
    "i64": "dos.writeLong({v})",
    "f32": "dos.writeFloat({v})",
    "f64": "dos.writeDouble({v})",
    "bool": "dos.writeBoolean({v})",
    "sid": "MmapGraphBuilder.writeString(dos, {v})",
    "type": "builder.writeTypeDescriptor(dos, {v})",
    "sid?": "{v}.let { dos.writeBoolean(it != null); if (it != null) MmapGraphBuilder.writeString(dos, it) }",
    "type?": "{v}.let { dos.writeBoolean(it != null); if (it != null) builder.writeTypeDescriptor(dos, it) }",
    "i32?": "dos.writeInt({v} ?: -1)",
    "i32?min": "dos.writeInt({v} ?: Int.MIN_VALUE)",
    "id?": "dos.writeInt({v}?.value ?: -1)",
    "ids": "{v}.let { ids -> dos.writeInt(ids.size); for (id in ids) dos.writeInt(id.value) }",
    "method": "builder.writeMethodDescriptor(dos, {v})",
    "value": "builder.writeAnyValue(dos, {v})",
    "values": "{v}.let { values -> dos.writeInt(values.size); for (value in values) builder.writeAnyValue(dos, value) }",
    "pairs": "{v}.let { pairs ->\n    dos.writeInt(pairs.size)\n    for ((key, value) in pairs) {\n"
             "        MmapGraphBuilder.writeString(dos, key)\n        builder.writeAnyValue(dos, value)\n    }\n}",
}
SPILL_READ = {
    "i32": "s.readInt()",
    "i64": "s.readLong()",
    "f32": "s.readFloat()",
    "f64": "s.readDouble()",
    "bool": "s.readBoolean()",
    "sid": "MmapGraphBuilder.readString(s)",
    "type": "MmapGraphBuilder.readTypeDescriptor(s, nodeTypes)",
    "sid?": "if (s.readBoolean()) MmapGraphBuilder.readString(s) else null",
    "type?": "if (s.readBoolean()) MmapGraphBuilder.readTypeDescriptor(s, nodeTypes) else null",
    "i32?": "s.readInt().let { if (it == -1) null else it }",
    "i32?min": "s.readInt().let { if (it == Int.MIN_VALUE) null else it }",
    "id?": "s.readInt().let { if (it == -1) null else NodeId(it) }",
    "ids": "(0 until s.readInt()).map { NodeId(s.readInt()) }",
    "method": "MmapGraphBuilder.readMethodDescriptor(s, nodeMethods)",
    "value": "MmapGraphBuilder.readAnyValue(s, nodeTypes)",
    "values": "(0 until s.readInt()).map { MmapGraphBuilder.readAnyValue(s, nodeTypes) }",
    "pairs": "readSpilledPairs(s.readInt(), { MmapGraphBuilder.readString(s) }) { MmapGraphBuilder.readAnyValue(s, nodeTypes) }",
}

KOTLIN_HEADER = """\
// Generated by backend/storage/schema/generate.py from node-records.txt{also}. Do not edit: change the
// schema and run the generator. CI fails when this file is not what the generator writes.
@file:Suppress(
    "MaxLineLength", "CyclomaticComplexMethod", "LongMethod", "TooManyFunctions", "LongParameterList", "MatchingDeclarationName",
    "StringLiteralDuplication", "MagicNumber")

package {package}
"""


def template(table, field, what, **values):
    if field.encoding not in table:
        raise SchemaError(f"{what} has no `{field.encoding}` ({field.name}); add it to generate.py")
    text = table[field.encoding]
    for key, value in values.items():
        text = text.replace("{" + key + "}", value)
    return text


def indent(text, by):
    return "\n".join(by + line if line else line for line in text.split("\n"))


def parameters(body, candidates):
    """The parameters `body` uses, declared and passed: generated functions take nothing they do not read."""
    used = [(name, kind) for name, kind in candidates if re.search(rf"\b{name}\b", body)]
    return ", ".join(f"{name}: {kind}" for name, kind in used), ", ".join(name for name, _ in used)


def kotlin_writer(kinds, bindings, table, what, extra, carried):
    """Per-kind writers, and for each kind the call that writes its fields (None for a kind without any)."""
    functions, calls = [], []
    for kind in kinds:
        fields = kind.fields if carried else kind.record
        if not fields:
            calls.append((kind, None))
            continue
        body = "\n".join(template(table, f, what, v=kotlin_access(kind, f, bindings)) for f in fields)
        declared, passed = parameters(body, extra)
        arguments = ", ".join(x for x in ("dos", "node", passed) if x)
        signature = ", ".join(x for x in ("dos: DataOutputStream", f"node: {kind.model}", declared) if x)
        functions.append(f"private fun write{kind.model}({signature}) {{\n{indent(body, '    ')}\n}}")
        calls.append((kind, f"write{kind.model}({arguments})"))
    return functions, calls


def kotlin_reader(kinds, bindings, table, what, source, extra, sidecar):
    functions, branches = [], []
    for kind in kinds:
        lines, values = [], {}
        for field in kind.fields:
            local = kotlin_local(field)
            values[field.name] = local
            if field.carried and sidecar:
                expression = bindings.get("sidecar", kind, field)
                if expression is None:
                    raise SchemaError(f"bindings.kotlin.txt: no `sidecar {kind.name}.{field.name} <expression>`")
            else:
                expression = template(table, field, what)
            lines.append(f"val {local} = {expression}")
        lines.append(f"return {kotlin_construct(kind, bindings, values)}")
        body = "\n".join(lines)
        declared, passed = parameters(body, [(source[0], source[1])] + extra)
        signature = ", ".join(x for x in ("id: NodeId", declared) if x)
        arguments = ", ".join(x for x in ("id", passed) if x)
        # Mapped reads already check this tag to open the ordinal sidecar lazily.
        visibility = "internal" if sidecar and kind.model == "CallSiteNode" else "private"
        functions.append(f"{visibility} fun read{kind.model}({signature}): {kind.model} {{\n{indent(body, '    ')}\n}}")
        branches.append((kind, f"read{kind.model}({arguments})"))
    return functions, branches


def generate_webgraph(kinds, required, bindings):
    what = "graph.nodedata"
    models = sorted({kind.model for kind in kinds})
    imports = sorted(
        [f"io.johnsonlee.graphite.core.{name}" for name in models + ["FieldDescriptor", "Node", "NodeId", "TypeDescriptor"]]
        + ["java.io.DataInput", "java.io.DataOutputStream"])
    out = [KOTLIN_HEADER.format(also=" and graph-files.txt", package="io.johnsonlee.graphite.webgraph")]
    out.append("\n".join(f"import {name}" for name in imports) + "\n")
    out.append("/** The files every graph writer produces (`graph-files.txt`). */\n"
               "internal val REQUIRED_GRAPH_FILES: List<String> = listOf(\n"
               + "".join(f'    "{name}",\n' for name in required) + ")\n")
    tag = lambda kind: f"NodeSerializer.TAG_{kind.constant}"  # noqa: E731
    base, newest = kinds[0].format, kinds[-1].format
    out.append(
        "/** The node format a graph of the first kinds is written with, and the oldest a writer names. */\n"
        f"internal const val BASE_NODE_FORMAT: Int = {base}\n\n"
        "/** The newest node format this build reads: the one that introduced the last kind. */\n"
        f"internal const val NEWEST_NODE_FORMAT: Int = {newest}\n\n"
        "/** The node format that introduced each tag's kind (the `format` lines). */\n"
        "private val NODE_FORMAT_BY_TAG: IntArray = intArrayOf(" + ", ".join(str(kind.format) for kind in kinds) + ")\n\n"
        "/**\n * The node format of a graph that holds [counts] nodes of each tag: the newest among the kinds it holds. A reader refuses\n"
        " * a newer format than it knows, so a graph is refused exactly by the readers that predate one of its kinds.\n */\n"
        "internal fun nodeFormatOf(counts: IntArray): Int {\n    var format = BASE_NODE_FORMAT\n"
        "    for (tag in NODE_FORMAT_BY_TAG.indices) {\n"
        "        if (counts[tag] > 0 && NODE_FORMAT_BY_TAG[tag] > format) format = NODE_FORMAT_BY_TAG[tag]\n    }\n"
        "    return format\n}\n")
    out.append("/** The model class of each tag's nodes, by tag. */\n"
               "internal val GRAPH_NODE_CLASSES: List<Class<out Node>> = listOf(\n"
               + "".join(f"    {kind.model}::class.java,\n" for kind in kinds) + ")\n")
    out.append("internal fun graphNodeTagOf(node: Node): Int =\n    when (node) {\n"
               + "".join(f"        is {kind.model} -> {tag(kind)}\n" for kind in kinds) + "    }\n")

    stringless, branches = [], []
    for kind in kinds:
        fields = [f for f in kind.record if f.encoding in NODEDATA_STRINGS]
        if not fields:
            stringless.append(f"is {kind.model}")
            continue
        body = "\n".join(template(NODEDATA_STRINGS, f, what, v=kotlin_access(kind, f, bindings)) for f in fields)
        if "\n" in body:
            branches.append(f"is {kind.model} -> {{\n{indent(body, '    ')}\n}}")
        else:
            branches.append(f"is {kind.model} -> {body}")
    branches.append(", ".join(stringless) + " -> Unit")
    out.append("/** Every string [node]'s record names, for the string table the record's ids index. */\n"
               "internal fun collectNodeStrings(node: Node, dest: MutableSet<String>) {\n    when (node) {\n"
               + indent("\n".join(branches), "        ") + "\n    }\n}\n")

    writers, calls = kotlin_writer(kinds, bindings, NODEDATA_WRITE, what, [("strings", "StringTable")], carried=False)
    branches = [f"is {kind.model} -> {call or 'Unit'}" for kind, call in calls]
    out.append("/** Writes [node]'s record and answers its tag. */\n"
               "internal fun writeGraphNode(dos: DataOutputStream, node: Node, strings: StringTable): Int {\n"
               "    dos.writeInt(node.id.value)\n    val tag = graphNodeTagOf(node)\n    dos.writeByte(tag)\n"
               "    when (node) {\n" + indent("\n".join(branches), "        ") + "\n    }\n    return tag\n}\n")
    out.append("\n\n".join(writers) + "\n")

    extra = [("strings", "StringTable"), ("formatVersion", "Int"), ("ordinals", "CallSiteOrdinals")]
    readers, branches = kotlin_reader(kinds, bindings, NODEDATA_READ, what, ("dis", "DataInput"), extra, sidecar=True)
    out.append(
        "/**\n * The node at the input's position. [ordinals] is the graph's `graph.callsite-ordinals` sidecar, consulted once per\n"
        " * call site so the node is built with what the record does not hold rather than copied after.\n */\n"
        "internal fun readGraphNode(\n    dis: DataInput,\n    strings: StringTable,\n"
        "    formatVersion: Int = NodeSerializer.FORMAT_VERSION,\n    ordinals: CallSiteOrdinals = CallSiteOrdinals.EMPTY\n"
        "): Node {\n    val id = NodeId(dis.readInt())\n    return when (val tag = dis.readByte().toInt()) {\n"
        + "".join(f"        {tag(kind)} -> {call}\n" for kind, call in branches)
        + '        else -> throw IllegalArgumentException("Unknown node tag: $tag")\n    }\n}\n')
    out.append("\n\n".join(readers) + "\n")
    out.append(
        "private inline fun readPairs(count: Int, key: () -> String, value: () -> Any?): Map<String, Any?> {\n"
        "    val pairs = mutableMapOf<String, Any?>()\n    repeat(count) {\n        val name = key()\n"
        "        pairs[name] = value()\n    }\n    return pairs\n}\n")
    return "\n".join(out)


def generate_spill(kinds, bindings):
    what = "the build spill"
    models = sorted({kind.model for kind in kinds})
    imports = sorted(
        [f"io.johnsonlee.graphite.core.{name}"
         for name in models + ["FieldDescriptor", "MethodDescriptor", "Node", "NodeId", "TypeDescriptor"]]
        + ["java.io.DataInput", "java.io.DataOutputStream"])
    out = [KOTLIN_HEADER.format(also="", package="io.johnsonlee.graphite.graph")]
    out.append("\n".join(f"import {name}" for name in imports) + "\n")
    tag = lambda kind: f"MmapGraphBuilder.TAG_{kind.constant}"  # noqa: E731

    writers, calls = kotlin_writer(kinds, bindings, SPILL_WRITE, what, [("builder", "MmapGraphBuilder")], carried=True)
    # A kind without fields still writes its tag.
    lines = [f"is {kind.model} -> {{\n    dos.writeByte({tag(kind)})\n" + (f"    {call}\n" if call else "") + "}"
             for kind, call in calls]
    out.append(
        "/**\n * Writes [node]'s tag and fields as the build spills them: the record's fields in the record's order, then the fields\n"
        " * a node carries that the record leaves to a sidecar. Strings are inline, types and methods are numbers of the build.\n */\n"
        "internal fun writeSpilledNodeFields(dos: DataOutputStream, node: Node, builder: MmapGraphBuilder) {\n    when (node) {\n"
        + indent("\n".join(lines), "        ") + "\n    }\n}\n")
    out.append("\n\n".join(writers) + "\n")

    extra = [("nodeMethods", "List<MethodDescriptor>"), ("nodeTypes", "List<TypeDescriptor>")]
    readers, branches = kotlin_reader(kinds, bindings, SPILL_READ, what, ("s", "DataInput"), extra, sidecar=False)
    out.append(
        "/** The node a spilled record holds. */\n"
        "internal fun readSpilledNode(s: DataInput, nodeMethods: List<MethodDescriptor>, nodeTypes: List<TypeDescriptor>): Node {\n"
        "    val id = NodeId(s.readInt())\n    return when (val tag = s.readByte().toInt()) {\n"
        + "".join(f"        {tag(kind)} -> {call}\n" for kind, call in branches)
        + '        else -> error("Unknown node type tag: $tag")\n    }\n}\n')
    out.append("\n\n".join(readers) + "\n")
    out.append(
        "private inline fun readSpilledPairs(count: Int, key: () -> String, value: () -> Any?): Map<String, Any?> {\n"
        "    val pairs = mutableMapOf<String, Any?>()\n    repeat(count) {\n        val name = key()\n"
        "        pairs[name] = value()\n    }\n    return pairs\n}\n")
    return "\n".join(out)


# ---------------------------------------------------------------------------------------------------------------
# Rust
# ---------------------------------------------------------------------------------------------------------------

def rust_name(kind, field, bindings):
    name = bindings.get("rename", kind, field) or field.name
    if name in RUST_KEYWORDS:
        raise SchemaError(f"bindings.rust.txt: `{kind.name}.{field.name}` needs a `rename`: `{name}` is a Rust keyword")
    return name


def rust_fields(kind, bindings):
    """The fields `NodeKind` has: the record's, and the carried ones the bindings say it keeps."""
    return [f for f in kind.fields if not f.carried or bindings.has("carried", kind, f)]


def rust_read(field, name):
    """Statements that leave the field's value in `name`."""
    e = field.encoding
    simple = {"i32": "c.i32()?", "i64": "c.i64()?", "f32": "c.f32()?", "f64": "c.f64()?", "bool": "c.bool()?",
              "sid": "c.u32()?", "type": "c.u32()?", "method": "MethodDesc::read(c)?",
              "value": "AnyValue::read(c, version)?"}
    if e in simple:
        return [f"let {name} = {simple[e]};"]
    if e in ("sid?", "type?"):
        return [f"let {name} = if c.bool()? {{ Some(c.u32()?) }} else {{ None }};"]
    if e == "i32?":
        return [f"let {name} = c.i32()?;", f"let {name} = if {name} == -1 {{ None }} else {{ Some({name}) }};"]
    if e == "id?":
        return [f"let {name} = c.i32()?;", f"let {name} = if {name} == -1 {{ None }} else {{ Some({name} as u32) }};"]
    item = {"ids": "c.u32()?", "values": "AnyValue::read(c, version)?",
            "pairs": "(c.u32()?, AnyValue::read_annotation(c, version)?)"}.get(e)
    if item is None:
        raise SchemaError(f"the Rust reader has no `{e}` ({field.name}); add it to generate.py")
    return [f"let n = c.i32()?.max(0) as usize;", f"let mut {name} = Vec::with_capacity(n);",
            "for _ in 0..n {", f"    {name}.push({item});", "}"]


def rust_read_bounded(field):
    """The expression that reads the field where nothing may be allocated from the record's own counts."""
    e = field.encoding
    simple = {"i32": "c.i32().ok()?", "i64": "c.i64().ok()?", "f32": "c.f32().ok()?", "f64": "c.f64().ok()?",
              "bool": "c.bool().ok()?", "sid": "c.u32().ok()?", "type": "c.u32().ok()?", "method": "method(c)?",
              "sid?": "if c.bool().ok()? { Some(c.u32().ok()?) } else { None }",
              "type?": "if c.bool().ok()? { Some(c.u32().ok()?) } else { None }"}
    if e not in simple:
        raise SchemaError(f"the bounded reader has no `{e}` ({field.name}); add it to generate.py")
    return simple[e]


def generate_rust(kinds, required, bindings):
    out = ["// Generated by backend/storage/schema/generate.py from node-records.txt and graph-files.txt.\n"
           "// Do not edit: change the schema and run the generator. CI fails when this file is not what\n"
           "// the generator writes.\n\n"
           "use crate::columns::RawStringField;\n"
           "use crate::io::Cursor;\n"
           "use crate::node::{AnyValue, MethodDesc, NodeDecodeError, NodeKind};\n"]
    out.append("/// The record tags, re-exported by `node`.\npub mod tags {\n"
               + "".join(f"    pub const TAG_{kind.constant}: u8 = {kind.tag};\n" for kind in kinds)
               + f"\n    /// The number of node tags: one more than the highest.\n    pub const TAG_COUNT: usize = {len(kinds)};\n\n"
               "    /// The node format a graph of the first kinds is written with, and the oldest a writer names.\n"
               f"    pub(crate) const BASE_NODE_FORMAT: u8 = {kinds[0].format};\n\n"
               "    /// The newest node format this build reads: the one that introduced the last kind.\n"
               f"    pub(crate) const NEWEST_NODE_FORMAT: u8 = {kinds[-1].format};\n\n"
               "    /// The node format that introduced each tag's kind (the `format` lines).\n"
               "    pub(crate) const NODE_FORMAT_BY_TAG: [u8; TAG_COUNT] = ["
               + ", ".join(str(kind.format) for kind in kinds) + "];\n\n"
               "    /// The node format of a graph that holds nodes of `tags`: the newest among the kinds it\n"
               "    /// holds. A reader refuses a newer format than it knows, so a graph is refused exactly by\n"
               "    /// the readers that predate one of its kinds.\n"
               "    pub(crate) fn node_format_of(tags: impl IntoIterator<Item = u8>) -> u8 {\n"
               "        tags.into_iter()\n            .map(|tag| NODE_FORMAT_BY_TAG[tag as usize])\n"
               "            .fold(BASE_NODE_FORMAT, u8::max)\n    }\n\n"
               "    /// The Kotlin class simple name of a tag's nodes (`nodeTypeName`).\n"
               "    pub fn tag_type_name(tag: u8) -> &'static str {\n        match tag {\n"
               + "".join(f'            TAG_{kind.constant} => "{kind.model}",\n' for kind in kinds)
               + '            _ => "Node",\n        }\n    }\n}\nuse tags::*;\n')
    out.append("/// The files every graph writer produces (`graph-files.txt`).\n"
               f"pub const REQUIRED_ENTRIES: [&str; {len(required)}] = [\n"
               + "".join(f'    "{name}",\n' for name in required) + "];\n")

    raw = []
    for kind in kinds:
        offset = 0
        for field in kind.record:
            if offset is not None and field.encoding in STRING_ID:
                raw.append(f'    RawStringField {{\n        tag: TAG_{kind.constant},\n'
                           f'        property: "{field.name}",\n        offset: {offset},\n    }},\n')
            width = FIXED_WIDTH.get(field.encoding)
            offset = None if offset is None or width is None else offset + width
    out.append("/// Every string id that sits at the same offset in every record of its tag: a string field no\n"
               "/// variable-width field precedes. A reader takes it without decoding the record.\n"
               "pub const RAW_STRING_FIELDS: &[RawStringField] = &[\n" + "".join(raw) + "];\n")

    arms = []
    for kind in kinds:
        fields = rust_fields(kind, bindings)
        if not fields:
            arms.append(f"TAG_{kind.constant} => NodeKind::{kind.name},")
            continue
        names = {f.name: rust_name(kind, f, bindings) for f in fields}
        lines = []
        for field in fields:
            if not field.carried:
                lines += rust_read(field, names[field.name])
        if [f.name for f in fields] == ["value"]:
            build = f"NodeKind::{kind.name}(value)"
        else:
            members = "".join(
                f"    {names[f.name]}: None,\n" if f.carried else f"    {names[f.name]},\n" for f in fields)
            build = f"NodeKind::{kind.name} {{\n{members}}}"
        arms.append(f"TAG_{kind.constant} => {{\n{indent(chr(10).join(lines + [build]), '    ')}\n}}")
    bounded = set(bindings.rows.get(("bounded", None), []))
    bounded_arms = []
    for kind in kinds:
        if kind.name not in bounded:
            continue
        fields = rust_fields(kind, bindings)
        members = []
        for field in fields:
            name = rust_name(kind, field, bindings)
            read = "None" if field.carried else rust_read_bounded(field)
            members.append(f"    {name}: {read},\n")
        bounded_arms.append(f"TAG_{kind.constant} => NodeKind::{kind.name} {{\n{''.join(members)}}},")
    out.append(
        "/// The same fields for the kinds a reader takes before a graph is trusted (the optional\n"
        "/// declared-key summary): nothing is allocated from a count the record gives, `method` reads a\n"
        "/// method within the caller's bounds, and a record that does not fit is declined, not an error.\n"
        "pub(crate) fn read_kind_bounded(\n    c: &mut Cursor,\n    tag: u8,\n"
        "    method: impl Fn(&mut Cursor) -> Option<MethodDesc>,\n) -> Option<NodeKind> {\n"
        "    Some(match tag {\n" + indent("\n".join(bounded_arms), "        ") + "\n        _ => return None,\n    })\n}\n")
    out.append(
        "/// The fields of the record of `tag`, read from `c` in the record's order. A field the record\n"
        "/// leaves to a sidecar is `None` here; `Graph::node` fills it.\n"
        "#[inline(always)]\n"
        "pub(crate) fn read_kind(c: &mut Cursor, tag: u8, version: u8) -> Result<NodeKind, NodeDecodeError> {\n"
        "    Ok(match tag {\n" + indent("\n".join(arms), "        ")
        + "\n        other => return Err(NodeDecodeError::UnknownTag(other)),\n    })\n}\n")
    return "\n".join(out)


def rust_write(field, name):
    e = field.encoding
    simple = {"i32": f"signed(data, *{name});", "i64": f"data.extend({name}.to_be_bytes());",
              "f32": f"data.extend({name}.to_be_bytes());", "f64": f"data.extend({name}.to_be_bytes());",
              "bool": f"data.push(u8::from(*{name}));", "sid": f"sid(data, {name});", "type": f"sid(data, {name});",
              "i32?": f"signed(data, {name}.unwrap_or(-1));", "id?": f"signed(data, {name}.map_or(-1, |n| n as i32));",
              "method": f"method(data, {name}, dictionary);"}
    if e in simple:
        return [simple[e]]
    if e in ("sid?", "type?"):
        return [f"data.push(u8::from({name}.is_some()));", f"if let Some(text) = {name} {{", "    sid(data, text);", "}"]
    if e == "ids":
        return [f"int(data, {name}.len());", f"for id in {name} {{", "    data.extend(id.to_be_bytes());", "}"]
    raise SchemaError(f"the interchange writer has no `{e}` ({field.name}); add it to generate.py")


def rust_strings(field, name):
    """Statements that add the strings of the field's value to `strings`; none for a field without any."""
    e = field.encoding
    if e in ("sid", "type"):
        return [f"strings.insert({name}.as_str());"]
    if e in ("sid?", "type?"):
        return [f"strings.extend({name}.as_deref());"]
    if e == "method":
        return [f"collect_method_strings({name}, strings);"]
    if e in ("value", "values", "pairs"):
        raise SchemaError(f"the interchange writer has no `{e}` ({field.name}); add it to generate.py")
    return []


def generate_rust_interchange(kinds, bindings):
    carried = set(bindings.rows.get(("interchange", None), []))
    chosen = [kind for kind in kinds if kind.name in carried]
    out = ["// Generated by backend/storage/schema/generate.py from node-records.txt. Do not edit: change\n"
           "// the schema and run the generator. Included by interchange.rs, whose `InputNode` it encodes.\n"]
    out.append("/// The record tag of `node`.\nfn input_tag(node: &InputNode) -> u8 {\n    match node {\n"
               + "".join(f"        InputNode::{kind.name}{'' if not kind.record else ' { .. }'} => "
                         f"crate::node::TAG_{kind.constant},\n" for kind in chosen) + "    }\n}\n")
    arms = []
    for kind in chosen:
        if not kind.record:
            arms.append(f"InputNode::{kind.name} => {{}}")
            continue
        names = [(f, rust_name(kind, f, bindings)) for f in kind.record]
        pattern = ", ".join(f"{name}: v_{name}" for _, name in names)
        lines = [line for f, name in names for line in rust_write(f, "v_" + name)]
        arms.append(f"InputNode::{kind.name} {{ {pattern} }} => {{\n{indent(chr(10).join(lines), '    ')}\n}}")
    collectors = []
    for kind in chosen:
        if not kind.record:
            collectors.append(f"InputNode::{kind.name} => {{}}")
            continue
        names = [(f, rust_name(kind, f, bindings)) for f in kind.record]
        lines = [line for f, name in names for line in rust_strings(f, "v_" + name)]
        # Every field is named, none skipped with `..`: a model field the schema lacks does not compile either.
        pattern = ", ".join(f"{name}: {'v_' + name if rust_strings(f, 'v') else '_'}" for f, name in names)
        body = f"{{\n{indent(chr(10).join(lines), '    ')}\n}}" if lines else "{}"
        collectors.append(f"InputNode::{kind.name} {{ {pattern} }} => {body}")
    out.append(
        "/// Adds every string `node`'s record names to `strings`, the table the record's ids index:\n"
        "/// a string the writer below looks up and this did not collect has no id.\n"
        "fn collect_input_strings<'a>(node: &'a InputNode, strings: &mut HashSet<&'a str>) {\n    match node {\n"
        + indent("\n".join(collectors), "        ") + "\n    }\n}\n")
    out.append(
        "/// Appends the fields of `node`'s record, in the record's order.\n"
        "fn encode_input_fields(data: &mut Vec<u8>, node: &InputNode, dictionary: &HashMap<&str, usize>) {\n"
        "    let sid = |out: &mut Vec<u8>, s: &str| int(out, dictionary[s]);\n    match node {\n"
        + indent("\n".join(arms), "        ") + "\n    }\n}\n")
    return "\n".join(out)


# ---------------------------------------------------------------------------------------------------------------
# The public projection (projection.txt)
# ---------------------------------------------------------------------------------------------------------------

SCALAR_ENCODINGS = {"i32", "i64", "f32", "f64", "bool", "sid", "type", "sid?", "type?", "i32?", "i32?min", "value"}
# The parts of a method, one vocabulary for a node kind's method field (`callee.class`) and for a method declaration
# of the metadata (the `method` line): `rust_method_part` and `kotlin_method_part` read each in either place.
METHOD_PARTS = ("class", "name", "signature", "descriptor", "parameter_types", "return_type")
# The parts that are a rendering of the others, not a role of the declaration's definition.
METHOD_RENDERINGS = {"signature"}
# The shape each engine's method model has for a part that is a role: the type and flags a definition of a method
# declaration states for it, which is what `rust_method_part` and `kotlin_method_part` read. The three keys are the
# declaration's identity.
METHOD_ROLE_SHAPES = {
    "class": ("string", {"required", "key"}),
    "name": ("string", {"required", "key"}),
    "descriptor": ("string", {"required", "key"}),
    "parameter_types": ("string", {"repeated", "ordered", "required"}),
    "return_type": ("string", {"required"}),
}
PARTS = {"method": set(METHOD_PARTS), "values": {"first"}, "pairs": {"text", "entries"}}
FLAGS = {"detail", "unlisted"}


def rust_method_part(x, part):
    """The Cypher value of `part` of the Rust `MethodDesc` reference `x`."""
    return {"class": f"s(g, {x}.declaring_class)", "name": f"s(g, {x}.name)", "signature": f"sig(g, {x})",
            "descriptor": f"Value::str({x}.descriptor(g.strings()))",
            "parameter_types": f"Value::list({x}.parameter_types.iter().map(|p| s(g, *p)).collect())",
            "return_type": f"s(g, {x}.return_type)"}[part]


def kotlin_method_part(x, part):
    """`part` of the Kotlin `MethodDescriptor` `x`."""
    return {"class": f"{x}.declaringClass.className", "name": f"{x}.name", "signature": f"{x}.signature",
            "descriptor": f"{x}.descriptor", "parameter_types": f"{x}.parameterTypes.map {{ it.className }}",
            "return_type": f"{x}.returnType.className"}[part]


class Property:
    def __init__(self, name, source, field, part, flags):
        self.name, self.source, self.field, self.part, self.flags = name, source, field, part, flags

    @property
    def listed(self):
        """Whether keys(n) and properties(n) name it from the record alone."""
        return self.source not in ("@declared",) and "unlisted" not in self.flags and self.name != "*"


class Projection:
    def __init__(self):
        self.order, self.labels, self.aliases, self.groups, self.properties = [], {}, {}, {}, {}
        # The `method` line: (property, source) in the order keys(m) lists them, the declaration's own first.
        self.method = None

    @property
    def method_record(self):
        return [(name, source) for name, source in self.method if source != "@declared"]

    @property
    def method_declared(self):
        return [name for name, source in self.method if source == "@declared"]

    def names(self, kinds):
        """Every name a pattern may use, lowercased, with the kinds it selects in tag order."""
        out = {}
        for kind in kinds:
            for name in self.labels[kind.name] + self.aliases.get(kind.name, []):
                out.setdefault(name.lower(), []).append(kind)
        for label, names in self.groups.items():
            for name in names:
                out[name.lower()] = list(out[label.lower()])
        return out

    def shared(self, label):
        return sum(label in labels for labels in self.labels.values()) > 1


def parse_projection(text, kinds, definitions):
    """`definitions` are the fact definitions (fact-definitions.txt): the `method` line names the one it projects."""
    by_name = {kind.name: kind for kind in kinds}
    projection = Projection()
    for number, line in enumerate(text.splitlines(), 1):
        words = line.split("#")[0].split()
        if not words:
            continue
        where = f"projection.txt:{number}"
        if words[0] == "method":
            if projection.method is not None:
                raise SchemaError(f"{where}: the method declaration is projected already")
            projection.method = method_projected(words[1:], where, definitions)
            continue
        if words[0] not in ("labels", "alias", "group", "project") or len(words) < 3:
            raise SchemaError(
                f"{where}: expected `labels`, `alias`, `group` or `project`, a name and what it lists, or `method`")
        if words[0] == "group":
            projection.groups.setdefault(words[1], []).extend(words[2:])
            continue
        kind = by_name.get(words[1])
        if kind is None:
            raise SchemaError(f"{where}: the schema has no kind `{words[1]}`")
        if words[0] == "labels":
            if kind.name in projection.labels:
                raise SchemaError(f"{where}: {kind.name} has its labels already")
            projection.order.append(kind)
            projection.labels[kind.name] = words[2:]
        elif words[0] == "alias":
            projection.aliases.setdefault(kind.name, []).extend(words[2:])
        else:
            if kind.name in projection.properties:
                raise SchemaError(f"{where}: {kind.name} is projected already")
            projection.properties[kind.name] = [projected(word, kind, where) for word in words[2:]]
    if projection.method is None:
        raise SchemaError("projection.txt: no `method` line; it states what a query sees of a method declaration")
    for kind in kinds:
        if kind.name not in projection.labels or kind.name not in projection.properties:
            raise SchemaError(
                f"projection.txt: {kind.name} has no `labels` or no `project` line; a kind of the schema states what a "
                "query sees of it")
        names = [p.name for p in projection.properties[kind.name]]
        for name in names:
            if names.count(name) > 1 or name == "id":
                raise SchemaError(f"projection.txt: {kind.name} projects `{name}` twice")
    for label in projection.groups:
        if not projection.shared(label):
            raise SchemaError(f"projection.txt: `group {label}`: no two kinds carry that label")
    names = {}
    for kind in kinds:
        for name in projection.labels[kind.name] + projection.aliases.get(kind.name, []):
            if not projection.shared(name):
                names.setdefault(name.lower(), set()).add(kind.name)
    for label, extra in projection.groups.items():
        for name in extra:
            names.setdefault(name.lower(), set()).add("group " + label)
    for name, owners in names.items():
        if len(owners) > 1 or name == "node" or name == "method":
            raise SchemaError(f"projection.txt: the pattern name `{name}` is taken: {', '.join(sorted(owners))}")
    return projection


def method_projected(words, where, definitions):
    """The `method` line: the identity of the definition it projects (a `specialized` one of fact-definitions.txt),
    then `<property>=<source>` words, the declaration's own parts first and then what the declared-type table
    answers. A source is a role of that definition, a rendering of its roles (`signature`), or @declared: the line
    can name nothing the definition does not state."""
    stated = tuple(words[:2]) + (int(words[2]),) if len(words) > 3 and words[2].isdigit() else None
    definition = next((d for d in definitions if (d.namespace, d.name, d.version) == stated and d.specialized), None)
    if definition is None:
        raise SchemaError(f"{where}: `method` names a definition fact-definitions.txt marks `specialized`, then its properties")
    roles = {role[0] for role in definition.roles}
    if not roles <= set(METHOD_ROLE_SHAPES):
        raise SchemaError(
            f"{where}: {definition.text} has a role that is no part of a method: {', '.join(sorted(roles - set(METHOD_ROLE_SHAPES)))}")
    # The engines read a part as their method model holds it, so the definition states that shape or the generated
    # reads would answer something other than what it defines.
    for name, kind, flags, _ in definition.roles:
        typed, shape = METHOD_ROLE_SHAPES[name]
        if (kind, flags) != (typed, shape):
            raise SchemaError(
                f"{where}: {definition.text} states `{name}` as {' '.join([kind] + sorted(flags))}, and both engines read a "
                f"method's `{name}` as {' '.join([typed] + sorted(shape))}")
    identity = {name for name, (_, shape) in METHOD_ROLE_SHAPES.items() if "key" in shape}
    if not identity <= roles:
        raise SchemaError(
            f"{where}: {definition.text} has no {', '.join(sorted(identity - roles))}: a method declaration is identified by "
            f"its {', '.join(sorted(identity))}")
    properties = []
    for word in words[3:]:
        match = re.fullmatch(r"([a-z][a-z0-9_]*)=(@declared|[a-z][a-z0-9_]*)", word)
        if match is None or match.group(2) not in roles | METHOD_RENDERINGS | {"@declared"}:
            raise SchemaError(
                f"{where}: `{word}` is not <property>=<source>, a source being a role of {definition.text} "
                f"({', '.join(sorted(roles))}), a rendering of them ({', '.join(sorted(METHOD_RENDERINGS))}) or @declared")
        properties.append((match.group(1), match.group(2)))
    names = [name for name, _ in properties]
    for name in names:
        # `graphId` is every value's own answer across graphs, never a property a definition states.
        if names.count(name) > 1 or name in ("id", "graphid"):
            raise SchemaError(f"{where}: the method declaration projects `{name}` twice")
    declared = [source == "@declared" for _, source in properties]
    if not properties or declared[0] or declared != sorted(declared):
        raise SchemaError(f"{where}: a method declaration lists its own parts, then what the declared-type table answers")
    return properties


def projected(word, kind, where):
    match = re.fullmatch(r"(\*|[a-z][a-z0-9_]*)=([@a-z][a-z0-9_.]*)((?::[a-z]+)*)", word)
    if match is None:
        raise SchemaError(f"{where}: `{word}` is not <property>=<source>[:<flag>]")
    name, source, flags = match.group(1), match.group(2), set(match.group(3).split(":")[1:])
    if flags - FLAGS:
        raise SchemaError(f"{where}: `{word}` has no known flag ({', '.join(sorted(FLAGS))})")
    if source in ("null", "@declared"):
        return Property(name, source, None, None, flags)
    field_name, _, part = source.partition(".")
    field = next((f for f in kind.fields if f.name == field_name), None)
    if field is None:
        raise SchemaError(f"{where}: {kind.name} has no field `{field_name}`")
    allowed = PARTS.get(field.encoding)
    if (allowed is None and (part or field.encoding not in SCALAR_ENCODINGS)) or (allowed is not None and part not in allowed):
        raise SchemaError(f"{where}: `{source}` cannot be read from a `{field.encoding}` field")
    if (part == "entries") != (name == "*"):
        raise SchemaError(f"{where}: `*` is the property of a `.entries` source, and of nothing else")
    return Property(name, source, field, part or None, flags)


def detail_groups(properties):
    """`properties` as runs: `(field, [signature, descriptor])` for the two details of one method that follow each
    other, `(None, [property])` for anything else."""
    runs = []
    for p in properties:
        paired = "detail" in p.flags and p.part in ("signature", "descriptor")
        if paired and runs and runs[-1][0] == p.field.name:
            runs[-1][1].append(p)
        else:
            runs.append((p.field.name if paired else None, [p]))
    return [(name if len(run) > 1 else None, run) for name, run in runs]


def rust_pattern(kind, used, names, fields):
    """The `NodeKind` pattern of `kind` that binds the fields in `used` as `f_<name>`."""
    if not fields:
        return f"NodeKind::{kind.name}"
    if [f.name for f in fields] == ["value"]:
        return f"NodeKind::{kind.name}({'f_value' if 'value' in used else '_'})"
    # Always open-ended: a field the record gains and the projection does not name changes nothing here.
    bound = [f"{names[f.name]}: f_{names[f.name]}" for f in fields if f.name in used] + [".."]
    return f"NodeKind::{kind.name} {{ {', '.join(bound)} }}"


def rust_value(p, names):
    """The Cypher value of property `p`, read from the pattern's bindings."""
    if p.source == "null":
        return "Value::Null"
    if p.source == "@declared":
        return "declared_node_property(g, node, key)"
    x = "f_" + names[p.field.name]
    e = p.field.encoding
    if e == "method":
        return rust_method_part(x, p.part)
    if p.part == "first":
        return f"{x}.first().map(|a| any_to_value(g, a)).unwrap_or(Value::Null)"
    if p.part == "text":
        return f"Value::str(annotation_values_to_string(g, {x}))"
    simple = {"i32": f"Value::Int(*{x} as i64)", "i64": f"Value::Int(*{x})", "f32": f"Value::Float32(*{x})",
              "f64": f"Value::Float(*{x})", "bool": f"Value::Bool(*{x})", "sid": f"s(g, *{x})", "type": f"s(g, *{x})",
              "sid?": f"{x}.map(|v| s(g, v)).unwrap_or(Value::Null)", "type?": f"{x}.map(|v| s(g, v)).unwrap_or(Value::Null)",
              "i32?": f"{x}.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null)",
              "i32?min": f"{x}.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null)", "value": f"any_to_value(g, {x})"}
    return simple[e]


def generate_rust_projection(kinds, projection, bindings):
    out = ["// Generated by backend/storage/schema/generate.py from projection.txt and node-records.txt. Do not\n"
           "// edit: change the schema and run the generator. Included by props.rs, whose helpers it calls.\n"]
    reads, puts, keys = [], [], []
    for kind in kinds:
        fields = rust_fields(kind, bindings)
        names = {f.name: rust_name(kind, f, bindings) for f in fields}
        properties = projection.properties[kind.name]
        for p in properties:
            if p.field is not None and p.field.name not in names:
                raise SchemaError(f"projection.txt: `NodeKind::{kind.name}` does not keep `{p.field.name}` (bindings.rust.txt)")
        used = {p.field.name for p in properties if p.field is not None}
        pattern = rust_pattern(kind, used, names, fields)

        arms = [f'"{p.name}" => {rust_value(p, names)},' for p in properties if p.name != "*" and p.source != "null"]
        dynamic = next((p for p in properties if p.name == "*"), None)
        if dynamic is not None:
            x = "f_" + names[dynamic.field.name]
            last = (f"_ => {x}\n    .iter()\n    .find(|(k, _)| g.str(*k) == key)\n"
                    "    .map(|(_, v)| any_to_value(g, v))\n    .unwrap_or(Value::Null),")
        else:
            last = "_ => Value::Null,"
        if arms or dynamic is not None:
            reads.append(f"{pattern} => match key {{\n{indent(chr(10).join(arms + [last]), '    ')}\n}},")
        else:
            reads.append(f"{pattern} => Value::Null,")

        lines = []
        for field_name, run in detail_groups([p for p in properties if p.listed or p.name == "*"]):
            if field_name is not None:
                inserts = [f'm.insert("{p.name}".to_string(), {rust_value(p, names)});' for p in run]
                lines.append("if details {\n" + indent("\n".join(inserts), "    ") + "\n} else {\n"
                             f"    check_method_detail_strings(g, f_{names[field_name]});\n}}")
            elif run[0].name == "*":
                x = "f_" + names[run[0].field.name]
                lines.append(f"for (k, v) in {x} {{\n    m.insert(g.str(*k).to_string(), any_to_value(g, v));\n}}")
            else:
                lines.append(f'm.insert("{run[0].name}".to_string(), {rust_value(run[0], names)});')
        listed_used = {p.field.name for p in properties if (p.listed or p.name == "*") and p.field is not None}
        puts.append(f"{rust_pattern(kind, listed_used, names, fields)} => {{\n{indent(chr(10).join(lines), '    ')}\n}}")
        listed = ", ".join(f'"{name}"' for name in ["id"] + [p.name for p in properties if p.listed])
        keys.append(f"TAG_{kind.constant} => &[{listed}],")

    out.append(
        "/// The property `key` of `node` as its kind's record holds it; null for a name the kind does not have.\n"
        "#[inline(always)]\n"
        "fn kind_property(g: &Graph, node: &Node, key: &str) -> Value {\n    match &node.kind {\n"
        + indent("\n".join(reads), "        ") + "\n    }\n}\n")
    out.append(
        "/// Adds the listed properties of `node`'s kind to `m`, in the projection's order. Without `details`,\n"
        "/// a method's signature and descriptor are left out and the strings they name are still checked.\n"
        "#[inline(always)]\n"
        "fn put_kind_properties(g: &Graph, node: &Node, details: bool, m: &mut IndexMap<String, Value>) {\n"
        "    match &node.kind {\n" + indent("\n".join(puts), "        ") + "\n    }\n}\n")

    paired = [p.name for kind in kinds for name, run in detail_groups(projection.properties[kind.name])
              if name is not None for p in run]
    single = [(kind, p.name) for kind in kinds for name, run in detail_groups(projection.properties[kind.name])
              if name is None and "detail" in run[0].flags for p in run]
    removals = [f'm.shift_remove("{name}");' for name in paired]
    for kind, name in single:
        removals.append(f"if matches!(node.kind, {rust_pattern(kind, set(), {}, rust_fields(kind, bindings)).replace('(_)', '(..)')}) {{\n"
                        f'    m.shift_remove("{name}");\n}}')
    out.append(
        "/// Removes what the map `RETURN n` shows leaves out. The names of a method's signature and descriptor\n"
        "/// are removed from every kind's map: an annotation's own values may use them.\n"
        "fn remove_details(node: &Node, m: &mut IndexMap<String, Value>) {\n" + indent("\n".join(removals), "    ") + "\n}\n")
    out.append(
        "/// The keys every node of `tag` lists from its record alone, `id` first.\n"
        "#[inline(always)]\n"
        "fn listed_keys(tag: u8) -> &'static [&'static str] {\n    match tag {\n"
        + indent("\n".join(keys), "        ") + "\n        _ => &[],\n    }\n}\n")
    out.append(
        "pub fn node_labels(tag: u8) -> Vec<&'static str> {\n    match tag {\n"
        + "".join(f"        TAG_{kind.constant} => vec![{', '.join(chr(34) + label + chr(34) for label in projection.labels[kind.name])}],\n"
                  for kind in projection.order)
        + "        _ => vec![],\n    }\n}\n")
    by_tags = {}
    for name, selected in projection.names(kinds).items():
        by_tags.setdefault(tuple(kind.constant for kind in selected), []).append(name)
    arms = [f"{' | '.join(chr(34) + name + chr(34) for name in names)} => vec![{', '.join('TAG_' + c for c in constants)}],"
            for constants, names in by_tags.items()]
    out.append(
        "/// Label → set of tags (`nodeTypesByLabel`, case-insensitive). None = unknown label.\n"
        "/// The `Method` label is reported separately via `is_method_label`.\n"
        "pub fn label_tags(label: &str) -> Option<Vec<u8>> {\n    let l = label.to_ascii_lowercase();\n"
        "    Some(match l.as_str() {\n" + indent("\n".join(arms), "        ")
        + '\n        "node" => (0..TAG_COUNT as u8).collect(),\n        _ => return None,\n    })\n}\n')
    out.append(generate_rust_method_projection(projection))
    return "\n".join(out)


def generate_rust_method_projection(projection):
    """What a query sees of a method declaration of the metadata (the `Method` label): the names, and the reads of
    the declaration itself. What the declared-type table answers is read by props.rs, under the names listed here."""
    record, declared = projection.method_record, projection.method_declared
    quoted = lambda names: ", ".join(f'"{name}"' for name in names)  # noqa: E731
    arms = "\n".join(f'"{name}" => {rust_method_part("m", source)},' for name, source in record)
    puts = "\n".join(f'map.insert("{name}".to_string(), {rust_method_part("m", source)});' for name, source in record)
    return (
        "/// The properties of a method declaration, in the order `keys(m)` lists them: the declaration's own, then\n"
        "/// those the declared-type table answers.\n"
        f"pub const METHOD_KEYS: [&str; {len(projection.method)}] = [{quoted(name for name, _ in projection.method)}];\n\n"
        "/// The properties of a method declaration that the declared-type table (`graph.types`) answers, when the\n"
        "/// graph has one for the method.\n"
        f"pub const GENERIC_METHOD_KEYS: [&str; {len(declared)}] = [{quoted(declared)}];\n\n"
        "/// The property `key` of a declaration, by one match on the name: the declaration's own is read here, one\n"
        "/// the declared-type table answers is `declared`'s, and any other name is `other`'s.\n"
        "#[inline(always)]\n"
        "fn method_projected_property(\n    g: &Graph,\n    m: &MethodDesc,\n    key: &str,\n"
        "    declared: impl FnOnce() -> Value,\n    other: impl FnOnce() -> Value,\n) -> Value {\n"
        "    match key {\n" + indent(arms, "        ") + "\n        "
        + " | ".join(f'"{name}"' for name in declared) + " => declared(),\n        _ => other(),\n    }\n}\n\n"
        "/// Adds the declaration's own properties to `map`, in the projection's order.\n"
        "#[inline(always)]\n"
        "fn put_method_record_properties(g: &Graph, m: &MethodDesc, map: &mut IndexMap<String, Value>) {\n"
        + indent(puts, "    ") + "\n}\n")


def kotlin_value(kind, p, bindings):
    """The value of property `p` of a Kotlin `node` of `kind`'s model."""
    if p.source == "null":
        return "null"
    x = kotlin_access(kind, p.field, bindings)
    e = p.field.encoding
    if e == "method":
        return kotlin_method_part(x, p.part)
    if p.part == "first":
        return f"{x}.firstOrNull()"
    if p.part == "text":
        return f"{x}.toString()"
    return {"type": f"{x}.className", "type?": f"{x}?.className"}.get(e, x)


def generate_kotlin_projection(kinds, projection, bindings):
    models = sorted({kind.model for kind in kinds})
    group_classes = {}
    for label in {label for labels in projection.labels.values() for label in labels if projection.shared(label)}:
        model = bindings.rows.get(("groupclass", label))
        if not model:
            raise SchemaError(f"bindings.kotlin.txt: no `groupclass {label} <class>` for the shared label `{label}`")
        group_classes[label] = model
    core = set(models) | set(group_classes.values()) | {"Node", "MethodDescriptor"}
    imports = sorted(f"io.johnsonlee.graphite.core.{name}" for name in core)
    out = [KOTLIN_HEADER.format(also=" and projection.txt", package="io.johnsonlee.graphite.cypher")]
    out.append("\n".join(f"import {name}" for name in imports) + "\n")

    reads, maps, shown = [], [], []
    for kind in projection.order:
        properties = [p for p in projection.properties[kind.name] if p.source != "@declared"]
        arms = [f'"{p.name}" -> {kotlin_value(kind, p, bindings)}' for p in properties if p.name != "*" and p.source != "null"]
        dynamic = next((p for p in properties if p.name == "*"), None)
        arms.append(f"else -> {kotlin_access(kind, dynamic.field, bindings)}[property]" if dynamic is not None else "else -> null")
        if len(arms) == 1 and dynamic is None:
            reads.append(f"is {kind.model} -> null")
        else:
            reads.append(f"is {kind.model} ->\n    when (property) {{\n{indent(chr(10).join(arms), '        ')}\n    }}")

        pairs = ['"id" to node.id.value'] + [f'"{p.name}" to {kotlin_value(kind, p, bindings)}' for p in properties if p.listed]
        joined = ",\n".join(pairs)
        if dynamic is not None:
            entries = kotlin_access(kind, dynamic.field, bindings)
            maps.append(f"is {kind.model} ->\n    mutableMapOf<String, Any?>(\n{indent(joined, '            ')})\n"
                        f"        .also {{ map -> {entries}.forEach {{ (k, v) -> map[k] = v }} }}")
        else:
            maps.append(f"is {kind.model} ->\n    mapOf(\n{indent(joined, '        ')})")

        display = [p for p in properties if p.listed and "detail" not in p.flags]
        order = (bindings.rows.get(("display", kind.name)) or "").split()
        if order:
            if sorted(order) != sorted(p.name for p in display):
                raise SchemaError(f"bindings.kotlin.txt: `display {kind.name}` must order exactly: {' '.join(p.name for p in display)}")
            display = [next(p for p in display if p.name == name) for name in order]
        lines = [f'map["{p.name}"] = {kotlin_value(kind, p, bindings)}' for p in display]
        if dynamic is not None:
            lines.append(f"for ((k, v) in {kotlin_access(kind, dynamic.field, bindings)}) {{\n    map[k] = v\n}}")
        shown.append(f"is {kind.model} -> {{\n{indent(chr(10).join(lines), '    ')}\n}}")

    out.append("/** The property [property] of [node] as its kind's record holds it; null for a name the kind does not have. */\n"
               "internal fun kindProperty(node: Node, property: String): Any? =\n    when (node) {\n"
               + indent("\n".join(reads), "        ") + "\n    }\n")
    out.append("/** The listed properties of [node], `id` first, in the projection's order. */\n"
               "internal fun kindProperties(node: Node): Map<String, Any?> =\n    when (node) {\n"
               + indent("\n".join(maps), "        ") + "\n    }\n")
    out.append("/** Adds to [map] what the map `RETURN n` shows of [node], beyond its id and type. */\n"
               "internal fun putDisplayProperties(node: Node, map: MutableMap<String, Any?>) {\n    when (node) {\n"
               + indent("\n".join(shown), "        ") + "\n    }\n}\n")
    out.append("/** The class name a node answers as its `type` (the `model` lines of node-records.txt). */\n"
               "internal fun kindTypeName(node: Node): String =\n    when (node) {\n"
               + "".join(f'        is {kind.model} -> "{kind.model}"\n' for kind in projection.order) + "    }\n")
    out.append("/** The labels of each kind, in the order `labels(n)` answers them. */\n"
               "internal val KIND_LABELS: List<Pair<Class<out Node>, List<String>>> =\n    listOf(\n"
               + ",\n".join(f"        {kind.model}::class.java to listOf({', '.join(chr(34) + label + chr(34) for label in projection.labels[kind.name])})"
                            for kind in projection.order) + ")\n")
    rows = []
    for name, selected in projection.names(kinds).items():
        if len(selected) == 1:
            rows.append(f'        "{name}" to {selected[0].model}::class.java')
        else:
            label = next(label for label in group_classes
                         if name == label.lower() or name in (n.lower() for n in projection.groups.get(label, [])))
            rows.append(f'        "{name}" to {group_classes[label]}::class.java')
    rows.append('        "node" to Node::class.java')
    out.append("/** Every name a pattern may use for a node, lowercased, with the class it selects. */\n"
               "internal val NODE_TYPES_BY_PATTERN_NAME: Map<String, Class<out Node>> =\n    mapOf(\n" + ",\n".join(rows) + ")\n")
    out.append(generate_kotlin_method_projection(projection))
    return "\n".join(out)


def generate_kotlin_method_projection(projection):
    """As `generate_rust_method_projection`, for the Kotlin engine: a constant per property name, the two lists, and
    the reads of the declaration itself, none of which is ever null."""
    record, declared = projection.method_record, projection.method_declared
    constant = lambda name: f"METHOD_{upper_snake(name)}_PROPERTY"  # noqa: E731
    constants = "\n".join(f'internal const val {constant(name)} = "{name}"' for name, _ in projection.method)
    arms = "\n".join(f"{constant(name)} -> {kotlin_method_part('method', source)}" for name, source in record)
    pairs = ",\n".join(f"{constant(name)} to {kotlin_method_part('method', source)}" for name, source in record)
    listed = lambda names: ",\n".join(f"        {constant(name)}" for name in names)  # noqa: E731
    return (
        constants + "\n\n"
        "/** The properties a method declaration holds itself, in the order `keys(m)` lists them. */\n"
        "internal val METHOD_RECORD_PROPERTIES: List<String> =\n    listOf(\n" + listed(name for name, _ in record) + ")\n\n"
        "/** The properties of a method declaration that the declared-type table answers, after its own. */\n"
        "internal val METHOD_DECLARED_PROPERTIES: List<String> =\n    listOf(\n" + listed(declared) + ")\n\n"
        "/** The property [property] of the declaration itself, which is never null; null for a name it does not hold. */\n"
        "internal fun methodRecordProperty(method: MethodDescriptor, property: String): Any? =\n    when (property) {\n"
        + indent(arms, "        ") + "\n        else -> null\n    }\n\n"
        "/** The declaration's own properties, in the projection's order, for the caller to add to. */\n"
        "internal fun methodRecordProperties(method: MethodDescriptor): MutableMap<String, Any?> =\n    linkedMapOf(\n"
        + indent(pairs, "        ") + ")\n")


# ---------------------------------------------------------------------------------------------------------------
# The Graph IR importer (bindings.ir.txt)
# ---------------------------------------------------------------------------------------------------------------

IR_READ = {
    "i32": "{m}.{x}", "i64": "{m}.{x}", "f32": "{m}.{x}", "f64": "{m}.{x}", "bool": "{m}.{x}",
    "sid": "r.string({m}.{x})", "type": "r.type({m}.{x})",
    "sid?": "if ({m}.has{X}()) r.string({m}.{x}) else null", "type?": "if ({m}.has{X}()) r.type({m}.{x}) else null",
    "i32?": "if ({m}.has{X}()) {m}.{x} else null", "i32?min": "if ({m}.has{X}()) {m}.{x} else null",
    "id?": "if ({m}.has{X}()) r.reference({m}.{x}) else null", "ids": "{m}.{x}List.map(r::reference)",
    "method": "r.method({m}.{x})", "value": "r.value({m}.{x})", "values": "{m}.{x}List.map(r::value)",
    "pairs": "{m}.{x}List.associate {{ it.name to r.value(it.value) }}",
}
IR_INLINE = {"sid": "{m}.{x}", "sid?": "if ({m}.has{X}()) {m}.{x} else null"}
# A field the IR does not carry can only be one the model may leave out.
IR_ABSENT = {"sid?", "type?", "i32?", "i32?min", "id?"}


def generate_kotlin_ir(kinds, kotlin_bindings, ir):
    carried = [kind for kind in kinds if not ir.has("absent", kind)]
    models = sorted({kind.model for kind in carried})
    imports = sorted([f"io.johnsonlee.graphite.core.{name}" for name in models + ["FieldDescriptor", "Node", "NodeId"]]
                     + ["io.johnsonlee.graphite.ir.v1.Node as IrNode"])
    out = [KOTLIN_HEADER.format(also=" and bindings.ir.txt", package="io.johnsonlee.graphite.ir")]
    out.append("\n".join(f"import {name}" for name in imports) + "\n")
    branches = []
    for kind in kinds:
        message = ir.get("message", kind)
        if (message is None) == (kind in carried):
            raise SchemaError(
                f"bindings.ir.txt: {kind.name} needs exactly one of `message {kind.name} <oneof field>` and "
                f"`absent {kind.name}`; whether the Graph IR carries a kind of the schema is stated, not left out")
        if message is None:
            continue
        case = upper_snake(camel(message))
        accessor = f"`{camel(message)}`" if camel(message) in KOTLIN_KEYWORDS else camel(message)
        values = {}
        for field in kind.fields:
            if ir.has("absent", kind, field):
                if field.encoding not in IR_ABSENT:
                    raise SchemaError(
                        f"bindings.ir.txt: `absent {kind.name}.{field.name}`: a `{field.encoding}` field cannot be left out")
                values[field.name] = "null"
                continue
            path = ir.get("field", kind, field) or field.name
            inline = path.endswith(" inline")
            path = path.split()[0]
            owner, _, leaf = path.rpartition(".")
            m = "m" + "".join("." + camel(part) for part in owner.split(".") if part)
            table = IR_INLINE if inline else IR_READ
            if field.encoding not in table:
                raise SchemaError(f"the IR importer has no `{field.encoding}`{' inline' if inline else ''} ({field.name}); add it to generate.py")
            x = camel(leaf)
            values[field.name] = table[field.encoding].format(m=m, x=x, X=x[0].upper() + x[1:])
        build = kotlin_construct(kind, kotlin_bindings, values)
        if values:
            branches.append(f"IrNode.KindCase.{case} ->\n    n.{accessor}.let {{ m ->\n        {build}\n    }}")
        else:
            branches.append(f"IrNode.KindCase.{case} -> {build}")
    out.append(
        "/** What the generated mapping needs of the stream it reads: its string table, its node ids, its nested messages. */\n"
        "internal interface IrNodeReader {\n    fun string(id: Int): String\n\n"
        "    fun type(type: io.johnsonlee.graphite.ir.v1.TypeRef): io.johnsonlee.graphite.core.TypeDescriptor\n\n"
        "    fun method(method: io.johnsonlee.graphite.ir.v1.MethodRef): io.johnsonlee.graphite.core.MethodDescriptor\n\n"
        "    fun value(value: io.johnsonlee.graphite.ir.v1.Value): Any?\n\n    fun reference(id: Int): NodeId\n}\n")
    out.append(
        "/** The node of the model that IR node [n] describes, with the graph id [id]: every kind the IR carries has a branch. */\n"
        "internal fun readIrNode(n: IrNode, id: NodeId, r: IrNodeReader): Node =\n    when (n.kindCase) {\n"
        + indent("\n".join(branches), "        ")
        + '\n        IrNode.KindCase.KIND_NOT_SET -> throw IrFormatException("IR node ${n.id} has no kind")\n    }\n')
    return "\n".join(out)




# ---------------------------------------------------------------------------------------------------------------
# The edge label (edge-labels.txt): families, kinds, relationship type names, the two bit layouts.

LAYOUT_KEYS = ("family_bits", "kind_shift", "kind_bits", "virtual_bit", "dynamic_bit")


class EdgeFamily:
    def __init__(self, number, name, names):
        self.number, self.name, self.type_name, self.names = number, name, names[0], names
        self.enum, self.kinds, self.kind_types, self.ir_what, self.in_interchange = None, [], [], None, True


def parse_edges(text):
    """The layouts by node format and the families in number order."""
    where = "edge-labels.txt"
    layouts, families = {}, {}
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        head, *rest = line.split()
        if head == "layout":
            values = dict(word.split("=", 1) for word in rest[1:] if "=" in word)
            if tuple(values) != LAYOUT_KEYS:
                raise SchemaError(f"{where}: `{line}`: a layout is `layout <format> " + " ".join(k + "=<n>" for k in LAYOUT_KEYS) + "`")
            layouts[int(rest[0])] = {key: int(value) for key, value in values.items()}
        elif head == "family":
            if len(rest) < 3 or rest[1] in families or rest[0] != str(len(families)):
                raise SchemaError(f"{where}: `{line}`: families are stated once, numbered from 0 in order")
            families[rest[1]] = EdgeFamily(int(rest[0]), rest[1], rest[2:])
        elif head in ("kinds", "ir", "absent") and rest and rest[-1 if head == "absent" else 0] in families:
            family = families[rest[-1 if head == "absent" else 0]]
            if head == "kinds":
                family.enum = rest[1]
                pairs = [word.partition("=") for word in rest[2:]]
                family.kinds = [kind for kind, _, _ in pairs]
                family.kind_types = [own for _, _, own in pairs if own]
                if family.kind_types and len(family.kind_types) != len(family.kinds):
                    raise SchemaError(f"{where}: `{line}`: either every kind has a relationship type of its own or none has")
            elif head == "ir":
                family.ir_what = " ".join(rest[1:])
            elif rest[:-1] == ["interchange"]:
                family.in_interchange = False
            else:
                raise SchemaError(f"{where}: `{line}`: the one boundary that can leave a family out is `interchange`")
        else:
            raise SchemaError(f"{where}: not a line of the edge definition: `{line}`")

    ordered = list(families.values())
    if not ordered or set(layouts) != {2, 3}:
        raise SchemaError(f"{where}: needs its families and the layouts of node formats 2 and 3")
    names = [name.upper() for family in ordered for name in family.names + family.kind_types]
    if len(set(names)) != len(names):
        raise SchemaError(f"{where}: a relationship type name is used twice")
    for family in ordered:
        if bool(family.kinds) != bool(family.ir_what):
            raise SchemaError(f"{where}: {family.name}: a family with kinds has an `ir {family.name} <what>` line, and only such a family")
        if len(family.kinds) > 1 << min(layout["kind_bits"] for layout in layouts.values()):
            raise SchemaError(f"{where}: the label has no room for the {len(family.kinds)} kinds of {family.name}")
    v2, v3 = layouts[2], layouts[3]
    if v2["kind_bits"] != v3["kind_bits"] or v3["virtual_bit"] != v3["kind_shift"] or len(ordered) > 1 << v3["family_bits"]:
        raise SchemaError(
            f"{where}: the JVM codec has one kind mask for both layouts and reads a format-3 call's virtual flag at the "
            "kind shift, and a family needs a number the format-3 family bits hold; a definition that differs needs "
            "constants of its own in generate.py")
    return layouts, ordered


def rust_array(name, values, visibility="pub"):
    return f"{visibility} const {name}: [&str; {len(values)}] = [" + ", ".join(f'"{v}"' for v in values) + "];"


def generate_rust_edges(layouts, families):
    out = ["// Generated by backend/storage/schema/generate.py from edge-labels.txt. Do not edit: change the\n"
           "// schema and run the generator. Included by graph.rs, whose `Edge` reads a label with them.\n"]
    for family in families:
        if family.kinds:
            out.append(f"/// The kinds of a {family.name} edge, by their number in the label.")
            out.append(rust_array(f"{family.type_name}_KINDS", family.kinds))
        if family.kind_types:
            out.append(f"/// The relationship type of each {family.name} kind.")
            out.append(rust_array(f"{family.type_name}_REL_TYPES", family.kind_types))
    # The last family has no constant: `Edge::family` reads every other number as it (see the schema's note on legacy labels).
    out.append(f"// The label's layout. Any other family number reads as {families[-1].name}.")
    constants = [(f"EDGE_FAMILY_{family.type_name}", str(family.number)) for family in families[:-1]]
    for version, layout in sorted(layouts.items()):
        constants += [
            (f"V{version}_EDGE_FAMILY_MASK", hex((1 << layout["family_bits"]) - 1)),
            (f"V{version}_EDGE_KIND_SHIFT", str(layout["kind_shift"])),
            (f"V{version}_CALL_VIRTUAL_BIT", str(layout["virtual_bit"])),
            (f"V{version}_CALL_DYNAMIC_BIT", str(layout["dynamic_bit"])),
        ]
    constants.append(("EDGE_KIND_MASK", "0x" + format((1 << layouts[3]["kind_bits"]) - 1, "X")))
    out += [f"pub(crate) const {name}: u8 = {value};" for name, value in constants]
    carried = [family for family in families if family.kinds and family.in_interchange]
    out.append("/// The families the JSON interchange names an edge's kind in, with their numbers in the label.")
    out.append(
        f"pub(crate) const INTERCHANGE_EDGE_KINDS: [(u8, &[&str]); {len(carried)}] = ["
        + ", ".join(f"({family.number}, &{family.type_name}_KINDS)" for family in carried) + "];")
    return "\n".join(out) + "\n"


def generate_rust_rel_types(families):
    names = [name for family in families for name in family.names + family.kind_types]
    return ("\n// From edge-labels.txt.\n\n"
            "/// Every name a relationship pattern may use for an edge: each family's type, its aliases and its kinds' own types.\n"
            + rust_array("REL_TYPE_NAMES", names, "pub(super)") + "\n")


def generate_kotlin_ir_edge_kinds(families):
    """The importer's reading of each IR kind enum as the model's enum of the same name, kind by kind."""
    out = ["\n// From edge-labels.txt: each family's kinds, named alike in the Graph IR and in the model.\n"]
    for family in families:
        if not family.kinds:
            continue
        wire, model = f"io.johnsonlee.graphite.ir.v1.{family.enum}", f"io.johnsonlee.graphite.core.{family.enum}"
        arms = [f"{wire}.{kind} -> {model}.{kind}" for kind in family.kinds]
        arms.append(f"{wire}.{upper_snake(family.enum)}_UNSPECIFIED,\n{wire}.UNRECOGNIZED -> "
                    f'throw IrFormatException("IR {family.ir_what} has no kind")')
        function = family.enum[0].lower() + family.enum[1:]
        out.append(f"/** The model's kind for a wire kind; an unspecified or unknown wire value is an error. */\n"
                   f"internal fun {function}(k: {wire}): {model} =\n    when (k) {{\n"
                   + indent("\n".join(arms), "        ") + "\n    }\n")
    return "\n".join(out)


def generate_kotlin_edges(layouts, families):
    v2, v3 = layouts[2], layouts[3]
    constants = [(f"EDGE_FAMILY_{family.type_name}", str(family.number)) for family in families]
    constants += [
        ("V2_EDGE_FAMILY_MASK", hex((1 << v2["family_bits"]) - 1)),
        ("V3_EDGE_FAMILY_MASK", hex((1 << v3["family_bits"]) - 1)),
        ("EDGE_KIND_MASK", "0x" + format((1 << v3["kind_bits"]) - 1, "X")),
        ("V2_EDGE_KIND_SHIFT", str(v2["kind_shift"])),
        ("V3_EDGE_KIND_SHIFT", str(v3["kind_shift"])),
        ("CALL_EDGE_DYNAMIC_SHIFT", str(v3["dynamic_bit"])),
        ("CALL_EDGE_VIRTUAL_SHIFT_V2", str(v2["virtual_bit"])),
        ("CALL_EDGE_DYNAMIC_SHIFT_V2", str(v2["dynamic_bit"])),
    ]
    return ("// Generated by backend/storage/schema/generate.py from edge-labels.txt. Do not edit: change the schema and run the\n"
            "// generator. CI fails when this file is not what the generator writes.\n"
            "package io.johnsonlee.graphite.webgraph\n\n"
            "// The edge label of graph.labels: the family in the low bits, then the kind or a call's flags. A format-3 call keeps\n"
            "// its virtual flag at the kind shift.\n"
            + "\n".join(f"internal const val {name} = {value}" for name, value in constants) + "\n")


# The fact definitions a graph provides from its own metadata (fact-definitions.txt).

FACT_RECORD_REF = "record_ref"
FACT_TYPES = ("bool", "int32", "int64", "float32", "float64", "string", "enum_ref", "node", "value", FACT_RECORD_REF)
FACT_FLAGS = ("repeated", "ordered", "unique", "required", "key")
# detekt's StringLiteralDuplication threshold: a literal this many times in one Kotlin file is a finding.
KOTLIN_LITERAL_REPEATS = 3


class FactDefinition:
    def __init__(self, namespace, name, version):
        self.namespace, self.name, self.version, self.roles = namespace, name, version, []
        # A stored definition is one a writer puts in a graph's inventory: it is not derived by a reader.
        self.stored = False
        # A specialized definition is read through an access of its own (projection.txt), one record at a time: it
        # is neither stored as a family nor built as one.
        self.specialized = False
        # `derive` lines: (role, source role, {source value: role value}), a role both readers compute from another
        # role's value by one stated table.
        self.derivations = []

    @property
    def constant(self):
        return self.name.replace("-", "_").upper()

    @property
    def text(self):
        return f"{self.namespace}:{self.name}@{self.version}"


def fact_reference_target(definitions, stated, where, line):
    """The definition a record reference role names: one stated earlier in the file, other than the role's own, that has
    a key role, since a reference is the key of the record it refers to."""
    identity = tuple(stated[:2]) + (int(stated[2]),) if len(stated) == 3 and stated[2].isdigit() else None
    for d in definitions[:-1]:
        if (d.namespace, d.name, d.version) == identity and any("key" in role[2] for role in d.roles):
            return d
    raise SchemaError(f"{where}: `{line}`: a record reference names an earlier definition that has a key")


def fact_derivation(definition, words, where, line):
    """A `derive <role> <source> <value>=<value>...` line: both readers compute `role` from `source`'s value by this
    one table. `role` is a single string role the definition has stated and `source` a name the reader supplies; each
    source value is mapped once."""
    single = {name for name, kind, flags, _ in definition.roles if kind == "string" and "repeated" not in flags}
    pairs = [word.partition("=") for word in words[2:]]
    values = [source for source, _, _ in pairs]
    if (words[0] not in single or words[0] in [d[0] for d in definition.derivations]
            or not re.fullmatch(r"[a-z][a-z0-9_]*", words[1])
            or not all(separator and source and value for source, separator, value in pairs)
            or len(set(values)) != len(values)):
        raise SchemaError(
            f"{where}: `{line}`: a derivation computes a single string role of the definition and maps each value once")
    return words[0], words[1], {source: value for source, _, value in pairs}


def parse_fact_definitions(text):
    where = "fact-definitions.txt"
    definitions = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        head, *rest = line.split()
        if head == "definition" and len(rest) == 3 and rest[2].isdigit() and 0 < int(rest[2]) < 1 << 31:
            definitions.append(FactDefinition(rest[0], rest[1], int(rest[2])))
        elif (head in ("stored", "specialized") and not rest and definitions and not definitions[-1].roles
              and not definitions[-1].stored and not definitions[-1].specialized):
            setattr(definitions[-1], head, True)
        elif head == "role" and definitions and len(rest) >= 2 and rest[1] in FACT_TYPES:
            # A record reference names its target definition after its type: `role r record_ref <ns> <name> <version>`.
            target, stated = None, rest[2:]
            if rest[1] == FACT_RECORD_REF:
                target, stated = fact_reference_target(definitions, rest[2:5], where, line), rest[5:]
            flags = set(stated)
            if not flags <= set(FACT_FLAGS):
                raise SchemaError(f"{where}: not a line of a fact definition: `{line}`")
            if len(flags) != len(stated) or rest[0] in [role[0] for role in definitions[-1].roles]:
                raise SchemaError(f"{where}: `{line}`: a role and each of its flags is stated once")
            if "key" in flags and ("required" not in flags or "repeated" in flags):
                raise SchemaError(f"{where}: `{line}`: a key is required and not repeated")
            if flags & {"ordered", "unique"} and "repeated" not in flags:
                raise SchemaError(f"{where}: `{line}`: only a repeated role is ordered or unique")
            if target is not None and "key" in flags:
                raise SchemaError(f"{where}: `{line}`: a record reference is not a key")
            definitions[-1].roles.append((rest[0], rest[1], flags, target))
        elif head == "derive" and definitions and len(rest) >= 3:
            definitions[-1].derivations.append(fact_derivation(definitions[-1], rest, where, line))
        else:
            raise SchemaError(f"{where}: not a line of a fact definition: `{line}`")
    identities = [(d.namespace, d.name, d.version) for d in definitions]
    constants = [d.constant for d in definitions]
    if len(set(identities)) != len(identities) or len(set(constants)) != len(constants) or not all(d.roles for d in definitions):
        raise SchemaError(f"{where}: a definition is stated once, under a name of its own, and has a role")
    return definitions


def generate_rust_fact_definitions(definitions):
    out = ["// Generated by backend/storage/schema/generate.py from fact-definitions.txt. Do not edit: change the\n"
           "// schema and run the generator. Included by facts.rs.\n"]
    for d in definitions:
        out.append(f"/// The identity of `{d.text}`.")
        out.append(f'pub const {d.constant}: Identity<\'static> = ("{d.namespace}", "{d.name}", {d.version});')
        out.append(f"/// The roles of `{d.text}`, in order.")
        out.append(f"pub(crate) fn {d.constant.lower()}_roles() -> Vec<wire::FactRole> {{\n    vec![")
        for name, kind, flags, target in d.roles:
            variant = "".join(part.capitalize() for part in kind.split("_"))
            # The identity a reference role refers to, spelled from the target's own constant.
            names = ("None" if target is None else
                     f"Some(wire::FactIdentity {{\n                namespace: {target.constant}.0.into(),\n"
                     f"                name: {target.constant}.1.into(),\n                version: {target.constant}.2,\n"
                     "            })")
            out.append("        wire::FactRole {\n"
                       f'            name: "{name}".into(),\n'
                       f"            r#type: wire::FactType::{variant} as i32,\n"
                       + "".join(f"            is_{flag}: {str(flag in flags).lower()},\n" for flag in FACT_FLAGS)
                       + f"            target: {names},\n"
                       + "        },")
        out.append("    ]\n}")
        for role, source, table in d.derivations:
            out.append(f"/// `{role}` of `{d.text}` for a `{source}`, or `None` for one the definition does not map.")
            out.append(f"pub(crate) fn {d.constant.lower()}_{role}({source}: &str) -> Option<&'static str> {{\n"
                       f"    Some(match {source} {{\n"
                       + "".join(f'        "{key}" => "{value}",\n' for key, value in table.items())
                       + "        _ => return None,\n    })\n}")
    out.append("/// The roles of a definition this file states, or `None` for an identity it does not: what a reader needs to\n"
               "/// name the key of a record another record refers to, without building the family.")
    out.append("pub(crate) fn definition_roles(id: Identity<'_>) -> Option<Vec<wire::FactRole>> {")
    for d in definitions:
        out.append(f"    if id == {d.constant} {{\n        return Some({d.constant.lower()}_roles());\n    }}")
    out.append("    None\n}")
    out.append("/// Every definition a reader derives from a graph's metadata: none of them is stored as a family.")
    derived = [d for d in definitions if not d.stored and not d.specialized]
    out.append(f"pub(crate) const DERIVED_DEFINITIONS: [Identity<'static>; {len(derived)}] = ["
               + ", ".join(d.constant for d in derived) + "];")
    specialized = [d for d in definitions if d.specialized]
    out.append("/// Every definition read through an access of its own, one record at a time: none of them is stored as a\n"
               "/// family, and none is built as one.")
    out.append(f"pub(crate) const SPECIALIZED_DEFINITIONS: [Identity<'static>; {len(specialized)}] = ["
               + ", ".join(d.constant for d in specialized) + "];")
    return "\n".join(out) + "\n"


def generate_kotlin_fact_definitions(definitions):
    out = ["// Generated by backend/storage/schema/generate.py from fact-definitions.txt. Do not edit: change the schema and run the\n"
           "// generator. CI fails when this file is not what the generator writes.\n"
           "package io.johnsonlee.graphite.ir\n\n"
           "import io.johnsonlee.graphite.ir.v1.FactIdentity\n"
           "import io.johnsonlee.graphite.ir.v1.FactRole\n"
           "import io.johnsonlee.graphite.ir.v1.FactType\n"]
    namespaces = {}
    for d in definitions:
        namespaces.setdefault(d.namespace, "NAMESPACE_" + re.sub(r"\W", "_", d.namespace).upper())
    out += [f'private const val {constant} = "{namespace}"\n' for namespace, constant in namespaces.items()]
    # A role name several definitions share is spelled once, as the namespace is: the lint counts a literal's repeats.
    uses = collections.Counter(role[0] for d in definitions for role in d.roles)
    shared = {name: "ROLE_" + name.upper() for name, count in uses.items() if count >= KOTLIN_LITERAL_REPEATS}
    out += [f'private const val {constant} = "{name}"\n' for name, constant in shared.items()]
    for d in definitions:
        out.append(f"/** The identity of `{d.text}`. */\n"
                   f"internal val {d.constant}_IDENTITY: FactIdentity =\n"
                   f'    FactIdentity.newBuilder().setNamespace({namespaces[d.namespace]}).setName("{d.name}")'
                   f".setVersion({d.version}).build()\n")
        roles = []
        for name, kind, flags, target in d.roles:
            spelled = shared.get(name, f'"{name}"')
            setters = [f".setName({spelled})", f".setType(FactType.FACT_TYPE_{kind.upper()})"]
            setters += [f".setIs{flag.capitalize()}(true)" for flag in FACT_FLAGS if flag in flags]
            if target is not None:
                setters.append(f".setTarget({target.constant}_IDENTITY)")
            roles.append("        FactRole.newBuilder()\n" + "".join(f"            {s}\n" for s in setters) + "            .build()")
        out.append(f"/** The roles of `{d.text}`, in order. */\n"
                   f"internal val {d.constant}_ROLES: List<FactRole> =\n    listOf(\n" + ",\n".join(roles) + ")\n")
        for role, source, table in d.derivations:
            # Grouped by result, each spelled once: the lint counts a literal's repeats within the file.
            grouped = {}
            for key, value in table.items():
                grouped.setdefault(value, []).append(key)
            out.append(f"/** `{role}` of `{d.text}` by its `{source}`; a `{source}` that is no key is one the definition does not map. */\n"
                       f"internal val {d.constant}_{role.upper()}: Map<String, String> =\n    listOf(\n"
                       + ",\n".join(f'        "{value}" to listOf({", ".join(chr(34) + key + chr(34) for key in keys)})'
                                    for value, keys in grouped.items())
                       + ")\n        .flatMap { (result, sources) -> sources.map { it to result } }\n        .toMap()\n")
    out.append("/** Every definition a reader derives from a graph's metadata: none of them is stored as a family. */\n"
               "internal val DERIVED_IDENTITIES: Set<FactIdentity> =\n    setOf(\n"
               + ",\n".join(f"        {d.constant}_IDENTITY" for d in definitions if not d.stored and not d.specialized)
               + ")\n")
    out.append("/**\n * Every definition read through an access of its own, one record at a time: none of them is stored as a"
               " family, and\n * none is built as one.\n */\n"
               "internal val SPECIALIZED_IDENTITIES: Set<FactIdentity> =\n    setOf(\n"
               + ",\n".join(f"        {d.constant}_IDENTITY" for d in definitions if d.specialized) + ")\n")
    out.append("/**\n * The roles of every definition this file states, by identity: what a reader needs to name the key of a record"
               " another\n * record refers to, without building the family.\n */\n"
               "internal val DEFINITION_ROLES: Map<FactIdentity, List<FactRole>> =\n    mapOf(\n"
               + ",\n".join(f"        {d.constant}_IDENTITY to {d.constant}_ROLES" for d in definitions) + ")\n")
    return "\n".join(out)


def read(name):
    with open(os.path.join(HERE, name), encoding="utf-8") as f:
        return f.read()


def generate(schema, files, kotlin, rust, projection=None, ir=None, edge_labels=None, facts=None, *, verify_native=False):
    """The generated files, by repository path, for the input texts (the projection, the IR bindings, the edge
    labels and the fact definitions as in the tree when not given)."""
    layouts, families = parse_edges(read("edge-labels.txt") if edge_labels is None else edge_labels)
    definitions = parse_fact_definitions(read("fact-definitions.txt") if facts is None else facts)
    kinds = parse_schema(schema)
    try:
        registry = field_registry.Registry(read("field-ids.txt"))
        registry.check_history()
        # The evolution rehearsal generates hypothetical native codecs. Only
        # codecs submitted for verification must match the registered layout.
        if verify_native:
            registry.check_layout(kinds, layouts, families, schema)
        rust_ids, kotlin_ids = registry.render()
    except ValueError as error:
        raise SchemaError(str(error)) from error
    required = parse_required(files)
    kotlin_bindings = Bindings(
        kotlin, "bindings.kotlin.txt", kinds, {"access", "construct", "sidecar", "display", "groupclass"}, free={"groupclass"})
    rust_bindings = Bindings(rust, "bindings.rust.txt", kinds, {"rename", "carried", "interchange", "bounded"})
    ir_bindings = Bindings(
        read("bindings.ir.txt") if ir is None else ir, "bindings.ir.txt", kinds, {"message", "field", "absent"})
    projected = parse_projection(read("projection.txt") if projection is None else projection, kinds, definitions)
    return {
        WEBGRAPH: generate_webgraph(kinds, required, kotlin_bindings),
        RUST_FIELD_IDS: rust_ids,
        KOTLIN_FIELD_IDS: kotlin_ids,
        SPILL: generate_spill(kinds, kotlin_bindings),
        RUST: generate_rust(kinds, required, rust_bindings),
        RUST_INTERCHANGE: generate_rust_interchange(kinds, rust_bindings),
        RUST_PROJECTION: generate_rust_projection(kinds, projected, rust_bindings) + generate_rust_rel_types(families),
        KOTLIN_PROJECTION: generate_kotlin_projection(kinds, projected, kotlin_bindings),
        KOTLIN_IR: generate_kotlin_ir(kinds, kotlin_bindings, ir_bindings) + generate_kotlin_ir_edge_kinds(families),
        RUST_EDGES: generate_rust_edges(layouts, families),
        KOTLIN_EDGES: generate_kotlin_edges(layouts, families),
        RUST_FACTS: generate_rust_fact_definitions(definitions),
        KOTLIN_FACTS: generate_kotlin_fact_definitions(definitions),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--check", action="store_true", help="fail when a generated file is stale")
    args = parser.parse_args()
    try:
        outputs = generate(
            read("node-records.txt"), read("graph-files.txt"), read("bindings.kotlin.txt"), read("bindings.rust.txt"),
            verify_native=args.check)
    except SchemaError as error:
        sys.exit(f"generate.py: {error}")
    stale = []
    for path, text in outputs.items():
        target = os.path.join(ROOT, path)
        current = open(target, encoding="utf-8").read() if os.path.exists(target) else None
        if current == text:
            continue
        stale.append(path)
        if not args.check:
            with open(target, "w", encoding="utf-8") as f:
                f.write(text)
    if args.check and stale:
        sys.exit("generate.py: not what the schema generates (run backend/storage/schema/generate.py):\n  "
                 + "\n  ".join(stale))
    print(f"generate.py: {len(outputs)} files, {len(stale)} {'stale' if args.check else 'written'}")


if __name__ == "__main__":
    main()
