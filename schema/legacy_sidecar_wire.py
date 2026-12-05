"""Versioned wire field walks for optimized legacy sidecar consumers."""
import re
import json
from legacy_declared_type_wire import extended_types


def update_regions(path, generated):
    """Keep the host's typed entry points and validation; replace only its structural field walks."""
    source = path.read_text()
    found = set()
    def replace(match):
        indent, key = match.groups()
        if key in found:
            raise ValueError(f"{path}: duplicate sidecar binding {key}")
        found.add(key)
        lines = generated[key].splitlines()
        return (match[0].splitlines()[0] + "\n" +
                "\n".join(indent + line for line in lines) + "\n" + indent + "// END generated sidecar " + key)
    result = re.sub(r"^( *)// BEGIN generated sidecar ([\w-]+)\n.*?^ *// END generated sidecar \2$", replace, source,
                    flags=re.MULTILINE | re.DOTALL)
    if found != set(generated):
        raise ValueError(f"{path}: missing sidecar bindings {set(generated) - found}")
    return result


def camel(name):
    first, *rest = name.split("_")
    return first + "".join(word.capitalize() for word in rest)


def resource(layout):
    kr, kw, rr, strict, validate = [], [], [], [], []
    for field, kind in layout["entry"].items():
        # The old ordinary Rust reader clamps negative lengths and decodes text lossily.
        rr.append("let size = c.i32()?.max(0) as usize;")
        if kind == "utf8":
            validate.append("text()")
            kr.append(f"val {field} = readString(dis)")
            kw.append(f"writeString(dos, resource.{field})")
            rr.append(f"let {field} = String::from_utf8_lossy(c.bytes(size)?).into_owned();")
            strict.append(f"let {field} = text(&mut c, out.control)?;")
        elif kind == "bytes":
            validate.append("input.skipNBytes(length())")
            kr.extend(["val size = dis.readInt()", "val bytes = ByteArray(size)", "dis.readFully(bytes)"])
            kw.extend([f"dos.writeInt(resource.{field}.size)", f"dos.write(resource.{field})"])
            rr.append(f"let {field} = c.bytes(size)?.to_vec();")
            strict.append(f"let {field} = blob(&mut c)?;")
        else:
            raise ValueError(f"unsupported resource field {kind}")
    return ({"resource-read": "\n".join(kr), "resource-write": "\n".join(kw), "resource-validate": "\n".join(validate)},
            {"resource-read": "\n".join(rr)}, {"resource-read": "\n".join(strict)})


def completeness(layout):
    kotlin, rust = {}, {}
    methods = {"strings": "Strings", "boolean": "Boolean", "optional": "Optional", "budget": "Int"}
    kr, kw, rr = [], [], []
    for field, kind in layout["scope"].items():
        method = methods[kind]
        prop = camel(field)
        kr.append(f"{prop} = input.read{method}()" + (".takeIf { it != NO_BUDGET }" if kind == "budget" else ""))
        kw.append(f"out.write{method}(scope.{prop}" + (" ?: NO_BUDGET)" if kind == "budget" else ")"))
        if kind == "strings":
            rr.append(f'self.options("{field}", out)?;')
        else:
            name = {"boolean": "libraries", "budget": "budget", "optional": "platform"}[kind]
            read = "int" if kind == "budget" else kind
            rr.append(f"let {name} = self.{read}()?;")
    kotlin.update({"scope-read": ",\n".join(kr), "scope-write": "\n".join(kw)})
    rust["scope-read"] = "\n".join(rr)
    dictionaries = layout["dictionaries"]
    enum = {"status": "AnalysisStatus", "role": "ArtifactRole", "gap": "CallSiteGap"}
    names = {"status": "statuses", "role": "roles", "gap": "gaps"}
    kotlin["dictionary-write"] = "\n".join(f"out.writeStrings({enum[k]}.entries.map {{ it.name }})" for k in dictionaries)
    kotlin["dictionary-read"] = "\n".join(
        f'val {names[k]} = input.readStrings().map {{ named(it, {enum[k]}.entries, "{k}") }}' for k in dictionaries)
    rust["dictionary-order"] = 'let domains = [' + ', '.join(f'"{k}"' for k in dictionaries) + '];'
    rust["dictionary-bind"] = 'let [' + ', '.join(names[k] for k in dictionaries) + '] = dictionaries;'
    containers = {"artifact": ("artifacts", "artifact", "ArtifactEvidence", 0), "class": ("classes","evidence","ClassEvidence",1),
                  "method": ("methods","evidence","MethodEvidence",2)}
    for row, fields in layout["rows"].items():
        table, value, cls, tag = containers[row]
        kw, kr, rr = [], [], []
        for field, kind in fields.items():
            prop = camel(field)
            if kind == "unique_text":
                kr.append(f"val {prop} = input.readUTF()")
                kw.append(f"out.writeUTF({prop})")
                rr.append(f"let name = self.unique(&mut keys, {tag})?;")
            elif kind in enum:
                kr.append(f"val {prop} = {names[kind]}[input.code({names[kind]})]")
                kw.append(f"out.writeByte({value}.{prop}.ordinal)")
                rr.append(f'let {field} = self.code(s, "{kind}", {names[kind]})?;')
            else:
                kr.append(f"val {prop} = input.read{methods[kind]}()")
                kw.append(f"out.write{methods[kind]}({value}.{prop})")
                rr.append(f'let {"multi" if field == "multi_release" else field} = self.{kind}()?;')
        key = next(k for k,t in fields.items() if t == "unique_text")
        kr.append(f"{table}[{key}] = {cls}(" + ", ".join(f"{camel(k)} = {camel(k)}" for k in fields if k != key) + ")")
        kotlin[row+"-read"] = "\n".join(kr)
        kotlin[row+"-write"] = "\n".join(kw)
        rust[row+"-read"] = "\n".join(rr)
    group_fields = {
        "unique_text": ("out.writeUTF(name)", "val name = input.readUTF()", "self.duplicate_name(i, &mut keys, out)?;"),
        "string_list": ("out.writeStrings(sources)", "val sources = input.readStrings()", "self.duplicate_sources(i, out)?;"),
        "node": ("out.writeInt(id)", "val id = input.readInt()", "let id = self.gap_node(&mut keys, nodes, out.control)?;"),
        "gap_code": ("out.writeByte(gap.ordinal)", "val gap = gaps[input.code(gaps)]", 'let reason = self.code(s, "gap", gaps)?;'),
    }
    for group, fields in layout["groups"].items():
        parts = [group_fields[k] for k in fields.values()]
        kotlin[group+"-write"] = "\n".join(v[0] for v in parts)
        store = {"duplicate": "duplicates[name] = sources", "gap": "callSiteGaps[id] = gap"}[group]
        kotlin[group+"-read"] = "\n".join([*(v[1] for v in parts), store])
        rust[group+"-read"] = "\n".join(v[2] for v in parts)
    return kotlin, rust


def types(layout):
    kotlin, rust = {}, {}
    for row, fields in layout["rows"].items():
        key = row.replace("_", "-")
        rs = {"text":"string()", "scope_text":"string()? as u64", "optional":"optional(count)",
              "references":"references(count)", "reference":"reference(count)", "parameters":"parameters(count)"}
        ks = {"text":"text()", "scope_text":"text()", "optional":"optionalId()", "references":"ids()",
              "reference":"int()", "parameters":"parameters()"}
        cls = {"type_plain":"TypeExpr", "method":"MethodTypes", "class":"ClassTypes"}[row]
        rr = [cls + " {" if row == "type_plain" else f"let {row} = {cls} {{"]
        for name, kind in fields.items():
            rr.append(f'    {name}: r.{rs[kind]}' + (',' if kind == "scope_text" else '?,'))
        rr.append("}" if row == "type_plain" else "};")
        rust[key+"-read"] = "\n".join(rr)
        props = {"parameters":"parameterTypes", "returns":"returnType", "superclass":"superType"}
        arguments = ",\n".join(f"    {props.get(n,camel(n))} = {ks[k]}" for n,k in fields.items())
        if row == "type_plain":
            kotlin[key+"-read"] = f"if (structural == null) return DeclaredType(\n{arguments}\n)"
            continue
        jname = {"method":"method", "class":"classTypes"}[row]
        kotlin[key+"-read"] = f"fun {jname}() = {cls}(\n{arguments}\n)"
        skip = {"optional":"optionalReference", "references":"skipIds","reference":"reference","parameters":"skipParameters"}
        kotlin[key+"-skip"] = "\n".join(f"{skip[k]}(typeCount)" for k in fields.values())
        host = "type" if row == "class" else "method"
        props = {"parameters":"parameterTypes", "returns":"returnType", "superclass":"superType"}
        kw = []
        for name, kind in fields.items():
            prop = f"{host}.{props.get(name,camel(name))}"
            kw.append("out." + {"optional":f"writeInt({prop} ?: -1)", "references":f"ids({prop})",
                               "reference":f"writeInt({prop})", "parameters":f"parameters({prop}, strings, structural)"}[kind])
        kotlin[key+"-write"] = "\n".join(kw)
    return kotlin, rust


def wire_outputs(root, wire):
    rust = root / "backend/storage/src"
    sidecar = rust / "facts/sidecars"
    jvm = root / "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph"
    a,b,c = resource(wire["resources"])
    ck,cr = completeness(wire["completeness"])
    tk,tr = types(wire["types"])
    more_k, more_r, erased = extended_types(wire["types"])
    tk.update(more_k)
    tr.update(more_r)
    fields = wire["branches"]["write"]
    width = len(fields) * 4
    names = {"statement_ordinal":"ordinal", "local":"local", "constant":"constant"}
    lines = []
    for i,(field,t) in enumerate(fields.items()):
        lines.extend([f"fn {names[field]}(t: &Triple) -> {t} {{",
                      f"    {t}::from_be_bytes(t[{4*i}..{4*i+4}].try_into().unwrap())", "}"])
    br = {"triple": f"type Triple = [u8; {width}];", "triple-read": "\n".join(lines)}
    sides = wire["branches"]["sides"]
    if sorted(sides) != [False, True]:
        raise ValueError("each branch requires two distinct sides")
    side_vars = ["yes" if side else "no" for side in sides]
    br["sides-read"] = "\n".join(f"let {v} = entries(&mut side_cursor)?;" for v in side_vars)
    sides_k = {"sides-read": "repeat(scopeCount) {\n" +
               "\n".join(f"    val {v} = validator.readSide(buffer)" for v in side_vars) + "\n    scopes += yes to no\n}",
               "sides-write": "\n".join(f"putPackedDefinitions(buffer, scope.{str(side).lower()}Definitions)" for side in sides)}
    paths = {jvm / "BranchDefinitionCodec.kt": sides_k, rust / "metadata.rs": b, sidecar / "resources.rs": c, jvm / "PersistedResourceAccessor.kt": a,
             jvm / "AnalysisCompletenessStore.kt": ck, sidecar / "completeness.rs": cr,
             jvm / "ErasedDeclaredTypes.kt": erased, jvm / "DeclaredTypeStore.kt": tk, rust / "types.rs": tr, sidecar / "branches.rs": br}
    tags = wire["types"]
    paths[jvm / "StructuralDeclaredTypes.kt"] = {
        "type-tags": "\n".join("internal val DECLARED_" + name + " = listOf(" +
                                ", ".join(json.dumps(v) for v in tags[key]) + ")"
                                for name, key in [("TYPE_KINDS", "kind_tags"), ("TYPE_VARIANCES", "variance_tags")])
    }
    return {path:update_regions(path, fragments) for path,fragments in paths.items()}


def wire_constants(root, wire):
    header = "// Generated from schema/legacy-sidecars.json by schema/generate_legacy_nodes.py."
    r = [header, ""]
    k = [header, "package io.johnsonlee.graphite.core", "", "/** Physical constants shared with the native sidecar reader. */", "object LegacySidecarLayout {"]
    for group, detail in wire.items():
        prefix = detail["prefix"]
        magic = int.from_bytes(prefix.encode("ascii") + b"\0", "big")
        versions = detail["versions"]
        if group == "types":
            for name, version in versions.items():
                symbol = "GTY_" + name.upper()
                r.append(f"pub(crate) const {symbol}: i32 = 0x{magic | version:08x};")
                k.append(f"    const val {symbol} = 0x{magic | version:08x}")
        else:
            [version] = versions
            k.extend([f"    const val {prefix}_MAGIC = 0x{magic:08x}", f"    const val {prefix}_VERSION = {version}"])
            if group == "resources":
                r.extend([f"pub(crate) const {prefix}_MAGIC: i32 = 0x{magic:08x};", f"pub(crate) const {prefix}_VERSION: u8 = {version};"])
            else:
                r.append(f"pub(crate) const {prefix}_HEADER: i32 = 0x{magic | version:08x};")
    for name, spec in [("TYPE_KINDS", "kind_tags"), ("TYPE_VARIANCES", "variance_tags")]:
        values = wire["types"][spec]
        quoted = ", ".join(json.dumps(v) for v in values)
        r.append(f"pub(crate) const {name}: [&str; {len(values)}] = [{quoted}];")
    widths = {"kind_tag":1, "variance_tag":1, "scope_tag_reserved":2, "optional_text_id":4,
              "scope_target":4, "optional":4, "references":4}
    offsets = {}
    size = 0
    for name, kind in wire["types"]["structural_type"].items():
        offsets[name] = size
        size += widths[kind]
    for label, n in [("TYPE_MIN_BYTES",size), ("NAME_OFFSET",offsets["name"]),
                     ("REFERENCES_OFFSET",offsets["owner"]), ("ARGUMENTS_OFFSET",offsets["arguments"]),
                     ("TYPE_SCOPE_TARGET_OFFSET", offsets["scope"] - offsets["scope_tag"]),
                     ("SCOPE_TAG_OFFSET",offsets["scope_tag"]),("VARIANCE_OFFSET",offsets["variance"])]:
        k.append(f"    const val GTY_{label} = {n}")
    sides = ", ".join(str(v).lower() for v in wire["branches"]["sides"])
    r.append(f"pub(crate) const BRANCH_SIDES: [bool; 2] = [{sides}];")
    fields = wire["branches"]["write"]
    k.append(f"    const val WRITE_STRIDE = {len(fields)}")
    for i, name in enumerate(fields):
        k.append(f"    const val WRITE_{name.upper()} = {i}")
    k.append("}")
    return {root / "backend/storage/src/sidecar_wire.rs": "\n".join(r) + "\n",
            root / "frontend/jvm/core/src/main/kotlin/io/johnsonlee/graphite/core/LegacySidecarLayout.kt": "\n".join(k) + "\n"}
