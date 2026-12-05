"""Versioned Protobuf wire bindings and statically typed JVM reader for the legacy graph."""
import json

NOTICE = "// Generated from schema/legacy-ir-bindings.json and the legacy node/edge catalogues."
IR = "io.johnsonlee.graphite.ir.v1."
CORE = "io.johnsonlee.graphite.core."


def camel(name):
    first, *tail = name.split("_")
    return first + "".join(word.capitalize() for word in tail)


def prop(name):
    return "`return`" if name == "return" else camel(name)


def wire_name(role, field):
    return field.get("name", role)


def validate(fields, expected):
    if set(fields) != set(expected):
        raise ValueError(f"IR roles {list(fields)} do not cover {expected}")
    numbers = [f["field"] for f in fields.values()]
    names = [wire_name(role, f) for role, f in fields.items()]
    if min(numbers, default=1) < 1 or len(set(numbers)) != len(numbers) or len(set(names)) != len(names):
        raise ValueError("duplicate or invalid IR field number/name")


def proto(spec):
    messages = {}
    for group, tag in (("nodes", "Node"), ("edges", "Edge")):
        entries = sorted(spec[group].values(), key=lambda entry: entry["oneof"])
        if len(set(x["oneof"] for x in entries)) != len(entries) or entries[0]["oneof"] <= (1 if tag == "Node" else 2):
            raise ValueError(f"IR {tag}: overlapping oneof field number")
        prefix = ["  uint32 id = 1;"] if tag == "Node" else ["  uint32 from = 1;", "  uint32 to = 2;"]
        messages[tag] = [f"message {tag} {{", *prefix, "  oneof kind {"]
        for entry in entries:
            messages[tag].append(f'    {entry["message"]} {entry["name"]} = {entry["oneof"]};')
        messages[tag] += ["  }", "}"]
    messages["EdgeBatch"] = ["message EdgeBatch {", "  repeated Edge edges = 1;", "}"]
    variants = [*spec["nodes"].values(), *spec["edges"].values(), {"message":"BranchComparison", "fields":spec["comparison"]}]
    for entry in variants:
        name = entry["message"]
        lines = ["// " + line for line in entry.get("doc", [])] + [f"message {name} {{"]
        for role, fld in entry["fields"].items():
            prefix = fld["presence"] + " " if "presence" in fld else ""
            lines.extend("  // " + line for line in fld.get("doc", []))
            lines.append(f'  {prefix}{fld["wire"]} {wire_name(role, fld)} = {fld["field"]};')
        messages[name] = lines + ["}"]
    for name, binding in spec["enums"].items():
        values = binding["values"]
        if list(values.values()).count(0) != 1 or len(set(values.values())) != len(values):
            raise ValueError(f"{name}: invalid IR enum numbers")
        messages[name] = [f"enum {name} {{", *(f"  {k} = {v};" for k, v in values.items()), "}"]
    order = spec["descriptorOrder"]
    if len(order) != len(messages) or set(order) != set(messages):
        raise ValueError("incomplete IR descriptor order")
    return "\n\n".join("\n".join(messages[n]) for n in order) + "\n\n"


def enum_mapping(spec, edges):
    enums = {e["kindEnum"]:e["kinds"] for e in edges["families"] if "kindEnum" in e}
    enums["ComparisonOp"] = edges["comparisonOperators"]
    lines = [NOTICE, "package io.johnsonlee.graphite.ir", ""]
    lines += ["import "+CORE+name for name in sorted(enums)]
    for name, options in spec["enums"].items():
        known = [k for k, number in options["values"].items() if number]
        if set(known) != set(enums[name]):
            raise ValueError(f"{name}: mismatch between IR and domain vocabulary")
        zero = next(k for k,v in options["values"].items() if v == 0)
        fn = name[0].lower() + name[1:]
        lines += ["", f"internal fun {fn}(k: {IR}{name}): {name} =", "    when (k) {"]
        lines += [f"        {IR}{name}.{k} -> {name}.{k}" for k in known]
        lines += [f"        {IR}{name}.{zero},", f'        {IR}{name}.UNRECOGNIZED -> throw IrFormatException("IR {options["error"]}")', "    }"]
    return "\n".join(lines) + "\n"


def decode(field, role, base):
    key = prop(wire_name(role, field))
    field_value = f"{base}.{key}"
    read = field["read"]
    if read == "scalar":
        expr = field_value
    elif read in ("string", "reference", "type", "method", "value", "field"):
        expr = f"{read}({field_value})"
    elif read == "enum":
        enum = field["wire"]
        expr = f"{enum[0].lower() + enum[1:]}({field_value})"
    elif read == "comparison":
        expr = f"decodeIrComparison({field_value})"
    elif read == "presentType":
        expr = f"type({field_value})"
    elif read == "origin":
        return "origin"
    elif read == "attributes":
        return f"{field_value}List.associate {{ it.name to value(it.value) }}"
    else:
        raise ValueError(f"unknown IR reader {read}")
    if field.get("presence") == "repeated":
        return f"{field_value}List.map(::{read})"
    if field.get("presence") == "optional" or read == "presentType":
        return f"if ({base}.has{key[0].upper()+key[1:]}()) {expr} else null"
    return expr


def decode_records(spec, nodes, edges):
    lines = [NOTICE, "package io.johnsonlee.graphite.ir", ""]
    imports = {"Node", "NodeId", "Edge", "BranchComparison"} | set(spec["nodes"]) | set(spec["edges"])
    lines += ["import "+CORE+name for name in sorted(imports)]
    fields = spec["comparison"]
    validate(fields, ["operator", "comparand"])
    args = ", ".join(decode(fields[k], k, "p") for k in ("operator","comparand"))
    lines += ["", f"private fun IrReader.decodeIrComparison(p: {IR}BranchComparison) =",
              f"    BranchComparison({args})"]
    for group, tag in (("nodes", "Node"), ("edges", "Edge")):
        inputs = nodes if group == "nodes" else edges["families"]
        params = "id: NodeId" if tag == "Node" else "from: NodeId, to: NodeId"
        lines += ["", '@Suppress("CyclomaticComplexMethod", "LongMethod") // Static protobuf oneof dispatch.',
                  f"internal fun IrReader.decodeIr{tag}(input: {IR}{tag}, {params}): {tag} =",
                  "    when (input.kindCase) {"]
        for family in inputs:
            host = family.get("edgeClass", family["name"])
            binding = spec[group][host]
            roles = ([f["name"] for f in family["fields"]] + [f["name"] for f in family.get("additionalRoles", []) if f["source"] != "null"]
                     if tag == "Node" else family["fields"])
            fields = binding["fields"]
            validate(fields, roles)
            lines.append(f'        {IR}{tag}.KindCase.{binding["name"].upper()} -> {{')
            if binding.get("since", 1) > 1:
                lines.append(f'            requireIrVersion({binding["since"]})')
            if fields:
                lines.append(f'            val p = input.{prop(binding["name"])}')
            for version in sorted({f.get("since", 1) for f in fields.values()} - {1}):
                checks = []
                for k, f in fields.items():
                    if f.get("since") == version:
                        if f.get("presence") != "optional":
                            raise ValueError("version-gated field must track presence")
                        acc = prop(wire_name(k,f))
                        checks.append(f"p.has{acc[0].upper()+acc[1:]}()")
                lines.append(f'            if ({" || ".join(checks)}) requireIrVersion({version})')
            args = ["id"] if tag == "Node" else ["from", "to"]
            if "origin" in roles:
                lines += [f'            val ordinal = {decode(fields["ordinal"], "ordinal", "p")}',
                          f'            val origin = if (p.hasOrigin()) derivedOrigin(ordinal, p.{prop(wire_name("origin", fields["origin"]))}) else null']
            args += [k if k in ("ordinal","origin") else decode(fields[k], k, "p") for k in roles]
            code = f'{host}(' + ", ".join(args) + ")"
            if len(code) > 95:
                code = f'{host}(\n                ' + ',\n                '.join(args) + ')'
            if host == "AnnotationNode":
                code += ".also(::registerAnnotation)"
            lines.extend(["            "+code, "        }"])
        no_kind = 'IR node ${input.id} has no kind' if tag == "Node" else 'IR edge ${input.from} -> ${input.to} has no kind'
        lines += [f"        {IR}{tag}.KindCase.KIND_NOT_SET ->", f'            throw IrFormatException("{no_kind}")', "    }"]
    return "\n".join(lines) + "\n"


def ir_outputs(root, nodes):
    edges = json.loads((root / "schema/legacy-edges.json").read_text())
    spec = json.loads((root / "schema/legacy-ir-bindings.json").read_text())
    if (spec["versions"] != [1,2] or set(spec["nodes"]) != {n["name"] for n in nodes}
            or set(spec["edges"]) != {e["edgeClass"] for e in edges["families"]}):
        raise ValueError("IR binding must cover every legacy family")
    directory = root / "frontend/jvm/ir/src/main/kotlin/io/johnsonlee/graphite/ir"
    path = root / "ir/graphite_ir.proto"
    before, after = path.read_text().split("// BEGIN GENERATED LEGACY GRAPH IR\n")
    _, tail = after.split("// END GENERATED LEGACY GRAPH IR\n")
    content = before + "// BEGIN GENERATED LEGACY GRAPH IR\n" + NOTICE + "\n" + proto(spec) + "// END GENERATED LEGACY GRAPH IR\n" + tail
    return {path: content, directory/"IrEnumMapping.kt":enum_mapping(spec,edges),
            directory/"IrRecordBindings.kt":decode_records(spec,nodes,edges)}
