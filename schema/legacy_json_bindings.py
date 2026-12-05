"""Bind the closed v1 JSON node projection to the ordered legacy record fields."""
import re
from legacy_record_codecs import snake

# Input types and traversal for each supported physical primitive. The borrowed
# visitor serves both dictionary collection and encoding, including nested methods.
JSON_WIRES = {
    "i32": ("i32", "integer(*@)"),
    "f64": ("f64", "double(*@)"),
    "bool": ("bool", "boolean(*@)"),
    "string": ("String", "string(@)"),
    "type": ("String", "string(@)"),
    "method": ("Method", "method(@)"),
    "optional-string": ("Option<String>", "optional_string(@.as_deref())"),
    "optional-type": ("Option<String>", "optional_string(@.as_deref())"),
    "sentinel-i32": ("Option<i32>", "integer(@.unwrap_or(-1))"),
    "sentinel-id": ("Option<u32>", "integer(@.map_or(-1, |id| id as i32))"),
    "ids": ("Vec<u32>", "node_ids(@)"),
}
FIELD_NAMES = ("declaringClass", "name", "fieldType")


def json_fields(node, binding):
    renames = binding.get("rename", {})
    flattened = binding.get("flatten", [])
    physical = {f["name"] for f in node["fields"]}
    if (set(renames) | set(flattened)) - physical or set(renames) & set(flattened):
        raise ValueError(f"invalid JSON field binding for {node['name']}")
    fields = []
    for f in node["fields"]:
        name, wire = f["name"], f["wire"]
        if name in flattened:
            if wire != "field":
                raise ValueError(f"only descriptor fields flatten in JSON v1: {name}")
            fields.extend((part, *JSON_WIRES["string"]) for part in FIELD_NAMES)
        else:
            external = renames.get(name, name)
            if not re.fullmatch(r"[a-z][a-zA-Z0-9]*", external) or wire not in JSON_WIRES:
                raise ValueError(f"unsupported JSON v1 field: {external}/{wire}")
            fields.append((external, *JSON_WIRES[wire]))
    if len({name for name, _, _ in fields}) != len(fields):
        raise ValueError(f"duplicate JSON v1 field in {node['name']}")
    return fields


def json_node_source(nodes, symbol, header):
    bindings = []
    for node in nodes:
        if "jsonV1" not in node:
            continue
        b = node["jsonV1"]
        if not {"kind", "order"} <= b.keys() <= {"kind", "order", "rename", "flatten"}:
            raise ValueError(f"invalid JSON v1 binding for {node['name']}")
        if type(b["order"]) is not int or not re.fullmatch(r"[A-Z][A-Za-z0-9]*", b["kind"]):
            raise ValueError(f"invalid JSON v1 kind or order: {b}")
        bindings.append((b["order"], b["kind"], symbol(node), json_fields(node, b)))
    bindings.sort()
    if [b[0] for b in bindings] != list(range(len(bindings))) or len({b[1] for b in bindings}) != len(bindings):
        raise ValueError("duplicate JSON kind or noncontiguous diagnostic order")
    lines = [header, "use super::{JsonNodeFields, Method};", "use crate::node::*;", "use serde::Deserialize;", "",
             "#[derive(Debug, Deserialize)]", '#[serde(tag = "kind", deny_unknown_fields, rename_all_fields = "camelCase")]',
             "pub(super) enum InputNode {"]
    tags, walks = [], []
    for _, kind, tag, fields in bindings:
        if fields:
            lines.append(f"    {kind} {{")
            lines.extend(f"        {snake(name)}: {typ}," for name, typ, _ in fields)
            lines.append("    },")
            tags.append(f"            Self::{kind} {{ .. }} => {tag},")
            members = ", ".join(snake(name) for name, _, _ in fields)
            walks.append(f"            Self::{kind} {{ {members} }} => {{")
            walks.extend(f"                fields.{visit.replace('@', snake(name))};" for name, _, visit in fields)
            walks.append("            }")
        else:
            lines.append(f"    {kind},")
            tags.append(f"            Self::{kind} => {tag},")
            walks.append(f"            Self::{kind} => {{}},")
    lines += ["}", "", "#[rustfmt::skip]", "impl InputNode {", "    pub(super) fn tag(&self) -> u8 {",
              "        match self {", *tags, "        }", "    }", "",
              "    pub(super) fn visit<'a>(&'a self, fields: &mut impl JsonNodeFields<'a>) {",
              "        match self {", *walks, "        }", "    }", "}", ""]
    return "\n".join(lines)
