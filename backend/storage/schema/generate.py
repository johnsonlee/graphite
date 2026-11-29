#!/usr/bin/env python3
"""Generates every codec of the node record, in both languages, from its one definition.

    generate.py            write the generated files
    generate.py --check    fail when a generated file is not what this would write

Inputs, all in this directory:

    node-records.txt       the record: kinds, fields, encodings (the definition)
    graph-files.txt        the files every graph writer produces
    bindings.kotlin.txt    where the Kotlin model does not follow the schema's names
    bindings.rust.txt      where the Rust model does not follow the schema's names

Outputs:

    frontend/jvm/webgraph/.../GeneratedNodeRecords.kt   graph.nodedata: tag, strings, writer, reader;
                                                        the required-file list
    frontend/jvm/core/.../GeneratedNodeSpill.kt         the build spill: writer, reader
    backend/storage/src/schema_generated.rs             tags, the reader, the fixed-offset string
                                                        fields, the required-file list
    backend/storage/src/interchange_generated.rs        the JSON importer's writer

A field added to a `kind` line reaches all of them at the next run. What stays written by
hand is each language's model (the Kotlin node classes, Rust's `NodeKind` and `InputNode`),
and the generated code names the field there, so a model that has not taken it does not
compile. A field whose model name is not the schema's is one line in a bindings file.

The generated text is plain code, shaped like the codecs it replaced: one function per kind,
the same reads and writes in the same order.
"""
import argparse
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", ".."))

WEBGRAPH = "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/GeneratedNodeRecords.kt"
SPILL = "frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/graph/GeneratedNodeSpill.kt"
RUST = "backend/storage/src/schema_generated.rs"
RUST_INTERCHANGE = "backend/storage/src/interchange_generated.rs"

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
    for number, line in enumerate(text.splitlines(), 1):
        words = line.split("#")[0].split()
        if not words or words[0] not in ("kind", "model", "carried"):
            continue
        where = f"node-records.txt:{number}"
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
    return [kinds[tag] for tag in sorted(kinds)]


def parse_required(text):
    files = [line.split()[1] for line in text.splitlines() if line.startswith("required ")]
    if not files or len(set(files)) != len(files):
        raise SchemaError("graph-files.txt: expected distinct `required <file>` lines")
    return files


class Bindings:
    """`<verb> <Kind>.<field> <text>` and `<verb> <Kind> <text>` rows of a bindings file."""

    def __init__(self, text, name, kinds, verbs):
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
    "sid": "dos.writeInt(strings.indexOf({v}))",
    "type": "dos.writeInt(strings.indexOf({v}.className))",
    "sid?": "{v}.let { dos.writeBoolean(it != null); if (it != null) dos.writeInt(strings.indexOf(it)) }",
    "type?": "{v}.let { dos.writeBoolean(it != null); if (it != null) dos.writeInt(strings.indexOf(it.className)) }",
    "i32?": "dos.writeInt({v} ?: -1)",
    "id?": "dos.writeInt({v}?.value ?: -1)",
    "ids": "{v}.let { ids -> dos.writeInt(ids.size); for (id in ids) dos.writeInt(id.value) }",
    "method": "writeGraphMethodDescriptor(dos, {v}, strings)",
    "value": "writeGraphValue(dos, {v}, strings)",
    "values": "{v}.let { values -> dos.writeInt(values.size); for (value in values) writeGraphValue(dos, value, strings) }",
    "pairs": "{v}.let { pairs ->\n    dos.writeInt(pairs.size)\n    for ((key, value) in pairs) {\n"
             "        dos.writeInt(strings.indexOf(key))\n        writeGraphValue(dos, value, strings)\n    }\n}",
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
@file:Suppress("MaxLineLength", "CyclomaticComplexMethod", "LongMethod", "TooManyFunctions", "LongParameterList")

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
        functions.append(f"private fun read{kind.model}({signature}): {kind.model} {{\n{indent(body, '    ')}\n}}")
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

def read(name):
    with open(os.path.join(HERE, name), encoding="utf-8") as f:
        return f.read()


def generate(schema, files, kotlin, rust):
    """The generated files, by repository path, for the four input texts."""
    kinds = parse_schema(schema)
    required = parse_required(files)
    kotlin_bindings = Bindings(kotlin, "bindings.kotlin.txt", kinds, {"access", "construct", "sidecar"})
    rust_bindings = Bindings(rust, "bindings.rust.txt", kinds, {"rename", "carried", "interchange", "bounded"})
    return {
        WEBGRAPH: generate_webgraph(kinds, required, kotlin_bindings),
        SPILL: generate_spill(kinds, kotlin_bindings),
        RUST: generate_rust(kinds, required, rust_bindings),
        RUST_INTERCHANGE: generate_rust_interchange(kinds, rust_bindings),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--check", action="store_true", help="fail when a generated file is stale")
    args = parser.parse_args()
    try:
        outputs = generate(
            read("node-records.txt"), read("graph-files.txt"), read("bindings.kotlin.txt"), read("bindings.rust.txt"))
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
