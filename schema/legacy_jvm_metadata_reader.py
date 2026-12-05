"""Emit specialized JVM metadata readers from ordered wire roles and explicit host projections."""
import re

SCALARS = {
    "text": ("String", "strings.get(dis.readInt())"),
    "method": ("MethodDescriptor", "readGraphMethodDescriptor(dis, strings)"),
    "node": ("Int", "dis.readInt()"),
    "i32": ("Int", "dis.readInt()"),
    "comparison_operator": ("ComparisonOp", "ComparisonOp.entries[dis.readInt()]"),
    "literal": ("Any?", "readGraphValue(dis, strings, formatVersion)"),
    "annotation_literal": ("Any?", "readGraphAnnotationValue(dis, strings, formatVersion)"),
}


def camel(key):
    head, *rest = key.split("_")
    return head + "".join(part.capitalize() for part in rest)


def indent(lines):
    return ["    " + line for line in lines]


def read_field(spec, host, variable):
    """Return a Kotlin type and statements declaring the variable at the current read position."""
    if isinstance(spec, str) and not host:
        typ, expr = SCALARS[spec]
        return typ, [f"val {variable} = {expr}"]
    element = spec["list"]
    if "map" in host:
        return read_map(element["record"], host, variable, 1)
    if host == {"intArray": True} and element == "node":
        return "IntArray", [f"val {variable} = IntArray(dis.readInt()) {{ dis.readInt() }}"]
    if host == {"set": "TypeDescriptor"} and element == "text":
        return "Set<TypeDescriptor>", [f"val {variable} = (0 until dis.readInt()).map {{ TypeDescriptor(strings.get(dis.readInt())) }}.toSet()"]
    if not host and isinstance(element, str):
        typ, expr = SCALARS[element]
        return f"List<{typ}>", [f"val {variable} = (0 until dis.readInt()).map {{ {expr} }}"]
    raise ValueError(f"Unsupported JVM metadata field: {spec!r}, {host!r}")


def read_roles(fields, host):
    custom = host.get("fields", {})
    if not custom.keys() <= fields.keys():
        raise ValueError("JVM metadata overrides an unknown role")
    types, body = {}, []
    for key, spec in fields.items():
        types[key], statements = read_field(spec, custom.get(key, {}), camel(key))
        body.extend(statements)
    return types, body


def map_role(role, types):
    key, dot, projection = role.partition(".")
    typ = types[key]
    if dot:
        if (typ, projection) != ("MethodDescriptor", "identity"):
            raise ValueError(f"Unsupported JVM metadata key projection: {role}")
        return "String", camel(key) + ".identity"
    return typ, camel(key)


def read_map(fields, host, variable, since):
    if not host.keys() <= {"map", "fields", "target"}:
        raise ValueError(f"Unsupported JVM metadata map binding: {host}")
    layout = host["map"]
    if set(layout) != {"key", "value"} or {role.split(".")[0] for role in layout.values()} != set(fields):
        raise ValueError(f"JVM map binding must consume each wire role: {layout}")
    types, body = read_roles(fields, host)
    key_type, key = map_role(layout["key"], types)
    value_type, value = map_role(layout["value"], types)
    args = f"{key_type}, {value_type}"
    loop = ["repeat(dis.readInt()) {"] + indent(body + [f"{variable}[{key}] = {value}"]) + ["}"]
    if since > 1:
        loop = [f"if (formatVersion >= {since}) {{"] + indent(loop) + ["}"]
    return f"Map<{args}>", [f"val {variable} = mutableMapOf<{args}>()"] + loop


def read_fixed(families):
    if families[0]["fields"] != {"method": "method"} or families[0]["since"] != 1:
        raise ValueError("The method-count prefix reader requires the unversioned first method inventory")
    lines = ["fun methodCount(dis: DataInput): Int {",
             "    NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_METADATA)", "    return dis.readInt()", "}", "",
             "fun read(dis: DataInput, strings: StringTable): GraphMetadata {",
             "    val formatVersion = NodeSerializer.readHeader(dis, NodeSerializer.MAGIC_METADATA)"]
    targets = []
    for family in families:
        fields, host, since = family["fields"], family["jvmRead"], family["since"]
        target = host["target"]
        targets.append(target)
        if "map" in host:
            _, body = read_map(fields, host, target, since)
        else:
            if not host.keys() <= {"target", "construct", "fields"}:
                raise ValueError(f"Unsupported JVM metadata constructor binding: {host}")
            layout = host["construct"]
            if set(re.findall(r"\$(\w+)", layout)) != set(fields):
                raise ValueError("JVM constructor must consume every metadata role")
            _, roles = read_roles(fields, host)
            expr = re.sub(r"\$(\w+)", lambda match: camel(match[1]), layout)
            start = "(0 until dis.readInt()).map {" if since == 1 else f"if (formatVersion >= {since}) (0 until dis.readInt()).map {{"
            end = "}" if since == 1 else "} else emptyList()"
            body = [f"val {target} = {start}"] + indent(roles + [expr]) + [end]
        lines.extend(indent(body))
    lines += ["    return GraphMetadata("] + [f"        {key} = {key}," for key in targets] + ["    )", "}"]
    return lines


def read_optional(families):
    declarations, cases, targets, lazy = [], [], [], []
    for family in families:
        host, fields = family["jvmRead"], family["fields"]
        target = host["target"]
        targets.append(target)
        header = f'0x{family["header"]:08x}'
        cases.append(f"            {header} -> {{")
        if host["optional"] == "digest" and list(fields.values()) == ["sha256"] and not family["counted"]:
            declarations.append(f"    var {target}: ByteArray? = null")
            cases.extend([f"                {target} = readTrailerDigest(dis)", f"                {target} != null"])
        elif host["optional"] == "lazyIdentities" and fields == {"member": "text", "fingerprint": "fingerprint"} and family["counted"]:
            declarations.append(f"    var {target}: Map<String, String> = emptyMap()")
            cases.extend(["                val loaded = readSyntheticIdentities(dis, strings)",
                          f"                if (loaded != null) {target} = loaded", "                loaded != null"])
            widths = {"text": "Int.SIZE_BYTES", "fingerprint": "NodeSerializer.FINGERPRINT_BYTES"}
            byte_width = " + ".join(widths[typ] for typ in fields.values())
            lazy += [f"const val SYNTHETIC_ENTRY_BYTES = {byte_width}", "",
                     "fun decodeIdentities(count: Int, records: ByteArray, strings: StringTable): Map<String, String> {",
                     "    val buffer = ByteBuffer.wrap(records)", "    val fingerprint = ByteArray(NodeSerializer.FINGERPRINT_BYTES)",
                     "    val result = LinkedHashMap<String, String>(count * 2)", "    repeat(count) {"]
            for typ in fields.values():
                lazy += ["        val member = strings.get(buffer.int)" if typ == "text" else "        buffer.get(fingerprint)"]
            lazy += ["        result[member] = encodeGraphFingerprint(fingerprint)", "    }", "    return result", "}"]
        else:
            raise ValueError(f"Unsupported JVM optional metadata binding: {family['name']}")
        cases += ["            }"]
    return ["fun optional(dis: DataInput, strings: StringTable, metadata: GraphMetadata): GraphMetadata {"] + declarations + [
        "    var more = true", "    while (more) {", "        more = when (readOptionalHeader(dis)) {"] + cases + [
        "            else -> false", "        }", "    }", "    return metadata.copy("] + [
            f"        {target} = {target}," for target in targets] + ["    )", "}", ""] + lazy


def kotlin_reader(families):
    return read_fixed([family for family in families if "header" not in family]) + [""] + read_optional(
        [family for family in families if "header" in family])
