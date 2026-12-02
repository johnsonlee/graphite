"""Generate the strict metadata inventory decoder and its semantic definitions."""
import json
from legacy_jvm_metadata_reader import kotlin_reader
from legacy_semantic_projections import TYPES, LITERAL, field_type, ordered, record, ty

PRIMITIVES = {
    "text": (ty("string"), 4, "read_text(c, cx)?"),
    "method": (TYPES["method"], 16, "read_method(c, cx)?"),
    "node": (ty("node_ref"), 4, "read_node(c, cx)?"),
    "i32": (ty("i32"), 4, "Value::I32(c.i32()?)"),
    "comparison_operator": (ty("string"), 4, "read_operator(c)?"),
    "literal": (LITERAL, 1, "read_literal(c, cx, version, false)?"),
    "annotation_literal": (LITERAL, 1, "read_literal(c, cx, version, true)?"),
    "sha256": ({"kind":"opaque","grammar":"sha256-hex"}, 32, 'read_opaque(c, 32, "sha256-hex")?'),
    "fingerprint": ({"kind":"opaque","grammar":"graphite.synthetic-fingerprint.v1"}, 16, 'read_opaque(c, 16, "graphite.synthetic-fingerprint.v1")?'),
}

def shape(spec):
    if isinstance(spec, str):
        return PRIMITIVES[spec][0]
    if set(spec) == {"list"}:
        return ordered(shape(spec["list"]))
    if set(spec) == {"record"}:
        return record(**{key: shape(value) for key, value in spec["record"].items()})
    raise ValueError(f"unknown metadata field grammar: {spec}")

def minimum(spec):
    if isinstance(spec, str):
        return PRIMITIVES[spec][1]
    if "list" in spec:
        return 4
    return sum(minimum(value) for value in spec["record"].values())

def expression(spec):
    if isinstance(spec, str):
        return PRIMITIVES[spec][2]
    if "list" in spec:
        item = spec["list"]
        value = expression(item)
        result = value[:-1] if value.endswith("?") else f"Ok({value})"
        return f"read_list(c, cx, {minimum(item)}, |c| {result})?"
    fields = ", ".join(f'("{key}".into(), {expression(value)})' for key, value in spec["record"].items())
    return f"Value::Record(BTreeMap::from([{fields}]))"

def metadata_outputs(root):
    source = root / "schema/legacy-metadata.json"
    families = json.loads(source.read_text())
    names = set()
    definitions = []
    code = ["// Generated from schema/legacy-metadata.json by schema/generate_legacy_nodes.py.",
            "use super::*;", "", "#[rustfmt::skip]", "pub(super) fn fixed(", "    c: &mut Cursor<'_>,", "    cx: &impl ProjectionContext,", "    version: u8,", "    emit: &mut impl FnMut(usize, BTreeMap<String, Value>) -> Result<(), FactError>,", ") -> Result<Vec<u64>, FactError> {", "    let mut counts = Vec::new();"]
    for index, family in enumerate(families):
        name, fields = family["name"], family["fields"]
        if name in names or not fields or ("header" not in family and family["since"] not in (1, 3)):
            raise ValueError(f"invalid metadata family: {name}")
        names.add(name)
        definitions.append({"id":{"namespace":"graphite.legacy.metadata","name":name,"version":"1"},
                            "meaning":family["meaning"],"roles":{key:field_type(shape(value)) for key,value in fields.items()},
                            "identity":[],"dependencies":[]})
        if "header" in family:
            code.append("    counts.push(0);")
            continue
        code.extend([f'    let count = if version >= {family["since"]} {{ read_count(c, {sum(minimum(v) for v in fields.values())})? }} else {{ 0 }};',
                     "    counts.push(count as u64);", "    for _ in 0..count {", "        let fields = BTreeMap::from(["])
        code.extend(f'            ("{key}".into(), {expression(value)}),' for key,value in fields.items())
        code.extend(["        ]);", f"        emit({index}, fields)?;", "    }"])
    code.extend(["    Ok(counts)", "}", ""])
    code.extend(["#[rustfmt::skip]", "pub(super) fn trailer(", "    header: i32,", "    c: &mut Cursor<'_>,", "    cx: &impl ProjectionContext,", "    emit: &mut impl FnMut(usize, BTreeMap<String, Value>) -> Result<(), FactError>,", ") -> Result<(usize, u64), FactError> {", "    match header {"])
    for index, family in enumerate(families):
        if "header" not in family:
            continue
        fields = family["fields"]
        count = f'read_count(c, {sum(minimum(v) for v in fields.values())})?' if family['counted'] else '1'
        code.extend([f'        {family["header"]} => {{', f'            let count = {count};', "            for _ in 0..count {", "                let fields = BTreeMap::from(["])
        code.extend(f'                    ("{key}".into(), {expression(value)}),' for key,value in fields.items())
        code.extend(["                ]);", f"                emit({index}, fields)?;", "            }", f"            Ok(({index}, count as u64))", "        }"])
    code.extend(['        _ => Err(FactError::Unsupported(format!("metadata trailer {header:#010x}"))),', "    }", "}", ""])
    directory = root / "backend/storage/src/metadata_projection"
    return {root / "backend/storage/src/metadata/layout.rs": rust_metadata(families),
            directory / "generated.rs": "\n".join(code),
            directory / "definitions.json": json.dumps(definitions, indent=2)+"\n",
            root / "frontend/jvm/webgraph/src/main/kotlin/io/johnsonlee/graphite/webgraph/LegacyMetadataLayout.kt": kotlin_metadata(families)}


def kotlin_field(spec, binding, item, level, collect=False):
    """Emit direct typed operations: no runtime grammar interpretation or temporary maps."""
    if isinstance(spec, str):
        value = binding.replace("$", item)
        if collect:
            template = {"text":"dest.add({})", "method":"collectGraphMethodStrings({}, dest)",
                        "literal":"collectGraphValueString({}, dest)", "annotation_literal":"collectGraphValueString({}, dest)"}.get(spec)
        else:
            template = {"text":"dos.writeInt(strings.indexOf({}))", "method":"writeGraphMethodDescriptor(dos, {}, strings)",
                        "literal":"writeGraphValue(dos, {}, strings)", "annotation_literal":"writeGraphValue(dos, {}, strings)",
                        "node":"dos.writeInt({})", "i32":"dos.writeInt({})", "comparison_operator":"dos.writeInt({})"}[spec]
        return [] if template is None else [template.format(value)]
    if "list" in spec:
        child = f"item{level}"
        collection = binding["items"].replace("$", item)
        body = kotlin_field(spec["list"], binding["element"], child, level+1, collect)
        if collect and not body:
            return []
        prefix = [] if collect else [f"dos.writeInt({collection}.size)"]
        return prefix + [f"for ({child} in {collection}) {{"] + ["    "+line for line in body]+["}"]
    if set(spec["record"]) != set(binding):
        raise ValueError("JVM metadata record binding does not cover every field")
    return [line for key,value in spec["record"].items()
            for line in kotlin_field(value,binding[key],item,level,collect)]


def kotlin_metadata(families):
    lines = ['// Generated from schema/legacy-metadata.json by schema/generate_legacy_nodes.py.',
             '@file:Suppress("LongMethod", "MagicNumber") // Direct wire operations in catalogue order.', '',
             'package io.johnsonlee.graphite.webgraph', '',
             'import io.johnsonlee.graphite.core.BranchComparison', 'import io.johnsonlee.graphite.core.ComparisonOp',
             'import io.johnsonlee.graphite.core.MethodDescriptor', 'import io.johnsonlee.graphite.core.NodeId',
             'import io.johnsonlee.graphite.core.TypeDescriptor', 'import java.io.DataInput',
             'import java.io.DataOutputStream', 'import java.nio.ByteBuffer', '',
             'internal object LegacyMetadataLayout {']
    for collect in [True, False]:
        signature = 'fun collect(metadata: GraphMetadata, dest: MutableSet<String>) {' if collect else 'fun write(metadata: GraphMetadata, dos: DataOutputStream, strings: StringTable) {'
        lines.append('    '+signature)
        if not collect:
            lines.append('        NodeSerializer.writeHeader(dos, NodeSerializer.MAGIC_METADATA)')
        for family in families:
            if "header" in family and not collect:
                continue
            binding = family.get('jvm')
            if binding is None:
                if "header" not in family: raise ValueError('missing JVM binding')
                continue
            fields = family['fields']
            if set(fields) != set(binding['fields']):
                raise ValueError(f'{family["name"]}: JVM binding does not cover every role')
            body = [line for key,value in fields.items()
                    for line in kotlin_field(value,binding['fields'][key],'item0',1,collect)]
            if collect and not body: continue
            collection = binding['items']
            if not collect: lines.append(f'        dos.writeInt({collection}.size)')
            lines.append(f'        for (item0 in {collection}) {{')
            lines.extend('            '+line for line in body)
            lines.append('        }')
        lines.extend(['    }',''])
    lines.extend(('    ' + line) if line else '' for line in kotlin_reader(families))
    return '\n'.join(lines + ['}', ''])

def rust_item(spec, layout=None):
    if isinstance(spec, str):
        if layout is not None:
            raise ValueError(f"unexpected Rust field binding for {spec}")
        return {"text": "c.u32()?", "node": "c.u32()?", "method": "MethodDesc::read(c)?",
                "comparison_operator": "ComparisonOp::from_ordinal(c.i32()?)", "i32": "c.i32()?",
                "literal": "AnyValue::read(c, version)?",
                "annotation_literal": "AnyValue::read_annotation(c, version)?"}[spec]
    if "list" in spec:
        return rust_list(spec["list"], layout) + "?"
    fields = spec["record"]
    bindings = {}
    for entry in layout:
        name, child = (entry, None) if isinstance(entry, str) else next(iter(entry.items()))
        bindings[name] = child
    if set(bindings) != set(fields) or len(layout) != len(fields):
        raise ValueError("Rust tuple does not bind every metadata role exactly once")
    values = [rust_item(value, bindings[name]) for name, value in fields.items()]
    if list(fields) == list(bindings):
        return "(" + ", ".join(values) + ")"
    # Read in physical order and then assemble the host tuple in its own order.
    assigns = " ".join(f"let field_{name} = {expr};" for name, expr in zip(fields, values))
    result = ", ".join("field_" + name for name in bindings)
    return "{ " + assigns + " (" + result + ") }"


def rust_list(element, layout=None):
    if element in ("text", "node"):
        reader = "Cursor::u32"
    elif element == "method":
        reader = "MethodDesc::read"
    else:
        expr = rust_item(element, layout)
        reader = "|c| " + (expr[:-1] if expr.endswith("?") else f"Ok({expr})")
    return f"read_items(c, {minimum(element)}, {reader})"


def rust_metadata(families):
    lines = ["// Generated from schema/legacy-metadata.json by schema/generate_legacy_nodes.py.",
             "use super::*;", "", "#[rustfmt::skip]",
             "pub(super) fn fixed(c: &mut Cursor<'_>, m: &mut Metadata) -> Result<(), Truncated> {",
             "    let version = m.version;"]
    for family in families:
        if "header" in family:
            continue
        fields = family["fields"]
        target = family["rust"]["target"]
        indent = "    "
        if family["since"] > 1:
            lines.append(f'    if version >= {family["since"]} {{')
            indent += "    "
        if "construct" in family["rust"]:
            lines.append(f'{indent}m.{target} = read_items(c, {sum(minimum(v) for v in fields.values())}, |c| {{')
            for key, value in fields.items():
                expr = rust_item(value)
                lines.append(f'{indent}    let {key} = {expr};')
            lines += [f'{indent}    Ok({family["rust"]["construct"]})', f'{indent}}})?;']
        else:
            element = next(iter(fields.values())) if len(fields) == 1 else {"record": fields}
            layout = family["rust"]["tupleFields"]
            if len(fields) == 1:
                if layout != list(fields):
                    raise ValueError(f"{target}: expected one directly bound role")
                layout = None
            lines.append(f"{indent}m.{target} = {rust_list(element, layout)}?;")
        if family["since"] > 1:
            lines.append("    }")
    lines += ["    Ok(())", "}", "", "#[rustfmt::skip]",
              "pub(super) fn optional(c: &mut Cursor<'_>, m: &mut Metadata) {",
              "    while let Ok(header) = c.i32() {", "        let result = match header {"]
    widths = {"text":4, "fingerprint":16, "sha256":32}
    for family in families:
        if "header" not in family:
            continue
        fields = list(family["fields"].values())
        size = sum(widths[field] for field in fields)
        if family["rust"].get("discard"):
            operation = (f"c.i32().and_then(|n| c.skip(usize::try_from(n).unwrap_or(usize::MAX).saturating_mul({size})))"
                         if family["counted"] else f"c.skip({size})")
        elif fields == ["sha256"] and not family["counted"]:
            target = family["rust"]["target"]
            operation = f"c.bytes({size}).map(|bytes| m.{target} = bytes.try_into().ok())"
        else:
            raise ValueError(f'unsupported ordinary metadata trailer binding: {family["name"]}')
        lines.append(f'            {family["header"]:#010x} => {operation},')
    lines += ["            _ => break,", "        };", "        if result.is_err() { break; }", "    }", "}", ""]
    # These borrowed lookup projections bind the canonical key role and retain
    # stored encounter order; consumers decide which selected payload they need.
    for family in families:
        if family["name"] not in ("ClassOrigin", "MemberAnnotationInventory"):
            continue
        fields = family["fields"]
        layout = family["rust"]["tupleFields"]
        roles = [entry if isinstance(entry, str) else next(iter(entry)) for entry in layout]
        key = next(iter(fields))
        assert fields[key] == "text"
        key_index = roles.index(key)
        target = family["rust"]["target"]
        lines += ["#[rustfmt::skip]", "impl Metadata {", f"    pub(crate) fn visit_{target}_keys<E>(&self, mut visit: impl FnMut(usize, StrId) -> Result<(), E>) -> Result<(), E> {{",
                  f"        for (index, row) in self.{target}.iter().enumerate() {{ visit(index, row.{key_index})?; }}",
                  "        Ok(())", "    }", "}", ""]
    return "\n".join(lines)
