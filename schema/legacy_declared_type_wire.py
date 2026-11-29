"""Generate the host-specialized GTY layouts; validation and lazy atom access stay native."""


def walk_type(fields, grammar):
    return [grammar[kind](name) for name, kind in fields.items()]


def extended_types(layout):
    k, r, erased = {}, {}, {}
    plain, structural = layout["rows"]["type_plain"], layout["structural_type"]
    scalar = {
        "text": lambda n: f"text(type.{n}, strings)",
        "scope_text": lambda n: f"text(type.{n}, strings)",
        "optional": lambda n: f"writeInt(type.{n} ?: -1)",
        "references": lambda n: f"ids(type.{n})",
        "kind_tag": lambda n: "writeByte(DECLARED_TYPE_KINDS.indexOf(type.kind))",
        "variance_tag": lambda n: "writeByte(DECLARED_TYPE_VARIANCES.indexOf(type.variance))",
        "scope_tag_reserved": lambda n: "structural.write(this, type.scope)",
        "optional_text_id": lambda n: "writeInt(if (type.name.isEmpty()) -1 else strings(type.name))",
        "scope_target": lambda n: "writeInt(structural.target(type.scope))",
    }
    skip = {"text":lambda n:"skipText()", "scope_text":lambda n:"skipText()",
            "optional":lambda n:"optionalReference(typeCount)", "references":lambda n:"skipIds(typeCount)",
            "kind_tag":lambda n:'require(bytes.readDeclaredTypeByte() in DECLARED_TYPE_KINDS.indices) { "Invalid graph.types kind tag" }',
            "variance_tag":lambda n:'require(bytes.readDeclaredTypeByte() in DECLARED_TYPE_VARIANCES.indices) { "Invalid graph.types variance tag" }',
            "scope_tag_reserved":lambda n:"val tag = bytes.readDeclaredTypeByte()\nbytes.readDeclaredTypeReserved()",
            "optional_text_id":lambda n:"val name = int()\nif (name != -1) checkNotNull(strings).validateId(name)",
            "scope_target":lambda n:"checkNotNull(structural).validate(tag, int())"}
    def branch(grammar):
        def lines(shape):
            return ["    " + line for field in walk_type(shape,grammar) for line in field.splitlines()]
        return "\n".join(["if (structural == null) {",*lines(plain),"} else {",*lines(structural),"}"])
    k["type-write"], k["type-skip"] = branch(scalar), branch(skip)
    reads = {"kind_tag":lambda n:f"val {n} = DECLARED_TYPE_KINDS[bytes.readDeclaredTypeByte()]",
             "variance_tag":lambda n:f"val {n} = DECLARED_TYPE_VARIANCES[bytes.readDeclaredTypeByte()]",
             "scope_tag_reserved":lambda n:"val tag = bytes.readDeclaredTypeByte()\nbytes.readDeclaredTypeReserved()",
             "optional_text_id":lambda n:f'val {n} = int().let {{ if (it == -1) "" else checkNotNull(strings).text(it) }}',
             "scope_target":lambda n:'val target = int()\nval scope = if (resolveScope) checkNotNull(structural).render(tag, target) else if (tag == 0) "" else "unresolved"',
             "optional":lambda n:f"val {n} = optionalId()", "references":lambda n:f"val {n} = ids()"}
    k["type-structural-read"] = "\n".join(walk_type(structural,reads) + ["return DeclaredType(kind, name, scope, owner, component, variance, arguments)"])
    # Preserve the Rust four-byte tag read and its exact bounded checks.
    tags = list(structural.items())[:3]
    if sorted(t for _,t in tags) != sorted(["kind_tag","variance_tag","scope_tag_reserved"]):
        raise ValueError("structural tags must fit their packed prefix")
    pos = 0
    take = ["let tags = self.take(4)?;"]
    for name, kind in tags:
        take.append(f"let {name} = tags[{pos}];")
        pos += 1
        if kind == "scope_tag_reserved":
            reserved = pos
            pos += 1
    take.extend([f"if usize::from(kind) >= crate::sidecar_wire::TYPE_KINDS.len()",
                 "    || usize::from(variance) >= crate::sidecar_wire::TYPE_VARIANCES.len()",
                 f"    || tags[{reserved}] != 0", "{", "    return Err(TypeError(",
                 '        "invalid structural type tags or reserved byte".into(),',"    ));","}"])
    for name, kind in list(structural.items())[3:]:
        if kind == "optional_text_id":
            take.extend(["let name = self.int()?;", "let name = match name {","    -1 => usize::MAX,", "    0.. => {",
                         "        self.shared", '            .expect("structural strings context")', "            .strict_get(name as usize)",
                         "            .map_err(|error| TypeError(error.to_string()))?;", "        name as usize", "    }",
                         '    _ => return Err(TypeError("invalid optional name string ID".into())),', "};"])
        else:
            exp = {"scope_target":"scope_reference(scope_tag)", "optional":"optional(count)", "references":"references(count)"}[kind]
            take.append(f"let {name} = self.{exp}?;")
    take.extend(["Ok(TypeExpr {", "    kind: kind as usize,", "    variance: variance as usize,", "    name,", "    scope,", "    owner,", "    component,", "    arguments,", "})"])
    r["type-structural-read"] = "\n".join(take)
    kw,kr,ks,rr = [],[],[],["Ok(TypeParameter {"]
    for n, kind in layout["formal"].items():
        if kind == "text":
            kw.append(f"text(parameter.{n}, strings)"); kr.append(f"{n} = text()"); ks.append("skipText()"); rr.append(f"    {n}: self.string()?,")
        elif kind == "formal_scope":
            kw.append("if (structural == null) text(parameter.scope, strings) else structural.write(this, parameter.scope, formal = true)")
            kr.append("scope = if (structural == null) text() else checkNotNull(structural).readFormal(bytes)")
            ks.extend(["if (structural == null) skipText() else {","    val tag = bytes.readDeclaredTypeByte()","    repeat(StructuralDeclaredTypeWire.FORMAL_RESERVED_BYTES) { bytes.readDeclaredTypeReserved() }","    checkNotNull(structural).validate(tag, int())","}"])
            rr.extend(["    scope: if self.structural {","        let tag = self.take(1)?[0];","        if self.take(3)? != [0, 0, 0] {",'            return Err(TypeError("nonzero reserved formal bytes".into()));',"        }","        self.scope_reference(tag)?","    } else {","        self.string()? as u64","    },"])
        elif kind == "references":
            kw.append(f"ids(parameter.{n})"); kr.append(f"{n} = ids()");ks.append("skipIds(typeCount)");rr.append(f"    {n}: self.references(count)?,")
        else: raise ValueError(kind)
    k["formal-write"],k["formal-skip"],r["formal-read"] = "\n".join(kw),"\n".join(ks),"\n".join(rr+["})"])
    k["formal-read"] = "TypeParameter(\n" + ",\n".join("    "+x for x in kr) + "\n)"
    kw,kr,rr = [],[],[]
    for n,kind in layout["member_key"].items():
        if kind == "text":
            kw.append(f"text(key.{n}, strings)");kr.append(f"val {n} = text()")
        elif kind == "literal_or_erased":
            kw.append("if (erased == null) text(key.descriptor, strings) else writeInt(erased)")
            kr.extend(["val erased = structural?.erased", "val descriptor = if (erased == null) text() else if (method) erased.method(int()) else erased.field(int())"])
        else: raise ValueError(kind)
        rr.append(f"let {n} = self.string()?;")
    k["key-write"],k["key-read"] = "\n".join(kw),"\n".join(kr+["return MemberTypeKey(owner, name, descriptor)"])
    r["key-read"] = "\n".join(rr+["Ok([owner, name, descriptor])"])
    for row, maximum in [("field","count"),("method","table.signatures.len()")]:
        fields = layout["member_key"]
        values = ["r.string()?" if kind == "text" else f"r.reference({maximum})?" for kind in fields.values()]
        if row == "field":
            r["erased-field-key"] = "let key = [" + ", ".join(values) + "];"
        else:
            r["erased-method-key"] = "[\n" + "\n".join(f"    {v}," for v in values) + "\n]"
    kw, kr, rr = [], [], []
    for n,kind in layout["erased_signature"].items():
        if kind == "references":
            kw.extend(["output.writeInt(signature.parameters.size)","signature.parameters.forEach(output::writeInt)"])
            kr.extend(["val parameters = bytes.int","require(parameters >= 0 && parameters <= (bytes.remaining() - Int.SIZE_BYTES) / Int.SIZE_BYTES) {",'    "Invalid erased signature parameter count"','}',"repeat(parameters) { raw.length(bytes.int, utf8 = true) }"])
            rr.extend(["let parameters: Vec<u32> = self","    .references(types.len())?","    .into_iter()","    .map(|row| row as u32)","    .collect();"])
        elif kind == "reference":
            kw.append("output.writeInt(signature.returns)");kr.append("raw.length(bytes.int, utf8 = true, allowVoid = true)");rr.append("let returns = self.reference(types.len())?;")
        else: raise ValueError(kind)
    erased["signature-write"],erased["signature-validate"],r["signature-read"]="\n".join(kw),"\n".join(kr),"\n".join(rr)
    return k, r, erased
