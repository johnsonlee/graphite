"""Emit straight-line record codecs. The wire primitive is independent of the host model."""

from dataclasses import dataclass
import re


@dataclass(frozen=True)
class Wire:
    kotlin_read: str
    kotlin_write: str  # @ is the node's field expression
    rust_read: str
    strings: str = ""


def number(jvm, rust):
    return Wire(f"dis.read{jvm}()", f"dos.write{jvm}(@)", f"c.{rust}()?")


STRING = "strings.get(dis.readInt())"
OPTIONAL = f"if (dis.readBoolean()) {STRING} else null"
WIRES = {
    "i32": number("Int", "i32"),
    "i64": number("Long", "i64"),
    "f32": number("Float", "f32"),
    "f64": number("Double", "f64"),
    "bool": number("Boolean", "bool"),
    "string": Wire(STRING, "dos.writeInt(strings.idOf(@))", "c.u32()?", "dest.add(@)"),
    "type": Wire(f"TypeDescriptor({STRING})", "dos.writeInt(strings.idOf(@.className))",
                 "c.u32()?", "dest.add(@.className)"),
    "method": Wire("readGraphMethodDescriptor(dis, strings)", "writeGraphMethodDescriptor(dos, @, strings)",
                   "MethodDesc::read(c)?", "collectGraphMethodStrings(@, dest)"),
    "field": Wire("readFieldDescriptor(dis, strings)", "writeFieldDescriptor(dos, @, strings)", "",
                  "dest.add(@.declaringClass.className)\ndest.add(@.name)\ndest.add(@.type.className)"),
    "optional-string": Wire(OPTIONAL, "writeOptionalString(dos, @, strings)",
                            "read_optional_string(c)?", "@?.let(dest::add)"),
    "optional-type": Wire(f"if (dis.readBoolean()) TypeDescriptor({STRING}) else null",
                          "writeOptionalString(dos, @?.className, strings)",
                          "read_optional_string(c)?", "@?.let { dest.add(it.className) }"),
    "sentinel-i32": Wire("dis.readInt().takeUnless { it == -1 }", "dos.writeInt(@ ?: -1)",
                         "read_sentinel_i32(c)?"),
    "sentinel-id": Wire("dis.readInt().takeUnless { it == -1 }?.let(::NodeId)",
                        "dos.writeInt(@?.value ?: -1)", "read_sentinel_i32(c)?.map(|id| id as NodeId)"),
    "ids": Wire("(0 until dis.readInt()).map { NodeId(dis.readInt()) }",
                "dos.writeInt(@.size)\nfor (id in @) dos.writeInt(id.value)",
                "read_list(c, 4, |c| c.u32())?"),
    "value": Wire("readGraphValue(dis, strings, formatVersion)", "writeGraphValue(dos, @, strings)",
                  "AnyValue::read(c, version)?", "collectGraphValueString(@, dest)"),
    "values": Wire("(0 until dis.readInt()).map { readGraphValue(dis, strings, formatVersion) }",
                   "dos.writeInt(@.size)\nfor (arg in @) writeGraphValue(dos, arg, strings)",
                   "read_list(c, 1, |c| AnyValue::read(c, version))?", "collectGraphValueStrings(@, dest)"),
    "annotation-values": Wire("readAnnotationValues(dis, strings, formatVersion)",
                              "writeAnnotationValues(dos, @, strings)",
                              "read_list(c, 5, |c| {\n                Ok((c.u32()?, AnyValue::read_annotation(c, version)?))\n            })?",
                              "for ((key, value) in @) {\n    dest.add(key)\n    collectGraphValueString(value, dest)\n}"),
}


def indent(lines, spaces):
    return [" " * spaces + line for line in lines]


def kotlin_case(name, statements):
    if not statements:
        return [f"        is {name} -> Unit"]
    if len(statements) == 1:
        return [f"        is {name} -> {statements[0]}"]
    return [f"        is {name} -> {{", *indent(statements, 12), "        }"]


def kotlin_codec(nodes, symbol, header):
    imports = sorted({n["name"] for n in nodes} | {"Node", "NodeId", "LegacyNodeTags", "TypeDescriptor"})
    lines = [header, '@file:Suppress("CyclomaticComplexMethod", "LongMethod") // Exhaustive catalogue dispatch.',
             "", "package io.johnsonlee.graphite.webgraph", ""]
    lines += [f"import io.johnsonlee.graphite.core.{name}" for name in imports]
    lines += ["import java.io.DataInput", "import java.io.DataOutputStream", "",
              "internal fun graphNodeTagOf(node: Node): Int =", "    when (node) {"]
    lines += [f'        is {n["name"]} -> LegacyNodeTags.{symbol(n)}' for n in nodes]
    lines += ["    }", "", "internal fun collectNodeStrings(node: Node, dest: MutableSet<String>) {", "    when (node) {"]
    for n in nodes:
        fields = {f["name"]: f for f in n["fields"]}
        statements = []
        for name in n.get("stringOrder", fields):
            template = WIRES[fields[name]["wire"]].strings
            statements += template.replace("@", f"node.{name}").splitlines()
        lines += kotlin_case(n["name"], statements)
    lines += ["    }", "}", "",
              "internal fun writeGraphNode(dos: DataOutputStream, node: Node, strings: StringTable): Int {",
              "    dos.writeInt(node.id.value)", "    val tag = graphNodeTagOf(node)", "    dos.writeByte(tag)",
              "    when (node) {"]
    for n in nodes:
        statements = []
        for f in n["fields"]:
            statements += WIRES[f["wire"]].kotlin_write.replace("@", f'node.{f["name"]}').splitlines()
        lines += kotlin_case(n["name"], statements)
    lines += ["    }", "    return tag", "}", "",
              "internal fun readGraphNode(", "    dis: DataInput,", "    strings: StringTable,",
              "    formatVersion: Int = NodeSerializer.FORMAT_VERSION,",
              "    ordinals: CallSiteOrdinals = CallSiteOrdinals.EMPTY", "): Node {",
              "    val id = NodeId(dis.readInt())", "    return when (val tag = dis.readByte().toInt()) {"]
    for n in nodes:
        name = n["name"]
        prefix = f"        LegacyNodeTags.{symbol(n)} -> "
        args = [WIRES[f["wire"]].kotlin_read for f in n["fields"]]
        constructor = name if name != "CallSiteNode" else "callSiteWithOrdinals"
        if name == "CallSiteNode":
            args += ["ordinals"]
        if len(args) < 2:
            lines.append(prefix + constructor + "(" + ", ".join(["id", *args]) + ")")
        else:
            lines += [prefix + constructor + "(", *indent([arg + "," for arg in ["id", *args][:-1]], 12),
                      "            " + args[-1], "        )"]
    lines += ['        else -> throw IllegalArgumentException("Unknown node tag: $tag")', "    }", "}"]
    return "\n".join(lines) + "\n"


def snake(name):
    return re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def rust_codec(nodes, symbol, header):
    lines = [header, "use super::*;", "", "pub(super) fn record_tag(kind: &NodeKind) -> u8 {",
             "    match kind {"]
    decoders = []
    for n in nodes:
        name = n["name"].removesuffix("Node")
        fields = n["fields"]
        variant = f"NodeKind::{name}"
        if not fields:
            pattern, expr = variant, variant
        elif n.get("rustTuple", False):
            pattern = variant + "(_)"
            expr = variant + "(" + WIRES[fields[0]["wire"]].rust_read + ")"
        else:
            pattern = variant + " { .. }"
            expr = variant + " {\n"
            for f in fields:
                if f["wire"] == "field":
                    expr += "".join(f"            {key}: c.u32()?,\n" for key in ("declaring_class", "name", "field_type"))
                else:
                    key = f.get("rustName", snake(f["name"]))
                    expr += f'            {key}: {WIRES[f["wire"]].rust_read},\n'
            if name == "CallSite":
                expr += "            ordinal: None,\n"
            expr += "        }"
        lines.append(f"        {pattern} => {symbol(n)},")
        decoders.append(f"        {symbol(n)} => {expr},")
    lines += ["    }", "}", "", "pub(super) fn read_kind(", "    tag: u8,", "    c: &mut Cursor<'_>,",
              "    version: u8,", ") -> Result<NodeKind, NodeDecodeError> {", "    Ok(match tag {",
              *decoders, "        other => return Err(NodeDecodeError::UnknownTag(other)),", "    })", "}"]
    return "\n".join(lines) + "\n"


def rust_frame_validator(nodes, symbol):
    """Use the same ordered fields for an allocation-free walk of an untrusted frame."""
    steps = {
        **dict.fromkeys(("string", "type"), "frame.string_id()?;"),
        **dict.fromkeys(("i32", "f32", "sentinel-i32"), "frame.cursor.skip(4)?;"),
        **dict.fromkeys(("i64", "f64"), "frame.cursor.skip(8)?;"),
        "bool": "frame.cursor.skip(1)?;",
        "field": "frame.string_ids(3)?;",
        "method": "frame.method()?;",
        "optional-string": "frame.optional_string()?;",
        "optional-type": "frame.optional_string()?;",
        "sentinel-id": "frame.optional_node()?;",
        "ids": "frame.node_ids()?;",
        "value": "frame.value(0)?;",
        "values": "frame.values(0)?;",
        "annotation-values": "frame.annotation_values()?;",
    }
    lines = ["", "pub(super) fn validate_fields<const CHECK_REFERENCES: bool>(",
             "    tag: u8,", "    frame: &mut NodeFrame<'_, CHECK_REFERENCES>,",
             ") -> Result<(), NodeDecodeError> {", "    match tag {"]
    for n in nodes:
        statements = [steps[f["wire"]] for f in n["fields"]]
        if statements:
            lines += [f"        {symbol(n)} => {{", *indent(statements, 12), "        }"]
        else:
            lines.append(f"        {symbol(n)} => {{}}")
    lines += ["        other => return Err(NodeDecodeError::UnknownTag(other)),", "    }", "    Ok(())", "}"]
    return "\n".join(lines) + "\n"


def rust_method_frame_extent(nodes, symbol):
    """Compute complete structural extents for method-bearing legacy records."""
    fixed_widths = {
        **dict.fromkeys(("string", "type", "i32", "f32", "sentinel-id", "sentinel-i32"), 4),
        **dict.fromkeys(("i64", "f64"), 8),
        "bool": 1,
        "field": 12,
    }
    counted = {"method": (8, 4), "ids": (0, 0)}
    optional = {"optional-type", "optional-string"}
    cases = {}
    for node in nodes:
        wires = [field["wire"] for field in node["fields"]]
        if "method" not in wires or any(
            wire not in fixed_widths and wire not in counted and wire not in optional for wire in wires
        ):
            continue
        fixed = 0
        pos = "NODE_HEADER_BYTES"
        operations = []
        for wire in wires:
            if wire in fixed_widths:
                fixed += fixed_widths[wire]
                continue
            if fixed:
                operations.append(f"let pos = {pos}.checked_add({fixed})?;")
                pos, fixed = "pos", 0
            if wire in counted:
                prefix, suffix = counted[wire]
                operations.append(f"let pos = legacy_counted_field_end(frame, {pos}, {prefix}, {suffix})?;")
            else:
                operations.append(f"let pos = {pos}.checked_add(if *frame.get({pos})? == 0 {{ 1 }} else {{ 5 }})?;")
            pos = "pos"
        operations.append(f"{pos}.checked_add({fixed})" if fixed else f"Some({pos})")
        cases.setdefault(tuple(operations), []).append(symbol(node))
    lines = ["", "#[inline]", "pub(super) fn legacy_method_frame_extent(frame: &[u8]) -> Option<usize> {",
             "    use super::frame::legacy_counted_field_end;",
             "    match *frame.get(NODE_HEADER_BYTES - 1)? {"]
    for operations, tags in cases.items():
        lines += [f"        {' | '.join(tags)} => {{", *indent(operations, 12), "        }"]
    lines += ["        _ => None,", "    }", "}"]
    return "\n".join(lines) + "\n"


def kotlin_frame_validator(nodes, symbol, header):
    steps = {
        **dict.fromkeys(("string", "type"), "stringId()"),
        **dict.fromkeys(("i32", "f32", "sentinel-i32", "sentinel-id"), "skip(4)"),
        **dict.fromkeys(("i64", "f64"), "skip(8)"),
        "bool": "skip(1)", "field": "stringIds(3)", "method": "method()",
        "optional-string": "optionalString()", "optional-type": "optionalString()",
        "ids": "nodeIds()", "value": "value(0)", "values": "values(0)", "annotation-values": "annotationValues()",
    }
    lines = [header, '@file:Suppress("MagicNumber") // Legacy field widths in bytes or string IDs.', "", "package io.johnsonlee.graphite.webgraph", "", "import io.johnsonlee.graphite.core.LegacyNodeTags",
             "", '@Suppress("CyclomaticComplexMethod", "LongMethod") // The complete legacy node catalogue.',
             "internal fun LegacyFrameReader.checkFields(tag: Int) {", "    when (tag) {"]
    for n in nodes:
        ops = [steps[f["wire"]] for f in n["fields"]]
        prefix = f"        LegacyNodeTags.{symbol(n)} -> "
        if len(ops) <= 1:
            lines.append(prefix + (ops[0] if ops else "Unit"))
        else:
            lines += [prefix + "{", *indent(ops, 12), "        }"]
    lines += ['        else -> error("Unknown legacy node tag $tag")', "    }", "}"]
    return "\n".join(lines)+"\n"


def kotlin_query_frame_validator(nodes, symbol, header):
    """The historical query policy uses the same catalogue, with semantic references."""
    steps = {
        **dict.fromkeys(("string", "type"), "stringId()"),
        **dict.fromkeys(("i32", "f32", "sentinel-i32"), "skip(4)"),
        **dict.fromkeys(("i64", "f64"), "skip(8)"),
        "bool": "skip(1)", "field": "stringIds(3)", "method": "method()",
        "optional-string": "optionalString()", "optional-type": "optionalString()",
        "sentinel-id": "optionalNodeId()", "ids": "nodeIds()", "value": "value()",
        "values": "enumValues()", "annotation-values": "annotationValues()",
    }
    lines = [header, '@file:Suppress("MagicNumber") // Legacy field widths in bytes or string IDs.',
             "", "package io.johnsonlee.graphite.webgraph", "",
             "import io.johnsonlee.graphite.core.LegacyNodeTags",
             "import io.johnsonlee.graphite.core.LegacyValueTags", "",
             '@Suppress("CyclomaticComplexMethod", "LongMethod") // The complete legacy node catalogue.',
             "internal fun LegacyQueryFrame.checkNodeFields(tag: Int) {", "    when (tag) {"]
    for node in nodes:
        ops = [steps[field["wire"]] for field in node["fields"]]
        prefix = f"        LegacyNodeTags.{symbol(node)} -> "
        if len(ops) <= 1:
            lines.append(prefix + (ops[0] if ops else "Unit"))
        else:
            lines += [prefix + "{", *indent(ops, 12), "        }"]
    lines += ['        else -> unsupportedNode(tag)', "    }", "}"]
    return "\n".join(lines) + "\n"


def rust_bounded_codec(nodes, symbol):
    """Optional declared summary: same fields, caller-bounded method decoding."""
    lines = ["", "pub(crate) fn read_kind_bounded(", "    c: &mut Cursor<'_>,", "    tag: u8,", "    method: impl Fn(&mut Cursor<'_>) -> Option<MethodDesc>,", ") -> Option<NodeKind> {", "    Some(match tag {"]
    for n in nodes:
        if n["name"].removesuffix("Node") not in ("Field", "Parameter", "Return"):
            continue
        lines.append(f"        {symbol(n)} => NodeKind::{n['name'].removesuffix('Node')} {{")
        for f in n["fields"]:
            if f["wire"] == "field":
                lines.extend(f"            {key}: c.u32().ok()?," for key in ("declaring_class", "name", "field_type"))
            else:
                key = f.get("rustName", snake(f["name"]))
                expr = "method(c)?" if f["wire"] == "method" else WIRES[f["wire"]].rust_read.replace("?", ".ok()?")
                lines.append(f"            {key}: {expr},")
        lines.append("        },")
    lines += ["        _ => return None,", "    })", "}"]
    return "\n".join(lines) + "\n"
