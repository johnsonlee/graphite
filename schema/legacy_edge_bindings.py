"""Generate the legacy relationship vocabulary, label layout and portable role definitions."""

import json
import re

HEADER = "// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py."


def kotlin_vocabulary(spec):
    families = spec["families"]
    lines = [HEADER, "package io.johnsonlee.graphite.core", ""]
    enums = [(f["kindEnum"], f["kinds"], f.get("kindDescriptions")) for f in families if "kinds" in f]
    for name, kinds, descriptions in [*enums, ("ComparisonOp", spec["comparisonOperators"], None)]:
        lines.append(f"enum class {name} {{")
        for index, kind in enumerate(kinds):
            entry = "    " + kind + ("," if index + 1 < len(kinds) else "")
            if descriptions:
                entry += " // " + descriptions[index]
            lines.append(entry)
        lines += ["}", ""]
    lines += ['@Suppress("StringLiteralDuplication") // Strings are generated from the same relationship catalogue.',
              "object LegacyEdgeVocabulary {"]
    lines.extend(f'    const val TAG_EDGE_{f["cypherType"]} = {f["tag"]}' for f in families)
    lines += ["", "    fun relationshipType(edge: Edge): String = when (edge) {"]
    for f in families:
        if "relationshipTypes" in f:
            lines.append(f'        is {f["edgeClass"]} -> when (edge.kind) {{')
            for kind, rel in zip(f["kinds"], f["relationshipTypes"]):
                lines.append(f'            {f["kindEnum"]}.{kind} -> "{rel}"')
            lines.append("        }")
        else:
            lines.append(f'        is {f["edgeClass"]} -> "{f["cypherType"]}"')
    lines += ["    }", "", "    fun matches(edge: Edge, requested: String): Boolean = when (edge) {"]
    for f in families:
        predicates = [f'requested.equals("{rel}", ignoreCase = true)' for rel in [f["cypherType"], *f["aliases"]]]
        if "relationshipTypes" in f:
            predicates.append("requested.equals(relationshipType(edge), ignoreCase = true)")
        lines += [f'        is {f["edgeClass"]} ->', '            ' + ' ||\n                '.join(predicates)]
    lines += ["    }", "", "    fun resolve(type: String): Class<out Edge>? = when (type.uppercase()) {"]
    for f in families:
        types = [f["cypherType"], *f["aliases"], *f.get("relationshipTypes", [])]
        lines.append('        ' + ',\n        '.join(json.dumps(t) for t in types) + f' -> {f["edgeClass"]}::class.java')
    lines += ["        else -> null", "    }", "}"]
    return "\n".join(lines) + "\n"


def kotlin_layout(spec):
    v2, v3 = spec["layouts"]["v2"], spec["layouts"]["v3"]
    constants = {f'EDGE_FAMILY_{f["cypherType"]}': f'LegacyEdgeVocabulary.TAG_EDGE_{f["cypherType"]}' for f in spec["families"]}
    for prefix, layout in [("V2",v2),("V3",v3)]:
        constants[prefix + "_EDGE_FAMILY_MASK"] = (1 << layout["familyBits"]) - 1
        constants[prefix + "_EDGE_KIND_SHIFT"] = layout["familyBits"]
    constants.update(EDGE_KIND_MASK=(1 << v3["kindBits"]) - 1, CALL_EDGE_DYNAMIC_SHIFT=v3["dynamicBit"],
                     CALL_EDGE_VIRTUAL_SHIFT=v3["virtualBit"], CALL_EDGE_VIRTUAL_SHIFT_V2=v2["virtualBit"],
                     CALL_EDGE_DYNAMIC_SHIFT_V2=v2["dynamicBit"])
    imports = {"Edge", "LegacyEdgeVocabulary", "NodeId", "BranchComparison"}
    imports.update(f["edgeClass"] for f in spec["families"])
    imports.update(f["kindEnum"] for f in spec["families"] if "kindEnum" in f)
    lines = [HEADER, "package io.johnsonlee.graphite.webgraph", ""]
    lines += [f"import io.johnsonlee.graphite.core.{name}" for name in sorted(imports)]
    lines += ["", *(f"internal const val {name} = {value}" for name, value in constants.items())]
    lines += ["", "internal fun encodeLegacyEdge(edge: Edge): Int = when (edge) {"]
    for f in spec["families"]:
        prefix = f'    is {f["edgeClass"]} -> EDGE_FAMILY_{f["cypherType"]} or'
        if "kinds" in f:
            lines.append(prefix + " (edge.kind.ordinal shl V3_EDGE_KIND_SHIFT)")
        else:
            lines += [prefix, "        ((if (edge.isVirtual) 1 else 0) shl CALL_EDGE_VIRTUAL_SHIFT) or",
                      "        ((if (edge.isDynamic) 1 else 0) shl CALL_EDGE_DYNAMIC_SHIFT)"]
    lines += ["}"]
    for version, layout in [(2, v2), (3, v3)]:
        prefix = f"V{version}_EDGE"
        lines += ["", f"internal fun decodeLegacyEdgeV{version}(label: Int, from: NodeId, to: NodeId, comparison: BranchComparison?): Edge {{",
                  f"    val family = label and {prefix}_FAMILY_MASK", "    return when (family) {"]
        for f in spec["families"]:
            if f["tag"] >= 1 << layout["familyBits"]:
                continue
            tag = f'EDGE_FAMILY_{f["cypherType"]}'
            if version == 2 and f["tag"] == (1 << layout["familyBits"]) - 1:
                tag = "else"
            if "kindEnum" in f:
                args = ["from", "to", f'{f["kindEnum"]}.entries[(label shr {prefix}_KIND_SHIFT) and EDGE_KIND_MASK]']
                if "comparison" in f["fields"]:
                    args.append("comparison")
                call = f'{f["edgeClass"]}(' + ", ".join(args) + ")"
                branch = f"        {tag} ->"
                if len(branch) + len(call) + 1 > 125:
                    lines.extend([branch, "            " + call])
                else:
                    lines.append(branch + " " + call)
            else:
                suffix = "_V2" if version == 2 else ""
                lines += [f'        {tag} -> {f["edgeClass"]}(', "            from,", "            to,",
                          f"            isVirtual = ((label shr CALL_EDGE_VIRTUAL_SHIFT{suffix}) and 1) == 1,",
                          f"            isDynamic = ((label shr CALL_EDGE_DYNAMIC_SHIFT{suffix}) and 1) == 1",
                          "        )"]
        if version == 3:
            lines.append('        else -> throw IllegalArgumentException("Unknown edge family: $family")')
        lines += ["    }", "}"]
    return "\n".join(lines) + "\n"


def rust_const(name, kinds):
    values = ", ".join(json.dumps(k) for k in kinds)
    decl = f"pub const {name}: [&str; {len(kinds)}] ="
    if len(decl + f" [{values}];") <= 90:
        return [f"{decl} [{values}];"]
    if len(values) + 7 <= 85:
        return [decl, f"    [{values}];"]
    return [decl + " [", *(f'    "{kind}",' for kind in kinds), "];"]


def rust_vocab(spec):
    families = spec["families"]
    v2, v3 = spec["layouts"]["v2"], spec["layouts"]["v3"]
    lines = [HEADER, "use super::Edge;", "", "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]",
             "#[repr(u8)]", "pub enum EdgeFamily {"]
    lines += [f'    {f["name"]} = {f["tag"]},' for f in families] + ["}", ""]
    for f in families:
        if "kinds" in f:
            lines += rust_const(f["rustKinds"], f["kinds"])
        if "relationshipTypes" in f:
            lines += rust_const("RESOURCE_REL_TYPES", f["relationshipTypes"])
    names = [key for f in families for key in [f["cypherType"], *f["aliases"], *f.get("relationshipTypes", [])]]
    lines += rust_const("KNOWN_RELATIONSHIP_TYPES", names)
    lines += ["", "impl Edge {", "    #[inline]", "    pub fn family(&self) -> EdgeFamily {",
              f'        let tag = self.label & if self.v2 {{ {(1 << v2["familyBits"]) - 1} }} else {{ {(1 << v3["familyBits"]) - 1} }};',
              "        match tag {"]
    for i, f in enumerate(families):
        pattern = str(f["tag"]) if i < len(families)-1 else "_"
        lines.append(f'            {pattern} => EdgeFamily::{f["name"]},')
    lines += ["        }", "    }", "", "    #[inline]", "    pub fn kind_ordinal(&self) -> usize {",
              f'        let shift = if self.v2 {{ {v2["familyBits"]} }} else {{ {v3["familyBits"]} }};',
              f'        ((self.label >> shift) & {(1 << v3["kindBits"]) - 1}) as usize', "    }"]
    for flag in ("virtual","dynamic"):
        lines += ["", "    #[inline]", f"    pub fn is_{flag}(&self) -> bool {{",
                  f'        let shift = if self.v2 {{ {v2[flag+"Bit"]} }} else {{ {v3[flag+"Bit"]} }};',
                  "        (self.label >> shift) & 1 != 0", "    }"]
    lines += ["", "    pub fn kind_name(&self) -> Option<&'static str> {", "        match self.family() {"]
    for f in families:
        expr = f'{f["rustKinds"]}.get(self.kind_ordinal()).copied()' if "kinds" in f else "None"
        lines.append(f'            EdgeFamily::{f["name"]} => {expr},')
    for method, key in [("rest_type","name"),("rel_type","cypherType")]:
        lines += ["        }", "    }", "", f"    pub fn {method}(&self) -> &'static str {{", "        match self.family() {"]
        for f in families:
            if key == 'cypherType' and "relationshipTypes" in f:
                lines += [f'            EdgeFamily::{f["name"]} => RESOURCE_REL_TYPES', '                .get(self.kind_ordinal())',
                          '                .copied()', f'                .unwrap_or("{f["cypherType"]}"),']
            else:
                lines.append(f'            EdgeFamily::{f["name"]} => "{f[key]}",')
    lines += ["        }", "    }", "", "    pub fn matches_type(&self, requested: &str) -> bool {", "        match self.family() {"]
    for f in families:
        expr = [f'requested.eq_ignore_ascii_case("{k}")' for k in [f["cypherType"], *f["aliases"]]]
        if "relationshipTypes" in f:
            expr.append("requested.eq_ignore_ascii_case(self.rel_type())")
        if len(expr)==1:
            lines.append(f'            EdgeFamily::{f["name"]} => {expr[0]},')
        else:
            lines += [f'            EdgeFamily::{f["name"]} => {{', '                ' + '\n                    || '.join(expr), "            }"]
    lines += ["        }", "    }", "",
              "    pub fn v3_call_label(is_virtual: bool, is_dynamic: bool) -> u8 {",
              f'        EdgeFamily::Call as u8 | (u8::from(is_virtual) << {v3["virtualBit"]}) | (u8::from(is_dynamic) << {v3["dynamicBit"]})',
              "    }", "", "    pub fn v3_kind_label(family: EdgeFamily, kind: &str) -> Option<u8> {",
              "        let names: &[&str] = match family {"]
    for f in families:
        target = "&" + f["rustKinds"] if "kinds" in f else "return None"
        lines.append(f'            EdgeFamily::{f["name"]} => {target},')
    lines += ["        };", "        let ordinal = names.iter().position(|name| *name == kind)? as u8;",
              f'        Some(family as u8 | (ordinal << {v3["familyBits"]}))', "    }", "", "    /// Checked label interpretation for a schema export of an authoritative record.",
              "    pub fn checked_family(&self) -> Option<EdgeFamily> {",
              f'        let family_mask = if self.v2 {{ {(1 << v2["familyBits"]) - 1} }} else {{ {(1 << v3["familyBits"]) - 1} }};',
              f'        if self.label & family_mask > {families[-1]["tag"]} {{', "            return None;", "        }",
              "        let family = self.family();", "        let used = if family == EdgeFamily::Call {",
              f'            if self.v2 {{\n                {((1 << v2["familyBits"]) - 1) | (1 << v2["virtualBit"]) | (1 << v2["dynamicBit"])}\n            }} else {{\n                {((1 << v3["familyBits"]) - 1) | (1 << v3["virtualBit"]) | (1 << v3["dynamicBit"])}\n            }}',
              "        } else {", "            self.kind_name()?;",
              f'            if self.v2 {{\n                {(1<<(v2["kindBits"]+v2["familyBits"]))-1}\n            }} else {{\n                {(1<<(v3["kindBits"]+v3["familyBits"]))-1}\n            }}',
              "        };", "        (self.label & !used == 0).then_some(family)", "    }", "}"]
    return "\n".join(lines) + "\n"


def comparison_ops(spec):
    kinds = spec["comparisonOperators"]
    lines = [HEADER, "#[derive(Debug, Clone, Copy, PartialEq, Eq)]", "pub enum ComparisonOp {"]
    lines += [f"    {k.title()}," for k in kinds]
    lines += ["}", "", "impl ComparisonOp {", "    pub fn checked_from_ordinal(ordinal: i32) -> Option<Self> {", "        match ordinal {"]
    lines += [f"            {i} => Some(Self::{k.title()})," for i,k in enumerate(kinds)]
    lines += ["            _ => None,", "        }", "    }", "", "    pub fn from_ordinal(ordinal: i32) -> Self {",
              f'        Self::checked_from_ordinal(ordinal).unwrap_or(Self::{kinds[-1].title()})', "    }", "",
              "    pub fn name(self) -> &'static str {", "        match self {"]
    lines += [f'            Self::{k.title()} => "{k}",' for k in kinds]
    return "\n".join([*lines,"        }","    }","}"]) + "\n"


def edge_definitions(spec):
    result = []
    def field(kind):
        return {"required": True, "value_type":{"kind":kind}}
    for family in spec["families"]:
        roles = {"source":field("node_ref"), "target":field("node_ref"), "relationship_type":field("string")}
        meaning = family["meaning"]
        for name in family["fields"]:
            if name == "kind":
                roles[name] = field("string")
                meaning += " Supported kinds: " + ", ".join(family["kinds"]) + "."
            elif name in {"virtual","dynamic"}:
                roles[name] = field("bool")
            elif name == "comparison":
                roles[name] = {"required":False, "value_type":{"kind":"record", "fields":{
                    "operator":field("string"), "comparand":field("node_ref")}}}
                meaning += " Supported comparisons: " + ", ".join(spec["comparisonOperators"]) + "."
            else:
                raise ValueError(f"unsupported edge role {name}")
        result.append({"id":{"namespace":"graphite.legacy.edge","name":family["edgeClass"],"version":"1"},
                       "meaning":meaning, "roles":roles, "identity":[], "dependencies":[]})
    return json.dumps(result, indent=2) + "\n"



def rust_projection(spec):
    lines = [HEADER, "use super::*;", "", "pub(super) fn project_fields(",
             "    edge: &Edge,", "    family: EdgeFamily,", "    comparison: Option<BranchComparison>,",
             "    cx: &impl ProjectionContext,", "    roles: &mut BTreeMap<String, Value>,",
             ") -> Result<(), FactError> {",
             "    match family {"]
    for family in spec["families"]:
        lines.append(f'        EdgeFamily::{family["name"]} => {{')
        for field in family["fields"]:
            if field == "kind":
                lines.append("            put_kind(roles, edge)?;")
            elif field in ("virtual","dynamic"):
                lines.append(f'            roles.insert("{field}".into(), Value::Bool(edge.is_{field}()));')
            elif field == "comparison":
                lines += ["            if let Some(cmp) = comparison {",
                          '                roles.insert("comparison".into(), comparison_value(cx, cmp)?);', "            }"]
        if "comparison" not in family["fields"]:
            lines.append("            reject_comparison(comparison)?;")
        lines.append("        }")
    return "\n".join([*lines,"    }","    Ok(())","}"]) + "\n"

def cypher_properties(spec):
    """Explicit v1 property surface, restricted to roles actually carried by each family."""
    exposed = spec["cypherPropertiesV1"]
    known = {field for family in spec["families"] for field in family["fields"]}
    if len(set(exposed)) != len(exposed) or not set(exposed) <= known:
        raise ValueError("invalid Cypher relationship property binding")
    return [(family, [role for role in exposed if role in family["fields"]]) for family in spec["families"]]


def kotlin_cypher_properties(spec):
    bindings = cypher_properties(spec)
    accessors = {"kind": "kind.name", "virtual": "isVirtual", "dynamic": "isDynamic"}
    imports = sorted(["Edge"] + [family["edgeClass"] for family, _ in bindings])
    lines = [HEADER, "package io.johnsonlee.graphite.cypher", "",
             *(f"import io.johnsonlee.graphite.core.{name}" for name in imports), "",
             "internal fun relationshipField(edge: Edge, key: String): Any? = when (key) {"]
    for role in spec["cypherPropertiesV1"]:
        lines.append(f'    "{role}" -> when (edge) {{')
        for family, roles in bindings:
            if role in roles:
                lines.append(f'        is {family["edgeClass"]} -> edge.{accessors[role]}')
        lines += ["        else -> null", "    }"]
    return "\n".join([*lines, "    else -> null", "}"]) + "\n"


def rust_cypher_properties(spec):
    bindings = cypher_properties(spec)
    accessors = {"kind": "edge.kind_name().map(Value::str).unwrap_or(Value::Null)",
                 "virtual": "Value::Bool(edge.is_virtual())", "dynamic": "Value::Bool(edge.is_dynamic())"}
    lines = [HEADER, "use crate::value::Value;", "use graphite_storage::graph::EdgeFamily;",
             "use graphite_storage::Edge;", "",
             "pub(in crate::engine) fn relationship_field(edge: &Edge, key: &str) -> Value {",
             "    match (key, edge.family()) {"]
    for role in spec["cypherPropertiesV1"]:
        families = " | ".join("EdgeFamily::" + family["name"] for family, roles in bindings if role in roles)
        pattern = f'("{role}", {families})'
        if len(pattern) > 72:
            lines += ["        (", f'            "{role}",', "            " + families.replace(" | ", "\n            | ") + ",",
                      f"        ) => {accessors[role]},"]
        else:
            lines.append(f"        {pattern} => {accessors[role]},")
    return "\n".join([*lines, "        _ => Value::Null,", "    }", "}"]) + "\n"


def edge_outputs(root):
    spec = json.loads((root/"schema/legacy-edges.json").read_text())
    families = spec["families"]
    if [f["tag"] for f in families] != list(range(len(families))):
        raise ValueError("edge family tags must be dense and ordered")
    names = set()
    for f in families:
        keys = [f["cypherType"], *f["aliases"], *f.get("relationshipTypes", [])]
        if len(set(keys)) != len(keys) or any(not re.fullmatch("[A-Z][A-Z_0-9]*", k) or k in names for k in keys):
            raise ValueError("invalid or duplicate relationship type")
        if "relationshipTypes" in f and len(f["relationshipTypes"]) != len(f["kinds"]):
            raise ValueError("every subtype requires its relationship type")
        if "kindDescriptions" in f and len(f["kindDescriptions"]) != len(f["kinds"]):
            raise ValueError("kind descriptions must match the ordered kind list")
        if len(set(f.get("kinds", []))) != len(f.get("kinds", [])):
            raise ValueError("duplicate relationship kind")
        names.update(keys)
    return {
        root/"frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/core/LegacyEdgeVocabulary.kt":kotlin_vocabulary(spec),
        root/"frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/LegacyEdgeLayout.kt":kotlin_layout(spec),
        root/"frontend/jvm/cypher/src/main/kotlin/io/johnsonlee/graphite/cypher/LegacyRelationshipFields.kt":kotlin_cypher_properties(spec),
        root/"backend/cypher/src/engine/props/relationship_fields.rs":rust_cypher_properties(spec),
        root/"backend/storage/src/graph/legacy_edges.rs":rust_vocab(spec),
        root/"backend/storage/src/metadata/comparison_ops.rs":comparison_ops(spec),
        root/"backend/storage/src/edge_projection/definitions.json":edge_definitions(spec),
        root/"backend/storage/src/edge_projection/generated.rs":rust_projection(spec),
    }
