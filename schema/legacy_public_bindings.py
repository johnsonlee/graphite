"""Compile static, engine-specific public Cypher projections from the versioned node bindings."""

import json
from legacy_record_codecs import snake

HEADER = "// Generated from schema/legacy-public-nodes.json and schema/legacy-nodes.json."


def projected_field(node, path):
    role, _, part = path.partition(".")
    for f in node["fields"]:
        if f["role"]["name"] != role:
            continue
        k = "node." + f["name"]
        r = f.get("rustName", snake(f["name"]))
        wire = f["wire"]
        if wire == "field":
            kr, rr = {
                "declaring_class": ("declaringClass.className", "declaring_class"),
                "name": ("name", "name"),
                "type": ("type.className", "field_type"),
            }[part]
            return k + "." + kr, f"s(g, *p_{rr})", rr
        arg = "p_" + r
        if wire == "method":
            kpart, rexpr = {
                "declaring_class": ("declaringClass.className", f"s(g, {arg}.declaring_class)"),
                "name": ("name", f"s(g, {arg}.name)"),
                "signature": ("signature", f"sig(g, {arg})"),
                "descriptor": ("descriptor", f"Value::str({arg}.descriptor(g.strings()))"),
            }[part]
            return k + "." + kpart, rexpr, r
        if part:
            if wire == "values" and part == "first":
                return (
                    k + ".firstOrNull()",
                    f"{arg}.first().map(|v| any_to_value(g, v)).unwrap_or(Value::Null)",
                    r,
                )
            raise ValueError(f"{node['name']}: unsupported binding {path}")
        if wire in {"type", "optional-type"}:
            k += ".className" if wire == "type" else "?.className"
        expr = {
            "i32": f"Value::Int(*{arg} as i64)",
            "i64": f"Value::Int(*{arg})",
            "f32": f"Value::Float32(*{arg})",
            "f64": f"Value::Float(*{arg})",
            "bool": f"Value::Bool(*{arg})",
            "type": f"s(g, *{arg})",
            "string": f"s(g, *{arg})",
            "value": f"any_to_value(g, {arg})",
            "optional-type": f"{arg}.map(|v| s(g, v)).unwrap_or(Value::Null)",
            "optional-string": f"{arg}.map(|v| s(g, v)).unwrap_or(Value::Null)",
            "sentinel-i32": f"{arg}.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null)",
        }[wire]
        return k, expr, r
    for extra in node.get("additionalRoles", []):
        if extra["name"] == role:
            if extra["source"] == "call-site-ordinal":
                return (
                    "node.ordinal",
                    "p_ordinal.map(|v| Value::Int(v as i64)).unwrap_or(Value::Null)",
                    "ordinal",
                )
            if extra["source"] == "null":
                return "null", "Value::Null", None
    raise ValueError(f"{node['name']}: missing semantic role {path}")


def fields(node, binding):
    return [(f["key"], *projected_field(node, f["from"])) for f in binding["properties"]]


def kotlin_source(spec, nodes):
    bindings = spec["nodes"]
    common = spec["common"]
    names = sorted(set(nodes) | {"Node", "ConstantNode"})
    lines = [
        HEADER,
        '@file:Suppress("CyclomaticComplexMethod", "LongMethod", "StringLiteralDuplication") // Exhaustive static projections.',
        "",
        "package io.johnsonlee.graphite.cypher",
        "",
    ]
    lines.extend(f"import io.johnsonlee.graphite.core.{name}" for name in names)
    lines.append("")
    for role in ["scalarId", "typeFallback"]:
        lines.append(f'internal const val PUBLIC_{snake(role).upper()} = "{common[role]}"')
    for key in common["qualifiedKeys"]:
        lines += [f'internal const val {snake(key).upper()}_PROPERTY = "{key}"']
    decl_keys = common["declarationProperties"]
    for key in decl_keys:
        lines.append(f'internal const val {key.upper()}_PROPERTY = "{key}"')
    supports = " || ".join("node is " + b["node"] for b in bindings if b.get("declaration"))
    lines += ["", f"internal fun supportsDeclaredNodeProperties(node: Node): Boolean = {supports}"]
    supported_classes = [b["node"] for b in bindings if b.get("declaration")]
    lines += ["", "internal fun supportsDeclaredNodeProperties(type: Class<out Node>): Boolean = when (type) {",
              "    " + ", ".join(name + "::class.java" for name in supported_classes) + " -> true",
              "    else -> false", "}"]
    lines += ["", "// False proves fixed-key absence without decoding a node's values.",
              "internal fun propertyMayExist(type: Class<out Node>, key: String, crossGraph: Boolean): Boolean = when {",
              f"    key == {json.dumps(common['scalarId'])} || key == {json.dumps(common['typeFallback'])} -> true",
              "    crossGraph && when (key) {"]
    qualified = common["qualifiedKeys"]
    lines += ["        " + json.dumps(key) + (" -> true" if i == len(qualified) - 1 else ",")
              for i, key in enumerate(qualified)]
    lines += ["        else -> false", "    } -> true", "    else -> when (type) {"]
    for b in bindings:
        keys = [key for key, *_ in fields(nodes[b["node"]], b)]
        if b.get("declaration"):
            keys += list(common["declarationProperties"])
        keys = [key for key in keys if key not in (common["scalarId"], common["typeFallback"])]
        if b.get("attributeMap") or not keys:
            expression = "true" if b.get("attributeMap") else "false"
            lines.append(f"        {b['node']}::class.java -> {expression}")
        else:
            lines.append(f"        {b['node']}::class.java -> when (key) {{")
            lines += ["            " + json.dumps(key) + (" -> true" if i == len(keys) - 1 else ",")
                      for i, key in enumerate(keys)]
            lines += ["            else -> false", "        }"]
    lines += ["        else -> true", "    }", "}"]
    lines += ["", "// Ordered erased keys are schema metadata; only Annotation contributes dynamic keys.",
              "internal fun publicNodePropertyNames(type: Class<out Node>): List<String>? = when (type) {"]
    for b in bindings:
        keys = [common["scalarId"]] + [key for key, *_ in fields(nodes[b["node"]], b)]
        lines.append(f"    {b['node']}::class.java -> listOf(")
        lines.extend("        " + json.dumps(key) + "," for key in keys)
        lines.append("    )")
    lines += ["    else -> null", "}"]
    lines += ["", "internal val nodeLabelDescriptors = listOf("]
    for b in bindings:
        labels = ", ".join(json.dumps(v) for v in b["labels"])
        lines.append(f"    NodeLabelDescriptor({b['node']}::class.java, listOf({labels})),")
    lines += [")", "", "internal val publicNodeTypesByLabel = mapOf("]
    for b in bindings:
        labels = [k for k in b["labels"] if k != "Constant"] + b["aliases"]
        lines.extend(f'    "{label.lower()}" to {b["node"]}::class.java,' for label in labels)
    for kind, keys in [("ConstantNode", common["constantAliases"]), ("Node", common["nodeAliases"])]:
        lines.extend(f'    "{key.lower()}" to {kind}::class.java,' for key in keys)
    lines += [")", "", "internal fun legacyNodeName(node: Node): String = when (node) {"]
    lines += [f'    is {b["node"]} -> "{b["node"]}"' for b in bindings]
    lines += ["}", "", "internal fun publicNodeProperty(node: Node, key: String): Any? = when (node) {"]
    for b in bindings:
        lines.append(f"    is {b['node']} -> when (key) {{")
        for key, k, _, _ in fields(nodes[b["node"]], b):
            lines.append(f'        "{key}" -> {k}')
        dynamic = b.get("attributeMap")
        if dynamic:
            lines += [
                f'        "{dynamic["scalarText"]}" -> node.values.toString()',
                "        else -> node.values[key]",
            ]
        else:
            lines.append("        else -> null")
        lines.append("    }")
    lines += ["}"]
    for display, name in [(False, "publicNodeProperties"), (True, "displayNodeProperties")]:
        lines += ["", f"internal fun {name}(node: Node): Map<String, Any?> = when (node) {{"]
        for b in bindings:
            node = nodes[b["node"]]
            expressions = {key: k for key, k, _, _ in fields(node, b)}
            if display:
                expressions = {
                    key: expressions[key]
                    for key in b.get("jvmDisplayOrder", expressions)
                    if key not in b.get("displayOmit", [])
                }
            pairs = [(common["scalarId"], "node.id.value")]
            if display:
                pairs.append((common["typeFallback"], expressions.pop("type", json.dumps(node["name"]))))
            pairs.extend(expressions.items())
            fn = "mutableMapOf<String, Any?>" if "attributeMap" in b else "mapOf"
            lines.append(f"    is {node['name']} -> {fn}(")
            lines.extend(f'        "{key}" to {expr},' for key, expr in pairs)
            suffix = ".also { it.putAll(node.values) }" if "attributeMap" in b else ""
            lines.append("    )" + suffix)
        lines.append("}")
    return "\n".join(lines) + "\n"


def rust_pattern(node, dispatch):
    variant = "NodeKind::" + node["name"].removesuffix("Node")
    if node.get("rustTuple"):
        return variant + "(p_value)"
    if not node["fields"]:
        return variant
    keys = sorted(dispatch)
    return variant + " { " + ", ".join(k + ": p_" + k for k in keys) + ", .. }"


def rust_dependency(node, path):
    role, _, part = path.partition(".")
    field = next((f for f in node["fields"] if f["role"]["name"] == role), None)
    if field is None:
        return "Ok(())"
    _, _, name = projected_field(node, path)
    arg = "p_" + name
    wire = field["wire"]
    if wire == "field" or wire in {"string", "type"}:
        return f"read.string(*{arg})"
    if wire == "method":
        if part in {"declaring_class", "name"}:
            return f"read.string({arg}.{part})"
        return f'read.method({arg}, "{part}")'
    if wire in {"optional-string", "optional-type"}:
        return f"{arg}.map_or(Ok(()), |id| read.string(id))"
    if wire == "value":
        return f"read.any({arg})"
    if wire == "values" and part == "first":
        return f"{arg}.first().map_or(Ok(()), |value| read.any(value))"
    return "Ok(())"


def rust_dependencies(spec, nodes):
    lines = ["", "#[rustfmt::skip]",
             "pub(super) fn check_property_dependencies(node: &Node, key: &str, read: &mut super::selected::SelectedRead<'_>) -> crate::CypherResult<()> {",
             "    match &node.kind {"]
    for b in spec["nodes"]:
        node = nodes[b["node"]]
        props = [(f["key"], rust_dependency(node, f["from"])) for f in b["properties"]]
        names = {name for key, _, expr, name in fields(node, b)
                 if name and next(expr for k, expr in props if k == key) != "Ok(())"}
        if b.get("attributeMap"):
            names.add("values")
        pat = rust_pattern(node, names)
        if not names:
            pat = pat.replace("(p_value)", "(_)")
            lines.append(f"        {pat} => Ok(()),")
            continue
        lines.append(f"        {pat} => match key {{")
        lines.extend(f'            "{key}" => {expr},' for key, expr in props)
        if b.get("declaration"):
            decl = " | ".join(json.dumps(k) for k in spec["common"]["declarationProperties"])
            lines.append(f"            {decl} => read.declaration(node),")
        if b.get("attributeMap"):
            lines.append(f'            "{b["attributeMap"]["scalarText"]}" => read.annotations(p_values, None),')
            lines.append("            _ => read.annotations(p_values, Some(key)),")
        else:
            lines.append("            _ => Ok(()),")
        lines.append("        },")
    return "\n".join(lines + ["    }", "}", ""])


def rust_source(spec, nodes, symbol):
    bindings = spec["nodes"]
    common = spec["common"]
    declarations = [b for b in bindings if b.get("declaration")]
    lines = [
        HEADER,
        "use super::*;",
        "",
        "#[rustfmt::skip]",
        "pub(super) fn public_node_property(g: &Graph, node: &Node, key: &str) -> Value {",
        "    match &node.kind {",
    ]
    for b in bindings:
        node = nodes[b["node"]]
        getters = fields(node, b)
        names = {r for _, _, _, r in getters if r}
        dyn = b.get("attributeMap")
        if dyn:
            names.add("values")
        pat = rust_pattern(node, names)
        if not names:
            lines.append(f"        {pat} => Value::Null,")
            continue
        lines.append(f"        {pat} => match key {{")
        for key, _, expr, _ in getters:
            lines.append(f'            "{key}" => {expr},')
        if b.get("declaration"):
            decl = " | ".join(json.dumps(k) for k in common["declarationProperties"])
            lines.append(f"            {decl} => declared_node_property(g, node, key),")
        if dyn:
            lines += [
                f'            "{dyn["scalarText"]}" => Value::str(annotation_values_to_string(g, p_values)),',
                "            _ => p_values.iter().find(|(k, _)| g.str(*k) == key)",
                "                .map(|(_, v)| any_to_value(g, v)).unwrap_or(Value::Null),",
            ]
        else:
            lines.append("            _ => Value::Null,")
        lines.append("        },")
    lines += [
        "    }",
        "}",
        "",
        "#[rustfmt::skip]",
        "pub(super) fn append_properties(",
        "    g: &Graph, node: &Node, m: &mut IndexMap<String, Value>, include_details: bool,",
        ") {",
        "    match &node.kind {",
    ]
    for b in bindings:
        node = nodes[b["node"]]
        getters = fields(node, b)
        names = {r for _, _, _, r in getters if r}
        if b.get("attributeMap"):
            names.add("values")
        lines.append("        " + rust_pattern(node, names) + " => {")
        for (key, _, expr, r), definition in zip(getters, b["properties"]):
            put = f'm.insert("{key}".into(), {expr});'
            if key in b.get("displayOmit", []) and definition["from"].split(".")[0] in ("caller", "callee"):
                if definition["from"].endswith(".signature"):
                    lines.append(
                        f"            if !include_details {{ check_method_detail_strings(g, p_{r}); }}"
                    )
                lines.append(f"            if include_details {{ {put} }}")
            else:
                lines.append("            " + put)
        if b.get("attributeMap"):
            lines.append(
                "            for (k, v) in p_values { m.insert(g.str(*k).into(), any_to_value(g, v)); }"
            )
        lines.append("        }")
    lines += [
        "    }",
        "}",
        "",
        "#[rustfmt::skip]",
        "pub(super) fn filter_display(node: &Node, m: &mut IndexMap<String, Value>) {",
    ]
    for b in bindings:
        omitted = b.get("displayOmit", [])
        if not omitted:
            continue
        globally = (
            b["node"] == "CallSiteNode" and spec["bindings"]["rust"]["removeCallSiteDisplayKeysOnAllNodes"]
        )
        if not globally:
            variant = b["node"].removesuffix("Node")
            lines += [f"    if matches!(node.kind, NodeKind::{variant} {{ .. }}) {{"]
        for key in omitted:
            lines.append(("    " if globally else "        ") + f'm.shift_remove("{key}");')
        if not globally:
            lines += ["    }"]
    lines += [
        "}",
        "",
        "#[rustfmt::skip]",
        "pub fn node_labels(tag: u8) -> Vec<&'static str> {",
        "    match tag {",
    ]
    for b in bindings:
        labels = ", ".join(json.dumps(k) for k in b["labels"])
        lines.append(f"        {symbol(nodes[b['node']])} => vec![{labels}],")
    lines += [
        "        _ => vec![],",
        "    }",
        "}",
        "",
        "#[rustfmt::skip]",
        "pub fn label_tags(label: &str) -> Option<Vec<u8>> {",
        "    Some(match label.to_ascii_lowercase().as_str() {",
    ]
    for b in bindings:
        lbls = [k for k in b["labels"] if k != "Constant"] + b["aliases"]
        keys = " | ".join(json.dumps(k.lower()) for k in lbls)
        lines.append(f"        {keys} => vec![{symbol(nodes[b['node']])}],")
    for lbls, expr in [
        (common["constantAliases"], "CONSTANT_TAGS.to_vec()"),
        (common["nodeAliases"], "(0..TAG_COUNT as u8).collect()"),
    ]:
        keys = " | ".join(json.dumps(k.lower()) for k in lbls)
        lines.append(f"        {keys} => {expr},")
    lines += [
        "        _ => return None,",
        "    })",
        "}",
        "",
        "pub fn is_declaration_label(label: &str) -> bool {",
    ]
    choices = " | ".join(json.dumps(b["node"]) for b in declarations)
    lines += [f"    matches!(label, {choices})", "}"]
    lines += ["", "#[rustfmt::skip]", "pub(in crate::engine) fn declaration_bearing(node: &Node) -> bool {"]
    variants = " | ".join("NodeKind::" + b["node"].removesuffix("Node") + " { .. }" for b in declarations)
    lines += [f"    matches!(node.kind, {variants})", "}"]
    lines += ["", "// False proves fixed-key absence without decoding a node's values.",
              "#[rustfmt::skip]",
              "pub(in crate::engine) fn property_may_exist(tag: u8, key: &str, cross_graph: bool) -> bool {",
              "    if matches!(key, " + " | ".join(json.dumps(common[k]) for k in ["scalarId", "typeFallback"]) + ") { return true; }",
              "    if cross_graph && matches!(key, " + " | ".join(json.dumps(k) for k in common["qualifiedKeys"]) + ") { return true; }",
              "    match tag {"]
    for b in bindings:
        keys = [key for key, *_ in fields(nodes[b["node"]], b)]
        if b.get("declaration"):
            keys += list(common["declarationProperties"])
        keys = [key for key in keys if key not in (common["scalarId"], common["typeFallback"])]
        expression = "true" if b.get("attributeMap") else (
            "matches!(key, " + " | ".join(json.dumps(k) for k in keys) + ")" if keys else "false")
        lines.append(f"        {symbol(nodes[b['node']])} => {expression},")
    lines += ["        _ => true,", "    }", "}"]
    for role in ["scalarId", "typeFallback"]:
        lines.append(f'pub(super) const PUBLIC_{snake(role).upper()}: &str = "{common[role]}";')
    for key in common["qualifiedKeys"]:
        lines += [f'pub(in crate::engine) const {snake(key).upper()}_PROPERTY: &str = "{key}";']
    lines += ["", "#[rustfmt::skip]", "pub const DECLARATION_PROPERTIES: &[(&str, &str, bool)] = &["]
    for key, prop in common["declarationProperties"].items():
        lines += [f'    ("{key}", "{prop["type"]}", {str(prop["nullable"]).lower()}),']
    lines += ["];"]
    lines += [
        "",
        "#[rustfmt::skip]",
        "pub(super) fn node_base_keys(tag: u8) -> &'static [&'static str] {",
        "    match tag {",
    ]
    for b in bindings:
        keys = ", ".join(json.dumps(k) for k in [common["scalarId"], *[f["key"] for f in b["properties"]]])
        lines.append(f"        {symbol(nodes[b['node']])} => &[{keys}],")
    lines += ["        _ => &[],", "    }", "}"]
    return "\n".join(lines) + "\n" + rust_dependencies(spec, nodes)


def public_outputs(root, node_catalogue, symbol):
    spec = json.loads((root / "schema/legacy-public-nodes.json").read_text())
    nodes = {n["name"]: n for n in node_catalogue}
    ids = [(b["namespace"], b["name"], b["version"]) for b in spec["bindings"].values()]
    if len(set(ids)) != 2:
        raise ValueError("JVM and Rust legacy compatibility contracts must have distinct identities")
    if set(nodes) != {b["node"] for b in spec["nodes"]} or len(nodes) != len(spec["nodes"]):
        raise ValueError("missing or duplicate legacy public node binding")
    aliases = {key.lower() for key in spec["common"]["constantAliases"] + spec["common"]["nodeAliases"]}
    for b in spec["nodes"]:
        for label in [key for key in b["labels"] if key != "Constant"] + b["aliases"]:
            if label.lower() in aliases:
                raise ValueError(f"{b['node']}: ambiguous public label {label!r}")
            aliases.add(label.lower())
        node = nodes[b["node"]]
        # An accelerator must read exactly the same member as the scalar property accessor.
        jvm_fields = {
            key: expr.removeprefix("node.").removesuffix(".className") for key, expr, _, _ in fields(node, b)
        }
        for index in node.get("indexedStrings", []):
            if jvm_fields.get(index["property"]) != index["field"]:
                raise ValueError(
                    f"{b['node']}: indexed property {index['property']!r} disagrees with its public binding"
                )
        keys = [p["key"] for p in b["properties"]]
        if "attributeMap" in b:
            attr = b["attributeMap"]
            if not any(
                f["role"]["name"] == attr["from"] and f["wire"] == "annotation-values"
                for f in nodes[b["node"]]["fields"]
            ):
                raise ValueError(f"{b['node']}: expected an attributes role backed by named values")
            if (attr["mapMerge"], attr["scalarLookup"]) != ("attributesLast", "fixedFirst"):
                raise ValueError(f"{b['node']}: unsupported dynamic property precedence")
        if "jvmDisplayOrder" in b and set(b["jvmDisplayOrder"]) != set(keys):
            raise ValueError(f"{b['node']}: display order must list all properties")
        if len(set(keys)) != len(keys) or not set(b.get("displayOmit", [])) <= set(keys):
            raise ValueError(f"{b['node']}: invalid public property or display omission")
    from legacy_explore_bindings import explore_outputs
    return {
        **explore_outputs(root, nodes, spec),
        root / "backend/cypher/src/engine/props/public_bindings.rs": rust_source(spec, nodes, symbol),
        root
        / "frontend/jvm/cypher/src/main/kotlin/io/johnsonlee/graphite/cypher/LegacyPublicNodes.kt": kotlin_source(
            spec, nodes
        ),
    }
