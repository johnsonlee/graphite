"""Indexed string projections in the historical graph.nodedata and call-site indexes."""

# Fixed field widths in int32 words. Variable-length fields end fixed-offset lookup.
WORDS = {"i32": 1, "i64": 2, "string": 1, "type": 1, "f32": 1, "f64": 2, "field": 3}
COMPONENTS = {"field": {"declaringClass": 0, "name": 1, "type": 2}, "method": {"declaringClass": 0, "name": 1}}


def projection_positions(node, *, jvm=False):
    """Resolve each property to a word in its record or in its enclosing method descriptor."""
    starts = {}
    pos = 0
    for field in node["fields"]:
        name, wire = field["name"], field["wire"]
        if wire in {"string", "type"} and pos is not None:
            starts[name] = (None, pos)
        for part, relative in COMPONENTS.get(wire, {}).items():
            if wire == "method":
                starts[f"{name}.{part}"] = (name, relative)
            elif pos is not None:
                starts[f"{name}.{part}"] = (None, pos + relative)
        pos = pos + WORDS[wire] if pos is not None and wire in WORDS else None
    return [(p["property"], *starts[p["field"]]) for p in node.get("indexedStrings", []) if not jvm or p.get("jvm", True)]


def call_site_columns(nodes):
    return [key for n in nodes if n["name"] == "CallSiteNode" for key, _, _ in projection_positions(n, jvm=True)]


def kotlin_projections(nodes, header):
    kinds = [n for n in nodes if projection_positions(n, jvm=True)]
    columns = call_site_columns(nodes)
    lines = [header, "package io.johnsonlee.graphite.webgraph", ""]
    lines += [f"import io.johnsonlee.graphite.core.{name}" for name in sorted({"Node", *(n["name"] for n in kinds)})]
    lines += ["import java.nio.ByteBuffer", ""]
    for i, key in enumerate(columns):
        lines += [f'internal const val {key.upper()}_PROPERTY = "{key}"',
                  f"internal const val {key.upper()}_PROPERTY_INDEX = {i}"]
    lines += [f"internal const val CALL_SITE_STRING_PROPERTY_COUNT = {len(columns)}", "",
              "internal fun callSiteStringPropertyIndex(property: String): Int = when (property) {"]
    lines += [f"    {key.upper()}_PROPERTY -> {key.upper()}_PROPERTY_INDEX" for key in columns]
    lines += ["    else -> -1", "}", "",
              "internal fun supportsRawStringProperty(type: Class<out Node>, property: String): Boolean =",
              "    if (type == CallSiteNode::class.java) callSiteStringPropertyIndex(property) >= 0",
              "    else rawFixedStringOffset(type, property) != null", "",
              '@Suppress("CyclomaticComplexMethod") // Each indexed (node kind, property) addresses one field.',
              "internal fun rawFixedStringOffset(type: Class<out Node>, property: String): Int? =", "    when (type) {"]
    for n in kinds:
        if n["name"] == "CallSiteNode":
            continue
        items = projection_positions(n, jvm=True)
        if any(base for _, base, _ in items):
            raise ValueError(f'{n["name"]}: variable method-base projection needs a record locator')
        if len(items) == 1:
            key, _, word = items[0]
            lines.append(f'        {n["name"]}::class.java -> if (property == "{key}") {word} else null')
        else:
            lines.append(f'        {n["name"]}::class.java -> when (property) {{')
            lines.extend(f'            "{key}" -> {word}' for key, _, word in items)
            lines += ["            else -> null", "        }"]
    lines += ["        else -> null", "    }", "",
              "internal fun rawCallSiteStringId(data: ByteBuffer, caller: Int, callee: Int, property: String): Int? =",
              "    when (property) {"]
    for n in kinds:
        if n["name"] == "CallSiteNode":
            for key, base, word in projection_positions(n, jvm=True):
                if base not in ("caller", "callee") or word not in (0, 1):
                    raise ValueError(f"unsupported call-site method field: {key}")
                offset = base if word == 0 else f"{base} + Int.SIZE_BYTES"
                lines.append(f"        {key.upper()}_PROPERTY -> data.getInt({offset})")
    lines += ["        else -> null", "    }"]
    return "\n".join(lines) + "\n"

def rust_projections(nodes, symbol, header):
    """Emit historical Rust column slots, deriving byte offsets from the same field paths as JVM."""
    slots = {}
    for node in nodes:
        for projection, (key, base, word) in zip(node.get("indexedStrings", []), projection_positions(node)):
            if "rustSlot" not in projection:
                continue
            slot = projection["rustSlot"]
            if type(slot) is not int or slot < 0 or slot in slots or base is not None:
                raise ValueError(f"invalid fixed-column slot {slot} for {node['name']}.{key}")
            slots[slot] = (symbol(node), key, word * 4)
    if sorted(slots) != list(range(len(slots))):
        raise ValueError("Rust column slots must be dense")
    lines = [header, "use super::RawStringField;", "use crate::node::*;", "",
             "#[rustfmt::skip]", "pub const RAW_STRING_FIELDS: &[RawStringField] = &["]
    for slot in sorted(slots):
        tag, key, offset = slots[slot]
        lines.append(f'    RawStringField {{ tag: {tag}, property: "{key}", offset: {offset} }},')
    return "\n".join([*lines, "];", ""])
