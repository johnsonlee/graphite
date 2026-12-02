"""Generate portable definitions and typed projections from the semantic bindings on legacy fields."""

import json

from legacy_record_codecs import snake
from legacy_value_bindings import literal_tree


def ty(kind):
    return {"kind": kind}


def field_type(kind, required=True):
    return {"value_type": kind, "required": required}


def record(**fields):
    return {"kind": "record", "fields": {name: field_type(kind) for name, kind in fields.items()}}


def ordered(element):
    return {"kind": "list", "element": element, "ordered": True, "allow_duplicates": True}


TEXT = ty("string")
LITERAL = literal_tree()
TYPES = {
    **{key: ty(key) for key in ("i32", "i64", "f32", "f64", "bool", "null")},
    "text": TEXT,
    "method": record(declaring_class=TEXT, name=TEXT, parameter_types=ordered(TEXT), return_type=TEXT),
    "field": record(declaring_class=TEXT, name=TEXT, type=TEXT),
    "optional-i32": ty("i32"),
    "optional-node": ty("node_ref"),
    "optional-text": TEXT,
    "node-list": ordered(ty("node_ref")),
    "literal": LITERAL,
    "literal-list": ordered(LITERAL),
    "attributes": ordered(record(key=TEXT, value=LITERAL)),
}
BINDINGS = {
    **{key: key for key in ("i32", "i64", "f32", "f64", "bool", "field", "method")},
    "string": "text", "type": "text", "value": "literal", "values": "literal-list",
    "annotation-values": "attributes", "ids": "node-list", "sentinel-i32": "optional-i32",
    "sentinel-id": "optional-node", "optional-type": "optional-text", "optional-string": "optional-text",
    "call-site-ordinal": "optional-i32", "call-site-origin": "optional-node", "null": "null",
}


def definitions(nodes):
    result = []
    for n in nodes:
        roles = {"source_node": field_type(ty("node_ref"))}
        bound = [(f["role"], f["wire"]) for f in n["fields"]]
        bound += [(r, r["source"]) for r in n.get("additionalRoles", [])]
        for role, source in bound:
            name, kind = role["name"], role["as"]
            if name in roles or kind != BINDINGS[source]:
                raise ValueError(f'{n["name"]}: invalid or duplicate semantic role {role!r}')
            roles[name] = field_type(TYPES[kind], not kind.startswith("optional-"))
        result.append({
            "id": {"namespace": "graphite.legacy.node", "name": n["name"], "version": "1"},
            "meaning": n["meaning"], "roles": roles, "identity": ["source_node"], "dependencies": [],
        })
    return json.dumps(result, indent=2, ensure_ascii=False) + "\n"


def project_value(kind, name):
    if kind in {"i32", "i64", "bool"}:
        return f"Value::{kind.capitalize()}(*{name})"
    if kind in {"f32", "f64"}:
        return f"Value::{kind.capitalize()}({name}.to_bits())"
    return {
        "text": f"text(cx, *{name})?",
        "field": "field_value(cx, *declaring_class, *name, *field_type)?",
        "method": f"method_value(cx, {name})?",
        "node-list": f"node_list(cx, {name})?",
        "literal": f"literal(cx, {name})?",
        "literal-list": f"literal_list(cx, {name})?",
        "attributes": f"attributes(cx, {name})?",
    }[kind]


def emit_role(role, name):
    kind = role["as"]
    if kind.startswith("optional-"):
        expr = {"optional-i32": "Value::I32(*v)", "optional-text": "text(cx, *v)?",
                "optional-node": "checked_node(cx, *v)?"}[kind]
        return [f"            if let Some(v) = {name} {{",
                f'                put("{role["name"]}", {expr});', "            }"]
    expr = project_value(kind, name)
    if kind == "field":
        return ["            put(", f'                "{role["name"]}",', f"                {expr},", "            );"]
    return [f'            put("{role["name"]}", {expr});']


def rust_projection(nodes, header):
    lines = [header, "use super::*;", "", "pub(super) fn project_kind(",
             "    cx: &impl ProjectionContext,", "    node: &Node,", "    mut put: impl FnMut(&str, Value),",
             ") -> Result<(), FactError> {", "    match &node.kind {"]
    for n in nodes:
        fields = n["fields"]
        name = n["name"].removesuffix("Node")
        rust_names = [f.get("rustName", snake(f["name"])) for f in fields]
        members = []
        for f, rust_name in zip(fields, rust_names):
            members.extend(["declaring_class", "name", "field_type"] if f["wire"] == "field" else [rust_name])
        if name == "CallSite":
            members.append("..")
        if not members:
            pattern = ""
        elif n.get("rustTuple"):
            pattern = f"({members[0]})"
        else:
            pattern = " {\n" + "".join(f"            {m},\n" if m != ".." else "            ..\n" for m in members) + "        }"
        lines.append(f"        NodeKind::{name}{pattern} => {{")
        for f, rust_name in zip(fields, rust_names):
            lines.extend(emit_role(f["role"], rust_name))
        extra = n.get("additionalRoles", [])
        if any(r["source"].startswith("call-site-") for r in extra):
            lines.append("            let (ordinal, origin) = cx.call_site_metadata(node.id)?;")
            lines.append("            verify_origin(ordinal, origin)?;")
        for role in extra:
            source = role["source"]
            if source == "null":
                lines.append(f'            put("{role["name"]}", Value::Null);')
            else:
                value = {"call-site-origin": "origin", "call-site-ordinal": "ordinal"}[source]
                lines += emit_role(role, value + ".as_ref()")
        lines.append("        }")
    return "\n".join([*lines, "    }", "    Ok(())", "}"]) + "\n"


def rust_method_string_visitor():
    """Walk selected descriptor fields from the canonical method contract."""
    fields = TYPES["method"]["fields"]
    variant = lambda name: "".join(part.capitalize() for part in name.split("_"))
    lines = [
        '// Method fields derive from TYPES["method"] in schema/legacy_semantic_projections.py.',
        '#[derive(Clone, Copy, Debug, PartialEq, Eq)]',
        'pub enum MethodStringField {',
        *[f'    {variant(name)},' for name in fields],
        '}',
        '',
        'impl MethodDesc {',
        '    pub(crate) fn visit_string_ids<E>(',
        '        &self,',
        '        mut selected: impl FnMut(MethodStringField) -> bool,',
        '        mut visit: impl FnMut(StrId) -> Result<(), E>,',
        '    ) -> Result<(), E> {',
    ]
    for name, field in fields.items():
        lines.append(f'        if selected(MethodStringField::{variant(name)}) {{')
        value_type = field["value_type"]
        if value_type == TEXT:
            lines.append(f'            visit(self.{name})?;')
        elif value_type == ordered(TEXT):
            lines += [f'            for &id in &self.{name} {{', '                visit(id)?;', '            }']
        else:
            raise ValueError(f"Unsupported method string traversal field: {name}")
        lines.append('        }')
    return "\n".join([*lines, '        Ok(())', '    }', '}']) + "\n"
