"""Physical tagged literals shared by legacy graph nodes, metadata and their portable list tree."""

import json
from pathlib import Path

HEADER = "// Generated from schema/legacy-values.json by schema/generate_legacy_nodes.py."
VARIANTS = json.loads(Path(__file__).with_name("legacy-values.json").read_text())
NUMBERS = {"i32": ("Int", 4), "i64": ("Long", 8), "f32": ("Float", 4), "f64": ("Double", 8), "bool": ("Boolean", 1)}


def literal_tree():
    leaves = {}
    for v in VARIANTS:
        if v["payload"] == "enum-reference":
            leaves[v["leaf"]] = {"kind": "record", "fields": {
                key: {"required": True, "value_type": {"kind": "string"}} for key in ("enum_class", "enum_name")}}
        elif "leaf" in v:
            leaves[v["leaf"]] = {"kind": v["payload"]}
    return {"kind": "list_tree", "variants": leaves}


def rust_values():
    lines = [HEADER, "use super::*;", "", "pub(super) fn read(c: &mut Cursor<'_>, version: u8, depth: usize) -> Result<AnyValue, Truncated> {", "    Ok(match c.u8()? {"]
    checks = []
    for v in VARIANTS:
        tag, ty = v["tag"], v["payload"]
        if ty in NUMBERS:
            case = "Bool" if ty == "bool" else NUMBERS[ty][0]
            expr = f"AnyValue::{case}(c.{ty}()?)"
            check = f"frame.cursor.skip({NUMBERS[ty][1]})?"
        elif ty == "string":
            expr, check = "AnyValue::Str(c.u32()?)", "frame.string_id()?"
        elif ty == "null":
            expr, check = "AnyValue::Null", "{}"
        elif ty == "enum-reference":
            expr = "AnyValue::EnumRef {\n            enum_class: c.u32()?,\n            enum_name: c.u32()?,\n        }"
            check = "frame.string_ids(2)?"
        elif ty == "list":
            since = v["since"]
            expr = ("{\n" + f"            if version < {since} || depth >= MAX_VALUE_LIST_DEPTH {{\n"
                    "                return Err(Truncated(c.position() - 1));\n            }\n"
                    "            AnyValue::List(read_list(c, 1, |c| read(c, version, depth + 1))?)\n        }")
            check = ("{\n" + f"                if frame.version < {since} || depth >= MAX_VALUE_LIST_DEPTH {{\n"
                     '                    return Err(frame.invalid("unsupported value list version or nesting depth"));\n'
                     "                }\n                frame.values(depth + 1)?;\n            }")
        else:
            raise ValueError(f"unknown legacy literal payload {ty}")
        lines.append(f"        {tag} => {expr}" + ("" if ty == "list" else ","))
        checks.append(f"            {tag} => {check}" + ("" if ty in ("null", "list") else ","))
    lines += ["        _ => AnyValue::Str(c.u32()?), // Historical reader fallback.", "    })", "}", "",
              "impl<const CHECK_REFERENCES: bool> NodeFrame<'_, CHECK_REFERENCES> {",
              "    pub(super) fn value(&mut self, depth: usize) -> Result<(), NodeDecodeError> {",
              "        match self.cursor.u8()? {"]
    lines += [line.replace("frame.", "self.") for line in checks]
    lines += ['            _ if self.legacy => self.string_id()?,', '            _ => return Err(self.invalid("unknown value tag")),', "        }", "        Ok(())", "    }", "}"]
    lines += ["", "#[rustfmt::skip]", "impl AnyValue {", "    pub(crate) fn visit_string_ids<E>(&self, visit: &mut impl FnMut(StrId) -> Result<(), E>) -> Result<(), E> {", "        match self {"]
    for v in VARIANTS:
        ty = v["payload"]
        if ty == "string": lines.append("            Self::Str(id) => visit(*id)?,")
        elif ty == "enum-reference": lines.append("            Self::EnumRef { enum_class, enum_name } => { visit(*enum_class)?; visit(*enum_name)?; },")
        elif ty == "list": lines.append("            Self::List(items) => { for item in items { item.visit_string_ids(visit)?; } },")
    lines += ["            _ => {}", "        }", "        Ok(())", "    }", "}"]
    return "\n".join(lines) + "\n"


def kotlin_values():
    lines = [HEADER, '@file:Suppress("MagicNumber") // Legacy field widths and the version introducing lists.', "", "package io.johnsonlee.graphite.webgraph", "", "import io.johnsonlee.graphite.core.EnumValueReference",
             "import io.johnsonlee.graphite.core.LegacyValueTags", "import java.io.DataInput", "import java.io.DataOutputStream", "",
             "private fun writeGraphValueLeaf(dos: DataOutputStream, value: Any?, strings: StringTable) {", "    when (value) {"]
    reads = []
    for v in VARIANTS:
        ty = v["payload"]
        symbol = "LegacyValueTags.VAL_" + v["symbol"]
        if ty in NUMBERS:
            name = NUMBERS[ty][0]
            host, read, write = "is "+name, f"dis.read{name}()", [f"dos.write{name}(value)"]
        elif ty == "string":
            host, read, write = "is String", "strings.get(dis.readInt())", ["dos.writeInt(strings.idOf(value))"]
        elif ty == "null":
            host, read, write = "null", "null", []
        elif ty == "enum-reference":
            host, read = "is EnumValueReference", "EnumValueReference(strings.get(dis.readInt()), strings.get(dis.readInt()))"
            write = ["dos.writeInt(strings.idOf(value.enumClass))", "dos.writeInt(strings.idOf(value.enumName))"]
        elif ty == "list":
            host = "is List<*>"
            read = ("{\n" + f'            require(formatVersion >= {v["since"]}) {{\n'
                    '                "Encountered list value in GraphStore format version $formatVersion. Re-save the graph with a current Graphite build."\n'
                    "            }\n            List(dis.readInt()) { readGraphValue(dis, strings, formatVersion) }\n        }")
            write = ["dos.writeInt(value.size)", "value.forEach { writeGraphValue(dos, it, strings) }"]
        if ty != "list":
            lines += [f"        {host} -> {{", f"            dos.writeByte({symbol})", *["            "+w for w in write], "        }"]
        if ty != "list":
            reads.append(f"        {symbol} -> {read}")
    lines += ["        else -> {", "            dos.writeByte(LegacyValueTags.VAL_STRING)", "            dos.writeInt(strings.idOf(value.toString()))",
              "        }", "    }", "}", "", *kotlin_iterative_writer().splitlines(), "", "private class LegacyValueListFrame(val expected: Int, val values: ArrayList<Any?>)", "",
              "internal fun readGraphValue(dis: DataInput, strings: StringTable, formatVersion: Int): Any? {",
              "    var tag = dis.readByte().toInt()",
              "    if (tag != LegacyValueTags.VAL_LIST) return readGraphValueLeaf(tag, dis, strings)",
              "    val pending = java.util.ArrayDeque<LegacyValueListFrame>()",
              "    while (true) {", "        var value: Any?",
              "        if (tag == LegacyValueTags.VAL_LIST) {",
              f'            require(formatVersion >= {next(v["since"] for v in VARIANTS if v["payload"] == "list")}) {{',
              '                "Encountered list value in GraphStore format version $formatVersion. Re-save the graph with a current Graphite build."',
              "            }", "            val size = dis.readInt()",
              '            require(size >= 0) { "Illegal Capacity: $size" }',
              "            val values = ArrayList<Any?>()",
              "            if (size > 0) {", "                pending.addLast(LegacyValueListFrame(size, values))",
              "                tag = dis.readByte().toInt()", "                continue", "            }", "            value = values", "        } else {",
              "            value = readGraphValueLeaf(tag, dis, strings)", "        }",
              "        while (pending.isNotEmpty()) {", "            val parent = pending.peekLast()",
              "            parent.values.add(value)", "            if (parent.values.size < parent.expected) break",
              "            value = pending.removeLast().values", "        }",
              "        if (pending.isEmpty()) return value", "        tag = dis.readByte().toInt()", "    }", "}", "",
              "private fun readGraphValueLeaf(tag: Int, dis: DataInput, strings: StringTable): Any? =",
              "    when (tag) {", *reads, "        else -> strings.get(dis.readInt()) // Historical reader fallback.", "    }"]
    lines += ["", "internal fun LegacyFrameReader.value(depth: Int) {", "    when (val tag = input.readUnsignedByte()) {"]
    for v in VARIANTS:
        ty = v["payload"]
        symbol = "LegacyValueTags.VAL_" + v["symbol"]
        if ty in NUMBERS:
            step = "skip(" + str(NUMBERS[ty][1]) + ")"
        elif ty == "string":
            step = "stringId()"
        elif ty == "null":
            step = "Unit"
        elif ty == "enum-reference":
            step = "stringIds(2)"
        elif ty == "list":
            step = "{\n" + f'            require(version >= {v["since"]} && depth < MAX_LEGACY_LIST_DEPTH) {{ "Unsupported list version or nesting depth" }}\n' + "            values(depth + 1)\n        }"
        lines.append(f"        {symbol} -> {step}")
    lines += ['        else -> error("Unknown legacy value tag $tag")', "    }", "}"]
    return "\n".join(lines)+"\n"



def rust_leaf_projection():
    lines = [HEADER, "use super::*;", "", "pub(super) fn append_literal(",
             "    cx: &impl ProjectionContext,", "    value: &AnyValue,", "    depth: usize,",
             "    tokens: &mut Vec<TreeToken>,", ") -> Result<(), FactError> {",
             "    cx.reserve(1, 0)?;", "    let (variant, value) = match value {"]
    for v in VARIANTS:
        ty = v["payload"]
        if ty in NUMBERS:
            case = "Bool" if ty == "bool" else NUMBERS[ty][0]
            val = "v.to_bits()" if ty in ("f32","f64") else "*v"
            lines.append(f'        AnyValue::{case}(v) => ("{v["leaf"]}", Value::{ty.capitalize()}({val})),')
        elif ty == "string":
            lines.append(f'        AnyValue::Str(id) => ("{v["leaf"]}", text(cx, *id)?),')
        elif ty == "null":
            lines.append(f'        AnyValue::Null => ("{v["leaf"]}", Value::Null),')
        elif ty == "enum-reference":
            lines += ["        AnyValue::EnumRef {", "            enum_class,", "            enum_name,", "        } => (",
                      f'            "{v["leaf"]}",', "            named([",
                      '                ("enum_class", text(cx, *enum_class)?),',
                      '                ("enum_name", text(cx, *enum_name)?),', "            ]),", "        ),"]
        elif ty == "list":
            lines += ["        AnyValue::List(items) => {",
                      "            if depth >= graphite_schema::MAX_LIST_TREE_DEPTH {",
                      '                return Err(graphite_schema::SchemaError::Limit("list tree nesting depth").into());',
                      "            }", "            cx.reserve(1, 0)?;", "            tokens.push(TreeToken::BeginList);",
                      "            for item in items {", "                append_literal(cx, item, depth + 1, tokens)?;",
                      "            }", "            tokens.push(TreeToken::EndList);", "            return Ok(());", "        }"]
    return "\n".join([*lines, "    };", "    tokens.push(TreeToken::Leaf {",
                       "        variant: variant.to_owned(),", "        value,", "    });", "    Ok(())", "}"]) + "\n"

def value_outputs(root):
    if [v["tag"] for v in VARIANTS] != list(range(len(VARIANTS))):
        raise ValueError("expected dense ordered literal tags")
    tags = [HEADER, "package io.johnsonlee.graphite.core", "", "object LegacyValueTags {"]
    tags += [f'    const val VAL_{v["symbol"]} = {v["tag"]}' for v in VARIANTS]
    return {
        root/"frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/core/LegacyValueTags.kt": "\n".join([*tags, "}"])+"\n",
        root/"frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/LegacyRecordValues.kt": kotlin_values(),
        root/"backend/storage/src/node/legacy_values.rs": rust_values(),
        root/"backend/storage/src/node/projection/literal.rs": rust_leaf_projection(),
    }


def kotlin_query_value_validator():
    """Return children for iterative traversal; legacy unknown tags carry a string ID."""
    lines = ['@Suppress("CyclomaticComplexMethod") // The complete legacy value catalogue.',
             "internal fun LegacyQueryFrame.checkValueFields(tag: Int): Int =", "    when (tag) {"]
    for variant in VARIANTS:
        payload = variant["payload"]
        symbol = "LegacyValueTags.VAL_" + variant["symbol"]
        if payload == "list":
            lines.append(f"        {symbol} -> listSize()")
            continue
        if payload == "null":
            lines.append(f"        {symbol} -> 0")
            continue
        if payload in NUMBERS:
            operation = f"skip({NUMBERS[payload][1]})"
        elif payload == "string":
            operation = "stringId()"
        elif payload == "enum-reference":
            operation = "stringIds(2)"
        else:
            raise ValueError(f"unknown legacy literal payload {payload}")
        lines += [f"        {symbol} -> {{", f"            {operation}", "            0", "        }"]
    lines += ["        else -> {", "            stringId() // Historical reader fallback.",
              "            0", "        }", "    }"]
    return "\n".join(lines) + "\n"


def kotlin_iterative_writer():
    return """private class LegacyValueWriteFrame(val values: Iterator<*>, val owner: List<*>?)

internal fun writeGraphValue(dos: DataOutputStream, value: Any?, strings: StringTable) {
    if (value !is List<*>) {
        writeGraphValueLeaf(dos, value, strings)
        return
    }
    val pending = java.util.ArrayDeque<LegacyValueWriteFrame>()
    val active = java.util.IdentityHashMap<List<*>, Boolean>()
    pending.addLast(LegacyValueWriteFrame(listOf(value).iterator(), null))
    while (pending.isNotEmpty()) {
        val frame = pending.peekLast()
        if (!frame.values.hasNext()) {
            pending.removeLast().owner?.let { active.remove(it) }
            continue
        }
        val current = frame.values.next()
        if (current is List<*>) {
            require(active.put(current, true) == null) { "Cyclic legacy list value" }
            dos.writeByte(LegacyValueTags.VAL_LIST)
            dos.writeInt(current.size)
            pending.addLast(LegacyValueWriteFrame(current.iterator(), current))
        } else {
            writeGraphValueLeaf(dos, current, strings)
        }
    }
}"""
