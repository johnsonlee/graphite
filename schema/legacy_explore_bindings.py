"""Compile the REST detail binding used by graph routes and the MCP subgraph tool."""
import json
from legacy_public_bindings import projected_field, rust_pattern
from legacy_record_codecs import snake

HEADER = "// Generated from schema/legacy-public-nodes.json, legacy-nodes.json and legacy-edges.json."


def source(node, path):
    """Resolve one public role to host storage, without allocating Cypher values."""
    role, _, part = path.partition(".")
    f = next(f for f in node["fields"] if f["role"]["name"] == role)
    k, _, name = projected_field(node, path)
    p = "p_" + name
    wire = f["wire"]
    if wire == "method":
        raw = {"signature": f"{p}.signature(g.strings())", "declaring_class": f"g.str({p}.declaring_class)",
               "name": f"g.str({p}.name)"}[part]
    elif wire in ("string", "type", "field"):
        raw = f"g.str(*{p})"
    elif wire == "optional-string":
        raw = f"{p}.map(|id| g.str(id))"
    else:
        raw = p
    return k, raw, name, wire


def label(node, binding):
    style = binding["format"]
    paths = binding["sources"]
    parts = [source(node, p) for p in paths]
    k = [p[0] for p in parts]
    r = [p[1] for p in parts]
    if style == "member":
        return (f'''"${{{k[0]}.substringAfterLast('.')}}.${{{k[1]}}}"''',
                f'format!("{{}}.{{}}", simple_name({r[0]}), {r[1]})')
    if style == "entry":
        return '"' + "${" + k[0] + "}=${" + k[1] + '}"', (
            f'format!("{{}}={{}}", {r[0]}, graphite_cypher::engine::props::any_to_kotlin_string(g, {r[1]}))')
    if style in ("null", "return"):
        return json.dumps(style), json.dumps(style)
    a, b = k[0], r[0]
    if style == "plain":
        return (a, b) if parts[0][3] == "string" else (f"{a}.toString()", f"{b}.to_string()")
    if style == "class-literal":
        if node["name"] != "ClassConstant" or paths != ["descriptor"]:
            raise ValueError("class-literal label requires its descriptor")
        return '''"${node.typeName.substringAfterLast('.')}.class"''', f'format!("{{}}.class", simple_name(&class_literal_type_name({b})))'
    if style == "annotation":
        return f'''"@${{{a}.substringAfterLast('.')}}"''', f'format!("@{{}}", simple_name({b}))'
    template, prefix, suffix = {
        "quoted": ('\\"', '', '\\"'), "long": ('', '', 'L'), "float": ('', '', 'f'),
        "double": ('', '', 'd'), "parameter": ('', 'param#', ''),
    }[style]
    kotlin = '"' + prefix + template + '${' + a + '}' + suffix + '"'
    if style in ("float","double"):
        b = f"graphite_cypher::semantics::java_{style}_to_string(*{b})"
    return kotlin, 'format!("' + prefix + template + '{}' + suffix + '", ' + b + ')'


def explore_outputs(root, nodes, spec):
    profiles = spec["exploreBindings"]
    def policy(engine, values):
        p = profiles[engine]
        if (p["namespace"],p["name"],p["version"]) != (f"graphite.compat.explore.{engine}","Detail","1"):
            raise ValueError(f"unsupported {engine} Explore binding")
        if tuple(p[k] for k in ("number","literal","attributes","optional")) != values:
            raise ValueError(f"unsupported {engine} Explore value policy")
    policy("native",("serde-json-widen-f32-null-nonfinite","qualified-enum-text","merge-nonnull-values-after-label","omit-null"))
    policy("jvm",("gson-host-number-reject-nonfinite","gson-host-value","merge-all-values-after-label","host-null-then-gson"))
    edges = json.loads((root/"schema/legacy-edges.json").read_text())["families"]
    k = [HEADER,'@file:Suppress("CyclomaticComplexMethod", "LongMethod", "StringLiteralDuplication") // Static compatibility bindings.',
         '', 'package io.johnsonlee.graphite.cli', '']
    classes = sorted(set(nodes) | {"Edge","Node"} | {e["edgeClass"] for e in edges})
    k += [f"import io.johnsonlee.graphite.core.{c}" for c in classes]
    k += ['', 'internal fun nodeToMap(node: Node): Map<String, Any?> = when (node) {']
    declared_keys = ", ".join(json.dumps(key) for key in spec["common"]["declarationProperties"])
    r = [HEADER, 'use super::*;', '', f'pub(super) const DECLARATION_KEYS: &[&str] = &[{declared_keys}];',
         '', '#[rustfmt::skip]', 'pub fn node_to_map(g: &Graph, node: &Node) -> J {',
         '    let mut m = Map::new();', '    match &node.kind {']
    for b in spec["nodes"]:
        n = nodes[b["node"]]
        rule = b["explore"]
        dispatch = set()
        pairs = [('type', json.dumps(n["name"]), json.dumps(n["name"]), None), ('id','node.id.value','node.id',None)]
        for key, path in rule["fields"].items():
            ke, re, name, wire = source(n, path)
            dispatch.add(name)
            if wire == "value":
                re = f"any_json(g, {re})"
            if wire == "f32":
                re = f"f64::from(*{re})"
            pairs.append((key, ke, re, wire))
        ke, re = label(n,rule["label"])
        dispatch.update(source(n,p)[2] for p in rule["label"]["sources"])
        pairs.append(('label',ke,re,None))
        attr = rule.get("mergeAttributes")
        if attr:
            f = next(f for f in n["fields"] if f["role"]["name"] == attr and f["wire"] == "annotation-values")
            dispatch.add(f.get("rustName", snake(f["name"])))
        r.append(f'        {rust_pattern(n,dispatch)} => {{')
        k.append(f'''    is {n["name"]} -> {"mutableMapOf<String, Any?>" if attr else "mapOf"}(''')
        for key, ke, re, wire in pairs:
            k.append(f'        "{key}" to {ke},')
            if wire == "value":
                r.append(f'            put(&mut m, "{key}", {re});')
            elif wire == "optional-string":
                r.append(f'            put(&mut m, "{key}", json!({re}));')
            else:
                r.append(f'            m.insert("{key}".into(), json!({re}));')
        k.append("    )" + (f'.also {{ it.putAll(node.{f["name"]}) }}' if attr else ""))
        if attr:
            r += [f'            for (k, v) in p_{f.get("rustName",snake(f["name"]))} {{',
                  '                put(&mut m, g.str(*k), any_json(g, v));','            }']
        if b.get("declaration"):
            r.append('            declared_fields(g, node, &mut m);')
        r.append('        }')
    k += ['}', '', 'internal fun edgeToMap(edge: Edge): Map<String, Any?> = when (edge) {']
    r += ['    }','    J::Object(m)','}', '', '#[rustfmt::skip]', 'pub fn edge_to_map(e: &Edge) -> J {',
          '    let mut m = Map::new();']
    expr = {"from":("edge.from.value","e.from"),"to":("edge.to.value","e.to"),"type":(None,"e.rest_type()"),
            "virtual":("edge.isVirtual","e.is_virtual()"),"dynamic":("edge.isDynamic","e.is_dynamic()"),
            "kind":("edge.kind.name","e.kind_name()")}
    edge_profile = profiles["edges"]
    for key in edge_profile["common"]:
        r.append(f'    m.insert("{key}".into(), json!({expr[key][1]}));')
    r.append('    match e.family() {')
    for ed in edges:
        kind = ed["name"]
        extension = edge_profile["call" if "virtual" in ed["fields"] else "other"]
        if not set(extension) <= set(ed["fields"]):
            raise ValueError("edge role outside catalogue")
        k.append(f'    is {ed["edgeClass"]} -> mapOf(')
        for key in edge_profile["common"] + extension:
            k.append(f'        "{key}" to {expr[key][0] or json.dumps(kind)},')
        k.append('    )')
        r.append(f'        EdgeFamily::{kind} => {{')
        for key in extension:
            r.append(f'            put(&mut m, "{key}", json!({expr[key][1]}));')
        r.append('        }')
    k.append('}')
    r += ['    }','    J::Object(m)','}']
    return {root/"backend/explore/src/helpers/generated.rs":"\n".join(r)+"\n",
            root/"frontend/jvm/explore/src/main/kotlin/io/johnsonlee/graphite/cli/LegacyExploreProjection.kt":"\n".join(k)+"\n"}
