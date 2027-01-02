//! Versioned, language-neutral frontend interchange and persisted graph writer.
//!
//! Import is intentionally separate from graph loading: existing readers and graph
//! files retain their format. Nodes use dense IDs and at most one edge per pair,
//! matching the simple directed WebGraph representation. Both repeated relationships
//! and conflicting labels/flags on one endpoint pair are rejected before writing;
//! this importer never chooses one relation and discards another. Declaration
//! generic types are not emitted for dynamically typed JavaScript artifacts.
use crate::graph::{
    EDGE_FAMILY_CALL, INTERCHANGE_EDGE_KINDS, V3_CALL_DYNAMIC_BIT, V3_CALL_VIRTUAL_BIT,
    V3_EDGE_KIND_SHIFT,
};
use crate::io::*;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("invalid frontend interchange JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid frontend interchange: {0}")]
    Invalid(String),
    #[error("persisting frontend graph: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Method {
    declaring_class: String,
    name: String,
    parameter_types: Vec<String>,
    return_type: String,
}

#[derive(Debug, Deserialize)]
struct Record {
    id: u32,
    #[serde(flatten)]
    node: InputNode,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
enum InputNode {
    IntConstant {
        value: i32,
    },
    StringConstant {
        value: String,
    },
    DoubleConstant {
        value: f64,
    },
    BooleanConstant {
        value: bool,
    },
    NullConstant,
    /// A class literal; `value` is the JVM type descriptor (`Lsample/Payload;`, `[I`).
    ClassConstant {
        value: String,
    },
    #[serde(rename_all = "camelCase")]
    LocalVariable {
        name: String,
        var_type: String,
        method: Method,
    },
    #[serde(rename_all = "camelCase")]
    Field {
        declaring_class: String,
        name: String,
        field_type: String,
        is_static: bool,
    },
    #[serde(rename_all = "camelCase")]
    Parameter {
        index: i32,
        param_type: String,
        method: Method,
    },
    #[serde(rename_all = "camelCase")]
    Return {
        method: Method,
        actual_type: Option<String>,
    },
    CallSite {
        caller: Method,
        callee: Method,
        line: Option<i32>,
        receiver: Option<u32>,
        arguments: Vec<u32>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InputEdge {
    from: u32,
    to: u32,
    kind: String,
    #[serde(default)]
    is_virtual: bool,
    #[serde(default)]
    is_dynamic: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClassOrigin {
    class_name: String,
    origin: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InputGraph {
    version: u32,
    methods: Vec<Method>,
    nodes: Vec<Record>,
    /// Optional pairs of CallSite node ID and one-based UTF-16 column in emitted JS.
    #[serde(default)]
    call_site_columns: Vec<(u64, i32)>,
    edges: Vec<InputEdge>,
    #[serde(default)]
    class_origins: Vec<ClassOrigin>,
    /// The type hierarchy: each type with its direct supertypes (`extends` and
    /// `implements`), which the metadata stores in both directions.
    #[serde(default)]
    supertypes: Vec<TypeSupertypes>,
    /// What the frontend did with the code it was given (`docs/analysis-completeness.md`).
    /// Absent: the frontend records none, and the graph answers `null` to a status question.
    #[serde(default)]
    completeness: Option<InputCompleteness>,
    #[serde(default)]
    facts: Option<Box<serde_json::value::RawValue>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InputCompleteness {
    /// Every class (for JavaScript, a module or a class in one) the frontend read or failed to
    /// read. A class named nowhere here was never loaded and reads `EXTERNAL`.
    #[serde(default)]
    classes: Vec<ClassStatus>,
    /// Methods whose status is not `ANALYZED`; a method of `methods` without an entry was read.
    #[serde(default)]
    methods: Vec<MethodStatus>,
    /// Call sites whose callee the frontend could not resolve to a body.
    #[serde(default)]
    call_site_gaps: Vec<InputCallSiteGap>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClassStatus {
    class_name: String,
    status: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodStatus {
    method: Method,
    status: String,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InputCallSiteGap {
    id: u32,
    gap: String,
}

/// `class.name(descriptor)return`, as `MethodDesc::identity` spells a stored method.
fn method_identity(m: &Method) -> String {
    let mut out = format!("{}.{}(", m.declaring_class, m.name);
    for parameter in &m.parameter_types {
        crate::node::push_type_descriptor(parameter, &mut out);
    }
    out.push(')');
    crate::node::push_type_descriptor(&m.return_type, &mut out);
    out
}

fn validate_completeness(g: &InputGraph, c: &InputCompleteness) -> Result<(), ImportError> {
    use crate::completeness::{GAPS, STATUSES};
    let status = |name: &str| {
        if STATUSES.contains(&name) {
            Ok(())
        } else {
            Err(invalid(format!("unknown completeness status {name}")))
        }
    };
    let mut classes = HashSet::new();
    for class in &c.classes {
        status(&class.status)?;
        if !classes.insert(class.class_name.as_str()) {
            return Err(invalid(format!(
                "completeness names the class {} twice",
                class.class_name
            )));
        }
    }
    let mut methods = HashSet::new();
    for method in &c.methods {
        status(&method.status)?;
        let identity = method_identity(&method.method);
        if !methods.insert(identity.clone()) {
            return Err(invalid(format!(
                "completeness names the method {identity} twice"
            )));
        }
    }
    let mut gaps = HashSet::new();
    for gap in &c.call_site_gaps {
        if !GAPS.contains(&gap.gap.as_str()) {
            return Err(invalid(format!("unknown dispatch gap {}", gap.gap)));
        }
        let call_site = g
            .nodes
            .get(gap.id as usize)
            .is_some_and(|record| matches!(record.node, InputNode::CallSite { .. }));
        if !call_site || !gaps.insert(gap.id) {
            return Err(invalid(format!(
                "dispatch gap {} must name one call site, once",
                gap.id
            )));
        }
    }
    Ok(())
}

/// The `graph.completeness` sidecar for `c`, bound to the node data just encoded.
fn encode_completeness(
    g: &InputGraph,
    c: &InputCompleteness,
    node_data: &[u8],
) -> Result<Vec<u8>, ImportError> {
    use sha2::Digest;
    let origins: HashMap<&str, &str> = g
        .class_origins
        .iter()
        .map(|o| (o.class_name.as_str(), o.origin.as_str()))
        .collect();
    let evidence = crate::completeness::Evidence {
        classes: c
            .classes
            .iter()
            .map(|class| {
                (
                    class.class_name.clone(),
                    origins
                        .get(class.class_name.as_str())
                        .map(|o| o.to_string()),
                    class.status.clone(),
                )
            })
            .collect(),
        methods: c
            .methods
            .iter()
            .map(|m| {
                (
                    method_identity(&m.method),
                    m.status.clone(),
                    m.message.clone(),
                )
            })
            .collect(),
        call_site_gaps: c
            .call_site_gaps
            .iter()
            .map(|gap| (gap.id, gap.gap.clone()))
            .collect(),
    };
    crate::completeness::encode(&evidence, sha2::Sha256::digest(node_data).into()).map_err(invalid)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TypeSupertypes {
    #[serde(rename = "type")]
    type_name: String,
    supertypes: Vec<String>,
}

/// Validate a frontend JSON document, then create a new graph directory.
/// Existing destinations are never overwritten. Invalid input creates no files;
/// an I/O error removes the incomplete directory created by this invocation.
pub fn import_json(reader: impl Read, output: &Path) -> Result<(), ImportError> {
    import_json_with_fields(reader, output, &[])
}

/// Import a graph and its optional field columns as a single new generation.
/// The original record offsets are preserved. Shape and row validation happen
/// before the destination is created, and the final layout binds completeness.
pub fn import_json_with_fields(
    reader: impl Read,
    output: &Path,
    fields: &[crate::fields::FieldColumn],
) -> Result<(), ImportError> {
    let graph: InputGraph = serde_json::from_reader(reader)?;
    validate(&graph)?;
    let files = encode(&graph, fields)?;
    std::fs::create_dir(output)?;
    let result = files
        .into_iter()
        .try_for_each(|(name, bytes)| std::fs::write(output.join(name), bytes))
        .and_then(|()| crate::manifest::GraphManifest::write_dir(output).map(|_| ()));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(output);
    }
    result.map_err(ImportError::Io)
}

fn invalid(message: impl Into<String>) -> ImportError {
    ImportError::Invalid(message.into())
}
fn validate(g: &InputGraph) -> Result<(), ImportError> {
    match (g.version, &g.facts) {
        (1, None) | (2, Some(_)) => {}
        (1, Some(_)) => return Err(invalid("fact inventories require version 2")),
        (2, None) => return Err(invalid("version 2 requires a fact inventory")),
        _ => return Err(invalid(format!("unsupported version {}", g.version))),
    }
    if g.nodes.len() > (i32::MAX as usize - 8) / 8
        || g.edges.len() > i32::MAX as usize
        || g.methods.len() > i32::MAX as usize
        || g.class_origins.len() > i32::MAX as usize
        || g.supertypes.len() > i32::MAX as usize
    {
        return Err(invalid("graph exceeds signed 32-bit format limits"));
    }
    if let Some(completeness) = &g.completeness {
        validate_completeness(g, completeness)?;
    }
    let valid_id = |id: u32| (id as usize) < g.nodes.len();
    for (id, record) in g.nodes.iter().enumerate() {
        if record.id as usize != id {
            return Err(invalid("node IDs must be dense and ordered from zero"));
        }
        match &record.node {
            InputNode::DoubleConstant { value } if !value.is_finite() => {
                return Err(invalid("non-finite constant"))
            }
            InputNode::Parameter { index, method, .. }
                if *index < 0 || *index as usize >= method.parameter_types.len() =>
            {
                return Err(invalid("parameter index outside method signature"))
            }
            InputNode::CallSite {
                receiver,
                arguments,
                line,
                ..
            } => {
                if receiver.is_some_and(|id| !valid_id(id))
                    || arguments.iter().any(|&id| !valid_id(id))
                {
                    return Err(invalid("call site refers to missing node"));
                }
                if line.is_some_and(|n| n < 1) {
                    return Err(invalid("source line must be positive"));
                }
            }
            _ => {}
        }
    }
    for &(id, column) in &g.call_site_columns {
        let node = usize::try_from(id).ok().and_then(|i| g.nodes.get(i));
        if column < 1
            || !matches!(
                node.map(|r| &r.node),
                Some(InputNode::CallSite { line: Some(_), .. })
            )
        {
            return Err(invalid(format!("invalid source column for call site {id}")));
        }
    }
    let mut pairs = HashMap::new();
    for (index, e) in g.edges.iter().enumerate() {
        if !valid_id(e.from) || !valid_id(e.to) {
            return Err(invalid(format!(
                "edge[{index}] {} -> {} refers to a missing node",
                e.from, e.to
            )));
        }
        let label = edge_label(e)?;
        if let Some((previous_index, previous, previous_label)) =
            pairs.insert((e.from, e.to), (index, e, label))
        {
            let reason = if label == previous_label {
                "duplicate relationship"
            } else {
                "conflicting relationships"
            };
            return Err(invalid(format!(
                "{reason} at {} -> {}: edge[{previous_index}] {} and edge[{index}] {}; persisted v3 stores only one relationship per endpoint pair",
                e.from, e.to, edge_description(previous), edge_description(e)
            )));
        }
    }
    Ok(())
}

fn edge_description(e: &InputEdge) -> String {
    if e.kind == "CALL" {
        format!("CALL(virtual={}, dynamic={})", e.is_virtual, e.is_dynamic)
    } else {
        e.kind.clone()
    }
}

fn edge_label(e: &InputEdge) -> Result<u8, ImportError> {
    if e.kind == "CALL" {
        return Ok(EDGE_FAMILY_CALL
            | (u8::from(e.is_virtual) << V3_CALL_VIRTUAL_BIT)
            | (u8::from(e.is_dynamic) << V3_CALL_DYNAMIC_BIT));
    }
    if e.is_virtual || e.is_dynamic {
        return Err(invalid("call flags on non-CALL edge"));
    }
    // The families the interchange carries, as `edge-labels.txt` states them.
    for (family, kinds) in INTERCHANGE_EDGE_KINDS {
        if let Some(kind) = kinds.iter().position(|&k| k == e.kind) {
            return Ok(family | ((kind as u8) << V3_EDGE_KIND_SHIFT));
        }
    }
    Err(invalid(format!("unknown edge kind {}", e.kind)))
}

fn int(out: &mut Vec<u8>, n: usize) {
    out.extend((n as i32).to_be_bytes());
}
fn signed(out: &mut Vec<u8>, n: i32) {
    out.extend(n.to_be_bytes());
}
fn header(magic: i32, count: usize) -> Vec<u8> {
    let mut out = (magic | 3).to_be_bytes().to_vec();
    int(&mut out, count);
    out
}
fn collect_method_strings<'a>(m: &'a Method, strings: &mut HashSet<&'a str>) {
    strings.extend([m.declaring_class.as_str(), &m.name, &m.return_type]);
    strings.extend(m.parameter_types.iter().map(String::as_str));
}

fn graph_strings(g: &InputGraph) -> HashSet<&str> {
    let mut strings = HashSet::new();
    // Generated from the schema beside the writer of the same fields (`interchange_generated.rs`).
    for record in &g.nodes {
        collect_input_strings(&record.node, &mut strings);
    }
    for m in &g.methods {
        collect_method_strings(m, &mut strings);
    }
    for origin in &g.class_origins {
        strings.extend([origin.class_name.as_str(), &origin.origin]);
    }
    for entry in &g.supertypes {
        strings.insert(entry.type_name.as_str());
        strings.extend(entry.supertypes.iter().map(String::as_str));
    }
    strings
}

fn method(out: &mut Vec<u8>, m: &Method, dictionary: &HashMap<&str, usize>) {
    int(out, dictionary[m.declaring_class.as_str()]);
    int(out, dictionary[m.name.as_str()]);
    int(out, m.parameter_types.len());
    for p in &m.parameter_types {
        int(out, dictionary[p.as_str()]);
    }
    int(out, dictionary[m.return_type.as_str()]);
}

type EncodedFiles = Vec<(&'static str, Vec<u8>)>;
fn encode_dictionary(
    strings: HashSet<&str>,
) -> Result<(HashMap<&str, usize>, Vec<u8>), ImportError> {
    if strings.len() > i32::MAX as usize || strings.iter().any(|s| s.len() > i32::MAX as usize) {
        return Err(invalid("string table exceeds format limits"));
    }
    // The JVM reader expects one fastutil big-array segment, including length prefixes.
    const SEGMENT_UNITS: usize = 1 << 27;
    let too_large = || invalid("string table exceeds single-segment format limit");
    if strings.len() > SEGMENT_UNITS
        || strings.iter().map(|s| s.len() as u64).sum::<u64>() > u32::MAX as u64
    {
        return Err(too_large());
    }
    let mut encoded = Vec::with_capacity(strings.len());
    let mut total = 0;
    for text in strings {
        let remaining = SEGMENT_UNITS - total;
        // UTF-8 bytes bound the UTF-16 length from above. Only scan once more
        // when a large string might exhaust the segment, before allocating it.
        if text.len().saturating_add(2) > remaining {
            let length = text.encode_utf16().count();
            if length + 1 + usize::from(length >= 0x8000) > remaining {
                return Err(too_large());
            }
        }
        let units: Vec<_> = text.encode_utf16().collect();
        total += units.len() + 1 + usize::from(units.len() >= 0x8000);
        encoded.push((text, units));
    }
    encoded.sort_unstable_by(|a, b| a.1.cmp(&b.1));
    let dictionary = encoded
        .iter()
        .enumerate()
        .map(|(i, (text, _))| (*text, i))
        .collect();
    Ok((dictionary, encode_strings(&encoded, total)))
}

// `input_tag` and `encode_input_fields`: the record of each `InputNode`, generated from the schema.
include!("interchange_generated.rs");

fn encode(
    g: &InputGraph,
    fields: &[crate::fields::FieldColumn],
) -> Result<EncodedFiles, ImportError> {
    let (dictionary, string_file) = encode_dictionary(graph_strings(g))?;
    let sid = |out: &mut Vec<u8>, s: &str| int(out, dictionary[s]);
    let mut data = header(MAGIC_NODEDATA, g.nodes.len());
    let mut offsets = header(MAGIC_NODEOFFSETS, g.nodes.len());
    let mut index = header(MAGIC_NODEINDEX, g.nodes.len());
    let mut tags = vec![Vec::new(); crate::node::TAG_COUNT];
    for record in &g.nodes {
        let start = data.len() as i64;
        offsets.extend((start + 1).to_be_bytes());
        let tag = input_tag(&record.node);
        tags[tag as usize].push(record.id);
        index.extend(record.id.to_be_bytes());
        index.push(tag);
        index.extend(start.to_be_bytes());
        data.extend(record.id.to_be_bytes());
        data.push(tag);
        encode_input_fields(&mut data, &record.node, &dictionary);
    }
    // The header names the newest node format among the kinds written (`schema/node-records.txt`):
    // a reader that predates one of them refuses the graph instead of skipping its records.
    let present = (0..tags.len()).filter(|&tag| !tags[tag].is_empty());
    data[3] = crate::node::node_format_of(present.map(|tag| tag as u8));
    let column = if g.call_site_columns.is_empty() {
        None
    } else {
        use crate::field_ids::{NODE, NODE_CALL_SITE, NODE_CALL_SITE_COLUMN};
        use crate::fields::{FieldColumn, FieldKey};
        let key = FieldKey::new(NODE, NODE_CALL_SITE, NODE_CALL_SITE_COLUMN);
        Some(FieldColumn::sparse_i32(key, &g.call_site_columns).map_err(invalid)?)
    };
    crate::fields::append(&mut data, &offsets, fields.iter().chain(column.as_ref()))
        .map_err(invalid)?;
    let mut type_index = header(MAGIC_TYPEINDEX, tags.len());
    let mut at = 8 + tags.len() * 13;
    for (tag, ids) in tags.iter().enumerate() {
        type_index.push(tag as u8);
        int(&mut type_index, ids.len());
        type_index.extend((at as i64).to_be_bytes());
        at += ids.len() * 4;
    }
    for ids in tags {
        for id in ids {
            type_index.extend(id.to_be_bytes());
        }
    }
    let mut metadata = header(MAGIC_METADATA, g.methods.len());
    for m in &g.methods {
        method(&mut metadata, m, &dictionary);
    }
    // Supertypes as given, subtypes as their inverse, both in a fixed order; no enums.
    let mut subtypes: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    int(&mut metadata, g.supertypes.len());
    for entry in &g.supertypes {
        sid(&mut metadata, &entry.type_name);
        int(&mut metadata, entry.supertypes.len());
        for parent in &entry.supertypes {
            sid(&mut metadata, parent);
            subtypes.entry(parent).or_default().push(&entry.type_name);
        }
    }
    int(&mut metadata, subtypes.len());
    for (parent, children) in &subtypes {
        sid(&mut metadata, parent);
        int(&mut metadata, children.len());
        for child in children {
            sid(&mut metadata, child);
        }
    }
    int(&mut metadata, 0); // enums
    int(&mut metadata, g.class_origins.len());
    for origin in &g.class_origins {
        sid(&mut metadata, &origin.class_name);
        sid(&mut metadata, &origin.origin);
    }
    for _ in 0..3 {
        int(&mut metadata, 0);
    } // artifact dependencies, annotations, branches
    if let Some(facts) = &g.facts {
        let bytes = crate::facts::encode_json(facts, &|id| (id as usize) < g.nodes.len())
            .map_err(|error| invalid(error.to_string()))?;
        let length =
            i32::try_from(bytes.len()).map_err(|_| invalid("fact inventory is too large"))?;
        metadata[3] = crate::metadata::FACT_INVENTORY_VERSION;
        signed(&mut metadata, length);
        metadata.extend(bytes);
    }
    let mut adjacency = vec![Vec::new(); g.nodes.len()];
    for e in &g.edges {
        adjacency[e.from as usize].push((e.to, edge_label(e)?));
    }
    let mut bits = Bits::default();
    let mut offset_bits = Bits::default();
    let mut labels = Vec::new();
    let mut previous = 0;
    for (from, targets) in adjacency.iter_mut().enumerate() {
        offset_bits.gamma(bits.len - previous);
        previous = bits.len;
        targets.sort_unstable();
        bits.gamma(targets.len() as u64);
        let mut last = 0;
        for (i, &(to, label)) in targets.iter().enumerate() {
            let residual = if i == 0 {
                let delta = to as i64 - from as i64;
                if delta >= 0 {
                    (delta * 2) as u64
                } else {
                    (-delta * 2 - 1) as u64
                }
            } else {
                u64::from(to - last - 1)
            };
            bits.gamma(residual);
            last = to;
            labels.push(label);
        }
    }
    offset_bits.gamma(bits.len - previous);
    let properties=format!("graphclass=it.unimi.dsi.webgraph.BVGraph\nversion=0\nnodes={}\narcs={}\nwindowsize=0\nmaxrefcount=0\nminintervallength=0\nzetak=3\ncompressionflags=OUTDEGREES_GAMMA | RESIDUALS_GAMMA | OFFSETS_GAMMA\n",g.nodes.len(),g.edges.len());
    // Mappable graph/labels files cannot be empty, even for a graph without arcs.
    if bits.bytes.is_empty() {
        bits.bytes.push(0);
    }
    if labels.is_empty() {
        labels.push(0);
    }
    let mut properties = properties;
    let completeness = match &g.completeness {
        Some(c) => {
            let sidecar = encode_completeness(g, c, &data)?;
            properties.push_str(&crate::completeness::binding_properties(&sidecar));
            Some(sidecar)
        }
        None => None,
    };
    let mut files = vec![
        ("graph.nodedata", data),
        ("graph.nodeoffsets", offsets),
        ("graph.nodeindex", index),
        ("graph.typeindex", type_index),
        ("graph.metadata", metadata),
        ("graph.strings", string_file),
        ("graph.labels", labels),
        ("forward.graph", bits.bytes),
        ("forward.offsets", offset_bits.bytes),
        ("forward.properties", properties.into_bytes()),
    ];
    if let Some(sidecar) = completeness {
        files.push((crate::completeness::FILE_NAME, sidecar));
    }
    Ok(files)
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    len: u64,
}
impl Bits {
    fn bit(&mut self, bit: bool) {
        if self.len.is_multiple_of(8) {
            self.bytes.push(0);
        }
        if bit {
            *self.bytes.last_mut().unwrap() |= 1 << (7 - self.len % 8);
        }
        self.len += 1;
    }
    fn gamma(&mut self, n: u64) {
        let value = n + 1;
        let width = 64 - value.leading_zeros();
        for _ in 1..width {
            self.bit(false);
        }
        for shift in (0..width).rev() {
            self.bit((value >> shift) & 1 == 1);
        }
    }
}

// Java Object Serialization descriptors match dsiutils FrontCodedStringList and
// fastutil CharArrayFrontCodedList (serialVersionUID 1). Ratio 1 stores complete
// UTF-16 strings, preserving Java comparison order and supplementary characters.
fn encode_strings(strings: &[(&str, Vec<u16>)], total_units: usize) -> Vec<u8> {
    fn utf(out: &mut Vec<u8>, text: &str) {
        out.extend((text.len() as u16).to_be_bytes());
        out.extend(text.as_bytes());
    }
    fn class(out: &mut Vec<u8>, name: &str, uid: i64, fields: &[(u8, &str, Option<&str>)]) {
        out.push(0x72);
        utf(out, name);
        out.extend(uid.to_be_bytes());
        out.push(2);
        out.extend((fields.len() as u16).to_be_bytes());
        for &(kind, name, signature) in fields {
            out.push(kind);
            utf(out, name);
            if let Some(signature) = signature {
                out.push(0x74);
                utf(out, signature);
            }
        }
        out.extend([0x78, 0x70]);
    }
    let mut out = vec![0xac, 0xed, 0, 5, 0x73];
    class(
        &mut out,
        "it.unimi.dsi.util.FrontCodedStringList",
        1,
        &[
            (b'Z', "utf8", None),
            (
                b'L',
                "byteFrontCodedList",
                Some("Lit/unimi/dsi/fastutil/bytes/ByteArrayFrontCodedList;"),
            ),
            (
                b'L',
                "charFrontCodedList",
                Some("Lit/unimi/dsi/fastutil/chars/CharArrayFrontCodedList;"),
            ),
        ],
    );
    out.extend([0, 0x70, 0x73]);
    class(
        &mut out,
        "it.unimi.dsi.fastutil.chars.CharArrayFrontCodedList",
        1,
        &[
            (b'I', "n", None),
            (b'I', "ratio", None),
            (b'[', "array", Some("[[C")),
        ],
    );
    int(&mut out, strings.len());
    int(&mut out, 1);
    out.push(0x75);
    class(&mut out, "[[C", -7479776706070730294, &[]);
    int(&mut out, 1);
    out.push(0x75);
    class(&mut out, "[C", -5753798564021173076, &[]);
    int(&mut out, total_units);
    out.reserve(total_units * 2);
    for (_, units) in strings {
        let len = units.len();
        if len >= 0x8000 {
            out.extend((((len >> 16) as u16) | 0x8000).to_be_bytes());
        }
        out.extend((len as u16).to_be_bytes());
        for unit in units {
            out.extend(unit.to_be_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Graph, NodeKind};
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};
    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new() -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let p = std::env::temp_dir().join(format!(
                "graphite-interchange-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn fixture() -> serde_json::Value {
        let method = json!({"declaringClass":"src/测试.js", "name":"emit", "parameterTypes":["string"], "returnType":"string"});
        json!({"version":1,"methods":[method],"classOrigins":[{"className":"src/测试.js","origin":"example"}],"nodes":[
            {"id":0,"kind":"StringConstant","value":"hello 🌍\u{0000}"},
            {"id":1,"kind":"Parameter","index":0,"paramType":"string","method":method},
            {"id":2,"kind":"Return","method":method,"actualType":"string"},
            {"id":3,"kind":"CallSite","caller":method,"callee":method,"line":17,"receiver":null,"arguments":[0]},
            {"id":4,"kind":"LocalVariable","name":"message","varType":"string","method":method},
            {"id":5,"kind":"Field","declaringClass":"src/测试.js","name":"field","fieldType":"boolean","isStatic":true},
            {"id":6,"kind":"IntConstant","value":-42},
            {"id":7,"kind":"DoubleConstant","value":1.25},
            {"id":8,"kind":"BooleanConstant","value":true},
            {"id":9,"kind":"NullConstant"}],"edges":[
            {"from":0,"to":1,"kind":"PARAMETER_PASS"},
            {"from":1,"to":2,"kind":"ASSIGN"},
            {"from":2,"to":3,"kind":"RETURN_VALUE"},
            {"from":3,"to":3,"kind":"CALL","isDynamic":true},
            {"from":3,"to":0,"kind":"ASSIGN"},
            {"from":3,"to":4,"kind":"ASSIGN"}]})
    }
    #[test]
    fn call_site_columns_require_unique_located_calls_and_a_free_field_key() {
        use crate::fields::{FieldColumn, FieldKey, GraphFields};
        let temp = Temp::new();
        let path = temp.0.join("graph");
        let mut g = fixture();
        for rows in [
            json!([[0, 8]]),
            json!([[10, 8]]),
            json!([[3, 0]]),
            json!([[3, -1]]),
            json!([[3, 8], [3, 13]]),
        ] {
            g["callSiteColumns"] = rows;
            assert!(import_json(g.to_string().as_bytes(), &path).is_err());
            assert!(!path.exists());
        }
        g["callSiteColumns"] = json!([[3, 8]]);
        g["nodes"][3]["line"] = json!(null);
        assert!(import_json(g.to_string().as_bytes(), &path).is_err());
        assert!(!path.exists());
        g["nodes"][3]["line"] = json!(17);
        let input = g.to_string();
        let key = FieldKey::new(1, 12, 65536);
        let other = FieldColumn::sparse_i32(key, &[(3, 13)]).unwrap();
        assert!(import_json_with_fields(input.as_bytes(), &path, &[other]).is_err());
        assert!(!path.exists());
        import_json(input.as_bytes(), &path).unwrap();
        let graph = Graph::load(&path).unwrap();
        assert_eq!(
            graph.field(key).unwrap().unwrap().get_i32(3).unwrap(),
            Some(8)
        );
    }

    /// The graph directory committed beside the crate is what the importer writes today, so the
    /// JVM test that reads that directory (`ImporterGraphInteropTest.kt`) reads the importer's
    /// real output and not a copy that went stale. `GRAPHITE_UPDATE_IMPORTER_FIXTURE=1`
    /// rewrites it after an intended change of the importer's bytes.
    #[test]
    fn the_committed_importer_graph_is_what_the_importer_writes() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
        let committed = fixtures.join("importer-graph");
        let temp = Temp::new();
        let written = temp.0.join("graph");
        let json = std::fs::read(fixtures.join("importer-graph.json")).unwrap();
        import_json(json.as_slice(), &written).unwrap();
        let files = |dir: &Path| -> std::collections::BTreeMap<String, Vec<u8>> {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap())
                .map(|entry| {
                    let name = entry.file_name().into_string().unwrap();
                    (name, std::fs::read(entry.path()).unwrap())
                })
                .collect()
        };
        let mut now = files(&written);
        if std::env::var_os("GRAPHITE_UPDATE_IMPORTER_FIXTURE").is_some() {
            let _ = std::fs::remove_dir_all(&committed);
            std::fs::create_dir(&committed).unwrap();
            for (name, bytes) in &now {
                std::fs::write(committed.join(name), bytes).unwrap();
            }
        }
        let mut then = files(&committed);
        // The importer writes no branch comparisons: the file is not a required one, and a
        // reader that insisted on it (the JVM's did) could not open this graph.
        assert!(!now.contains_key("graph.comparisons"));
        for required in crate::container::REQUIRED_ENTRIES {
            assert!(now.contains_key(required), "{required}");
        }
        // The manifest names the producer's version, which moves with every release; it is
        // compared by what it seals.
        let sealed = |manifest: Vec<u8>| -> Vec<String> {
            String::from_utf8(manifest)
                .unwrap()
                .lines()
                .filter(|line| !line.starts_with('@'))
                .map(str::to_string)
                .collect()
        };
        let (now_manifest, then_manifest) = (
            sealed(now.remove("graph.manifest").unwrap()),
            sealed(then.remove("graph.manifest").unwrap()),
        );
        assert_eq!(
            now.keys().collect::<Vec<_>>(),
            then.keys().collect::<Vec<_>>()
        );
        for (name, bytes) in &now {
            assert!(
                bytes == &then[name],
                "{name} differs from the committed fixture; if the change is intended, run with \
                 GRAPHITE_UPDATE_IMPORTER_FIXTURE=1 and commit backend/storage/fixtures"
            );
        }
        // The committed directory is a sealed graph in its own right.
        assert_eq!(now_manifest, then_manifest);
        assert_eq!(
            crate::manifest::verify(&crate::source::GraphSource::open(&committed).unwrap())
                .unwrap(),
            Vec::<String>::new()
        );
    }

    /// `fixture()` with what a frontend recorded about it.
    fn with_completeness(completeness: serde_json::Value) -> serde_json::Value {
        let mut graph = fixture();
        graph["completeness"] = completeness;
        graph
    }

    #[test]
    fn recorded_completeness_is_persisted_bound_and_answered() {
        let abstract_method = json!({"declaringClass":"src/测试.js", "name":"later", "parameterTypes":["int[]"], "returnType":"void"});
        let graph = with_completeness(json!({
            "classes": [
                {"className": "src/测试.js", "status": "ANALYZED"},
                {"className": "src/broken.js", "status": "RESOLUTION_FAILED"}],
            "methods": [{"method": abstract_method, "status": "NO_BODY", "message": "declared only"}],
            "callSiteGaps": [{"id": 3, "gap": "DISPATCH_UNRESOLVED"}]}));
        let t = Temp::new();
        let out = t.0.join("graph");
        import_json(graph.to_string().as_bytes(), &out).unwrap();
        // Sealed with the rest of the directory, and bound to this save's node data.
        let manifest = std::fs::read_to_string(out.join("graph.manifest")).unwrap();
        assert!(manifest.contains("graph.completeness"), "{manifest}");
        let properties = std::fs::read_to_string(out.join("forward.properties")).unwrap();
        let layout = {
            use sha2::Digest;
            let digest = sha2::Sha256::digest(std::fs::read(out.join("graph.nodedata")).unwrap());
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        assert!(properties.contains(&format!("graphite.nodeLayout.sha256={layout}\n")));
        assert!(
            crate::manifest::verify(&crate::source::GraphSource::open(&out).unwrap())
                .unwrap()
                .is_empty()
        );

        let g = Graph::load(&out).unwrap();
        // A method of the graph was read; a recorded method answers its record.
        assert_eq!(
            g.analysis_status(&g.methods()[0]).unwrap(),
            Some("ANALYZED")
        );
        assert_eq!(g.dispatch_gap(3).unwrap(), Some("DISPATCH_UNRESOLVED"));
        assert_eq!(g.dispatch_gap(2).unwrap(), None);
        let evidence = &g.completeness().unwrap().unwrap().evidence;
        assert_eq!(
            evidence.status_of("src/测试.js", "src/测试.js.later([I)V", false),
            "NO_BODY"
        );
        assert_eq!(
            evidence.methods["src/测试.js.later([I)V"].1.as_deref(),
            Some("declared only")
        );
        // An analysed class without the member, a class that failed, a class never loaded.
        assert_eq!(
            evidence.status_of("src/测试.js", "src/测试.js.nope()V", false),
            "UNKNOWN_MEMBER"
        );
        assert_eq!(
            evidence.status_of("src/broken.js", "src/broken.js.f()V", false),
            "RESOLUTION_FAILED"
        );
        assert_eq!(
            evidence.status_of("lib.js", "lib.js.f()V", false),
            "EXTERNAL"
        );
        assert_eq!(
            evidence.classes["src/测试.js"],
            (Some("example".to_string()), "ANALYZED")
        );
        assert_eq!(
            evidence.classes["src/broken.js"],
            (None, "RESOLUTION_FAILED")
        );

        // The same evidence is the same file, whatever order the frontend listed it in.
        let reordered = with_completeness(json!({
            "callSiteGaps": [{"id": 3, "gap": "DISPATCH_UNRESOLVED"}],
            "methods": [{"method": abstract_method, "status": "NO_BODY", "message": "declared only"}],
            "classes": [
                {"className": "src/broken.js", "status": "RESOLUTION_FAILED"},
                {"className": "src/测试.js", "status": "ANALYZED"}]}));
        let again = t.0.join("again");
        import_json(reordered.to_string().as_bytes(), &again).unwrap();
        assert_eq!(
            std::fs::read(out.join("graph.completeness")).unwrap(),
            std::fs::read(again.join("graph.completeness")).unwrap()
        );
    }

    #[test]
    fn a_graph_without_recorded_completeness_has_no_sidecar_and_answers_nothing() {
        let t = Temp::new();
        let out = t.0.join("graph");
        import_json(fixture().to_string().as_bytes(), &out).unwrap();
        assert!(!out.join("graph.completeness").exists());
        let properties = std::fs::read_to_string(out.join("forward.properties")).unwrap();
        assert!(!properties.contains("graphite.nodeLayout"), "{properties}");
        let g = Graph::load(&out).unwrap();
        assert_eq!(g.analysis_status(&g.methods()[0]).unwrap(), None);
        assert_eq!(g.dispatch_gap(3).unwrap(), None);
        // An empty record is still a record: every class is then one the frontend never read.
        let empty = t.0.join("empty");
        import_json(with_completeness(json!({})).to_string().as_bytes(), &empty).unwrap();
        let g = Graph::load(&empty).unwrap();
        assert_eq!(
            g.analysis_status(&g.methods()[0]).unwrap(),
            Some("ANALYZED")
        );
        assert_eq!(g.dispatch_gap(3).unwrap(), None);
    }

    #[test]
    fn invalid_completeness_is_rejected_before_anything_is_written() {
        let method =
            json!({"declaringClass":"a.js", "name":"f", "parameterTypes":[], "returnType":"void"});
        let long = "x".repeat(70_000);
        for (completeness, expected) in [
            (
                json!({"classes":[{"className":"a.js","status":"FINE"}]}),
                "unknown completeness status FINE",
            ),
            (
                json!({"classes":[{"className":"a.js","status":"UNKNOWN_MEMBER"}]}),
                "unknown completeness status UNKNOWN_MEMBER",
            ),
            (
                json!({"classes":[{"className":"a.js","status":"ANALYZED"},{"className":"a.js","status":"EXTERNAL"}]}),
                "names the class a.js twice",
            ),
            (
                json!({"methods":[{"method":method,"status":"MAYBE"}]}),
                "unknown completeness status MAYBE",
            ),
            (
                json!({"methods":[{"method":method,"status":"NATIVE"},{"method":method,"status":"ABSTRACT"}]}),
                "names the method a.js.f()V twice",
            ),
            (
                json!({"callSiteGaps":[{"id":3,"gap":"LOST"}]}),
                "unknown dispatch gap LOST",
            ),
            (
                json!({"callSiteGaps":[{"id":2,"gap":"DISPATCH_PARTIAL"}]}),
                "dispatch gap 2 must name one call site",
            ),
            (
                json!({"callSiteGaps":[{"id":99,"gap":"DISPATCH_PARTIAL"}]}),
                "dispatch gap 99 must name one call site",
            ),
            (
                json!({"callSiteGaps":[{"id":3,"gap":"DISPATCH_PARTIAL"},{"id":3,"gap":"DISPATCH_PARTIAL"}]}),
                "dispatch gap 3 must name one call site",
            ),
            (
                json!({"classes":[{"className":long,"status":"ANALYZED"}]}),
                "cannot hold a name longer than 65535 bytes",
            ),
        ] {
            let t = Temp::new();
            let out = t.0.join("graph");
            let error = import_json(with_completeness(completeness).to_string().as_bytes(), &out)
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{error}");
            assert!(!out.exists(), "{expected}");
        }
        // An unknown key is a document this importer does not understand.
        let t = Temp::new();
        let error = import_json(
            with_completeness(json!({"scope": []}))
                .to_string()
                .as_bytes(),
            &t.0.join("graph"),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("unknown field `scope`"), "{error}");
    }

    fn assert_graph(g: &Graph) {
        assert_eq!(g.node_count(), 10);
        assert_eq!(g.node_version(), 3);
        assert!(g.declared_types().is_none());
        assert!(g.declared_types_error().is_none());
        assert_eq!(g.forward.neighbors(3), (&[0, 3, 4][..], &[0, 17, 0][..]));
        assert_eq!(g.backward.neighbors(3), (&[2, 3][..], &[16, 17][..]));
        let NodeKind::StringConstant(s) = g.node(0).unwrap().kind else {
            panic!("string expected")
        };
        assert_eq!(g.str(s), "hello 🌍\u{0000}");
        let NodeKind::Parameter {
            index,
            param_type,
            method,
        } = g.node(1).unwrap().kind
        else {
            panic!("parameter expected")
        };
        assert_eq!(index, 0);
        assert_eq!(g.str(param_type), "string");
        assert_eq!(method.signature(g.strings()), "src/测试.js.emit(string)");
        assert_eq!(
            method.identity(g.strings()),
            "src/测试.js.emit(Lstring;)Lstring;"
        );
        let NodeKind::CallSite {
            caller,
            callee,
            line,
            receiver,
            arguments,
            ordinal,
        } = g.node(3).unwrap().kind
        else {
            panic!("call expected")
        };
        assert_eq!(caller, callee);
        assert_eq!(line, Some(17));
        assert_eq!(receiver, None);
        assert_eq!(arguments, vec![0]);
        assert_eq!(ordinal, None);
        assert_eq!(
            g.strings().index_of("src/测试.js"),
            Some(caller.declaring_class as usize)
        );
        assert_eq!(g.ids_by_tag(12), &[3]);
        assert_eq!(g.metadata.methods, vec![caller]);
        let (class, origin) = g.metadata.class_origins[0];
        assert_eq!(g.str(class), "src/测试.js");
        assert_eq!(g.str(origin), "example");
        let NodeKind::Return {
            method: returned,
            actual_type,
        } = g.node(2).unwrap().kind
        else {
            panic!("return expected")
        };
        assert_eq!(returned, g.metadata.methods[0]);
        assert_eq!(actual_type.map(|id| g.str(id)), Some("string"));
        let NodeKind::LocalVariable {
            name,
            var_type,
            method: local,
        } = g.node(4).unwrap().kind
        else {
            panic!("local expected")
        };
        assert_eq!((g.str(name), g.str(var_type)), ("message", "string"));
        assert_eq!(local, returned);
        let NodeKind::Field {
            declaring_class,
            name,
            field_type,
            is_static,
        } = g.node(5).unwrap().kind
        else {
            panic!("field expected")
        };
        assert_eq!(
            (
                g.str(declaring_class),
                g.str(name),
                g.str(field_type),
                is_static
            ),
            ("src/测试.js", "field", "boolean", true)
        );
        assert_eq!(g.node(6).unwrap().kind, NodeKind::IntConstant(-42));
        assert_eq!(g.node(7).unwrap().kind, NodeKind::DoubleConstant(1.25));
        assert_eq!(g.node(8).unwrap().kind, NodeKind::BooleanConstant(true));
        assert_eq!(g.node(9).unwrap().kind, NodeKind::NullConstant);
    }
    #[test]
    fn rejects_oversized_csr_declaration_before_reserving_targets() {
        let tmp = Temp::new();
        let dir = tmp.0.join("saved");
        import_json(fixture().to_string().as_bytes(), &dir).unwrap();
        let path = dir.join("forward.properties");
        let original = std::fs::read_to_string(&path).unwrap();
        let replace_arcs = |n: u64| {
            let text = original
                .lines()
                .map(|line| {
                    if line.starts_with("arcs=") {
                        format!("arcs={n}")
                    } else {
                        line.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            std::fs::write(&path, text).unwrap();
            // The edit stands for a writer that declared another hint: seal what it wrote.
            crate::manifest::GraphManifest::write_dir(&dir).unwrap();
        };
        let expected = crate::Graph::load(&dir).unwrap().forward.targets;
        for hint in [0, u64::from(u32::MAX)] {
            replace_arcs(hint);
            assert_eq!(crate::Graph::load(&dir).unwrap().forward.targets, expected);
        }
        let overflow = u64::from(u32::MAX) + 1;
        replace_arcs(overflow);
        assert!(
            matches!(crate::Graph::load(&dir), Err(crate::GraphError::TooManyEdges(n)) if n == overflow)
        );
    }

    #[test]
    fn imports_real_storage_format_and_container_with_values_and_directed_edges() {
        let tmp = Temp::new();
        let dir = tmp.0.join("saved");
        import_json(fixture().to_string().as_bytes(), &dir).unwrap();
        assert_graph(&Graph::load(&dir).unwrap());
        let container = tmp.0.join("saved.graphite");
        crate::container::pack(&dir, &container).unwrap();
        assert_graph(&Graph::load(&container).unwrap());
    }
    #[test]
    fn dictionary_contains_exactly_persisted_text_in_java_string_order() {
        let tmp = Temp::new();
        let dir = tmp.0.join("dictionary");
        let mut input = fixture();
        input["nodes"][0]["value"] = json!("StringConstant"); // An actual literal, also a tag name.
        input["nodes"][1]["paramType"] = json!("param-type");
        input["nodes"][1]["method"]["name"] = json!("parameter-method");
        input["nodes"][2]["actualType"] = json!("actual-type");
        input["nodes"][2]["method"]["name"] = json!("return-method");
        input["nodes"][3]["caller"]["name"] = json!("caller");
        input["nodes"][3]["callee"]["name"] = json!("callee");
        input["nodes"][4]["varType"] = json!("local-type");
        input["nodes"][4]["method"]["name"] = json!("local-method");
        input["nodes"][5]["declaringClass"] = json!("field-class");
        input["methods"][0] = json!({
            "declaringClass":"metadata-class", "name":"metadata-method",
            "parameterTypes":["🌍", "\u{e000}"], "returnType":"metadata-return"
        });
        input["classOrigins"][0]["className"] = json!("origin-class");
        import_json(input.to_string().as_bytes(), &dir).unwrap();
        let graph = Graph::load(&dir).unwrap();
        let table = graph.strings();
        let expected = [
            "StringConstant",
            "actual-type",
            "boolean",
            "callee",
            "caller",
            "example",
            "field",
            "field-class",
            "local-method",
            "local-type",
            "message",
            "metadata-class",
            "metadata-method",
            "metadata-return",
            "origin-class",
            "param-type",
            "parameter-method",
            "return-method",
            "src/测试.js",
            "string",
            "🌍",
            "\u{e000}",
        ];
        assert_eq!(table.len(), expected.len());
        for (id, text) in expected.into_iter().enumerate() {
            assert_eq!(table.get(id), text);
            assert_eq!(table.index_of(text), Some(id));
        }
    }

    /// `graphite:class-analysis-gap@1` on what this importer writes for a build that skipped an
    /// artifact it could not parse, as the JavaScript frontend records one: the failed module is
    /// a record with its status, the analysed one is not listed. Three answers are kept apart:
    /// no evidence (the definition is not held), evidence without an exception (held, with no
    /// record) and the exceptions.
    #[test]
    fn a_class_recorded_as_not_analysed_is_listed_and_no_evidence_is_not_an_empty_list() {
        use crate::facts::wire::fact_value::Value::StringValue;
        let tmp = Temp::new();
        let identity = crate::facts::wire::FactIdentity {
            namespace: "graphite".to_owned(),
            name: "class-analysis-gap".to_owned(),
            version: 1,
        };
        let load = |name: &str, completeness: Option<serde_json::Value>| {
            let dir = tmp.0.join(name);
            let mut input = json!({"version": 1, "methods": [], "nodes": [], "edges": []});
            if let Some(completeness) = completeness {
                input["completeness"] = completeness;
            }
            import_json(input.to_string().as_bytes(), &dir).unwrap();
            Graph::load(&dir).unwrap()
        };
        let skipped = load(
            "skipped",
            Some(json!({"classes": [
                {"className": "ok.js", "status": "ANALYZED"},
                {"className": "broken.js", "status": "RESOLUTION_FAILED"},
            ]})),
        );
        let family = skipped.fact_family(&identity).unwrap().unwrap();
        assert_eq!(family.coverage, 0, "coverage stays unknown");
        let rows: Vec<Vec<String>> = family
            .records
            .iter()
            .map(|record| {
                record
                    .fields
                    .iter()
                    .map(|field| match field.value.as_ref().unwrap().value.clone() {
                        Some(StringValue(text)) => text,
                        other => panic!("expected text, got {other:?}"),
                    })
                    .collect()
            })
            .collect();
        assert_eq!(rows, [["broken.js", "RESOLUTION_FAILED"]]);
        // The charge made before building covers every recorded class, each of which is looked at.
        assert_eq!(skipped.derived_fact_records(&identity), Some(2));

        let analysed = load(
            "analysed",
            Some(json!({"classes": [{"className": "ok.js", "status": "ANALYZED"}]})),
        );
        let family = analysed.fact_family(&identity).unwrap().unwrap();
        assert!(family.records.is_empty());
        assert_eq!(family.coverage, 0);

        let unrecorded = load("unrecorded", None);
        assert!(unrecorded.fact_family(&identity).unwrap().is_none());
        assert_eq!(unrecorded.derived_fact_records(&identity), Some(0));
    }

    /// The two hierarchy tables as `facts()` reads them, on what this importer writes for a
    /// document that names a type with a supertype, a type with an explicit empty list, a type
    /// twice and a supertype twice. Nothing is normalized between the cases: the declaration is a
    /// record with its supertype, the explicit empty entry is a record with an empty list, and a
    /// type the document does not name has no record. The subtype table is the inverse this
    /// importer wrote from the relations it was given, and is read as stored: the empty entry
    /// has no row there, and none is made up for it.
    #[test]
    fn hierarchy_tables_are_read_as_stored_with_an_explicit_empty_entry_kept_apart_from_none() {
        use crate::facts::wire::fact_value::Value::{ListValue, StringValue};
        let tmp = Temp::new();
        let dir = tmp.0.join("hierarchy");
        let input = json!({"version": 1, "methods": [], "nodes": [], "edges": [], "supertypes": [
            {"type": "app.Child", "supertypes": ["app.Base", "app.Named", "app.Base"]},
            {"type": "app.Alone", "supertypes": []},
            {"type": "app.Twice", "supertypes": ["app.First"]},
            {"type": "app.Twice", "supertypes": ["app.Last"]},
        ]});
        import_json(input.to_string().as_bytes(), &dir).unwrap();
        let graph = Graph::load(&dir).unwrap();
        let table = |name: &str| {
            let identity = crate::facts::wire::FactIdentity {
                namespace: "graphite".to_owned(),
                name: name.to_owned(),
                version: 1,
            };
            let family = graph.fact_family(&identity).unwrap().unwrap();
            assert_eq!(family.coverage, 0, "{name}: coverage stays unknown");
            // The charge made before building: one unit per record and one per name its row
            // stores, so a wide row costs its width. Only the last row of a type is counted.
            // (`app.Base` stores `app.Child` twice: the importer wrote the relation it was given twice.)
            let stored = if name == "type-supertypes" { 4 } else { 5 };
            assert_eq!(
                graph.derived_fact_records(&identity),
                Some(family.records.len() + stored)
            );
            family
                .records
                .iter()
                .map(|record| {
                    let text = |index: usize| match record.fields[index]
                        .value
                        .as_ref()
                        .unwrap()
                        .value
                        .clone()
                    {
                        Some(StringValue(text)) => vec![text],
                        Some(ListValue(list)) => list
                            .values
                            .into_iter()
                            .map(|value| match value.value {
                                Some(StringValue(text)) => text,
                                other => panic!("expected a type name, got {other:?}"),
                            })
                            .collect(),
                        other => panic!("expected a name or a list, got {other:?}"),
                    };
                    (text(0).remove(0), text(1))
                })
                .collect::<Vec<_>>()
        };
        let names = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            table("type-supertypes"),
            [
                // The explicit empty entry: a record, with nothing listed.
                ("app.Alone".to_string(), names(&[])),
                // A repeated neighbour is one member of the set the lookup answers with.
                ("app.Child".to_string(), names(&["app.Base", "app.Named"])),
                // A type listed twice answers with its last row, as the lookup does.
                ("app.Twice".to_string(), names(&["app.Last"])),
            ]
        );
        assert_eq!(
            table("type-subtypes"),
            [
                // As stored, duplicates and all rows included: nothing here is taken from the
                // logical supertype rows above.
                ("app.Base".to_string(), names(&["app.Child"])),
                ("app.First".to_string(), names(&["app.Twice"])),
                ("app.Last".to_string(), names(&["app.Twice"])),
                ("app.Named".to_string(), names(&["app.Child"])),
            ]
        );
        // The public lookups answer as they did: both an explicit empty entry and no entry
        // list nothing, and the hierarchy walk still knows the type that is only an empty key.
        assert!(graph.supertypes("app.Alone").is_empty());
        assert!(graph.supertypes("app.Unnamed").is_empty());
        assert_eq!(
            graph
                .strings()
                .get(graph.supertypes("app.Twice")[0] as usize),
            "app.Last"
        );
        let walk = |root: &str| {
            graph
                .type_hierarchy(root, false, 1, 0, 10, &mut || Ok::<(), ()>(()))
                .unwrap()
                .map(|(entries, more)| (entries.len(), more))
        };
        assert_eq!(walk("app.Alone"), Some((0, false)));
        assert_eq!(walk("app.Unnamed"), None);
    }

    #[test]
    fn fact_inventory_uses_the_same_metadata_and_checks_as_binary_ir() {
        let tmp = Temp::new();
        let dir = tmp.0.join("with-facts");
        let mut input = fixture();
        input["version"] = json!(2);
        input["facts"] = json!({"contractVersion":1,"families":[{
            "identity":{"namespace":"javascript","name":"call-arguments","version":1},
            "roles":[
                {"name":"call_site","type":"FACT_TYPE_NODE","isRequired":true,"isKey":true},
                {"name":"explicit_arguments","type":"FACT_TYPE_NODE","isRepeated":true,"isOrdered":true}
            ],
            "records":[{"fields":[
                {"role":0,"value":{"nodeValue":3}},
                {"role":1,"value":{"listValue":{"values":[{"nodeValue":1},{"nodeValue":1}]}}}
            ]}]
        }]});
        import_json(input.to_string().as_bytes(), &dir).unwrap();
        let loaded = Graph::load(&dir).unwrap();
        let identity = crate::facts::wire::FactIdentity {
            namespace: "javascript".to_owned(),
            name: "call-arguments".to_owned(),
            version: 1,
        };
        let family = loaded.fact_family(&identity).unwrap().unwrap();
        assert_eq!(family.records.len(), 1);
        let values = family.records[0].fields[1].value.as_ref().unwrap();
        use crate::facts::wire::fact_value::Value::{ListValue, NodeValue};
        let Some(ListValue(list)) = &values.value else {
            panic!("expected the ordered argument node list");
        };
        assert_eq!(
            list.values
                .iter()
                .map(|value| value.value.clone())
                .collect::<Vec<_>>(),
            [Some(NodeValue(1)), Some(NodeValue(1))]
        );
        let mut unknown_field = input.clone();
        unknown_field["facts"]["families"][0]["records"][0]["unknownField"] = json!(5);
        let mut missing_node = input.clone();
        missing_node["facts"]["families"][0]["records"][0]["fields"][0]["value"]["nodeValue"] =
            json!(10000);
        input["version"] = json!(1);
        for (index, invalid) in [input, unknown_field, missing_node].into_iter().enumerate() {
            let bad = tmp.0.join(format!("invalid-{index}"));
            assert!(import_json(invalid.to_string().as_bytes(), &bad).is_err());
            assert!(!bad.exists());
        }
    }

    #[test]
    fn invalid_input_never_publishes_a_graph_or_overwrites_existing_output() {
        let tmp = Temp::new();
        let mut cases = Vec::new();
        let mut g = fixture();
        g["version"] = json!(2);
        cases.push(g);
        let mut g = fixture();
        g["nodes"][1]["id"] = json!(10);
        cases.push(g);
        let mut g = fixture();
        g["nodes"][3]["arguments"] = json!([99]);
        cases.push(g);
        let mut g = fixture();
        g["edges"][0]["to"] = json!(99);
        cases.push(g);
        let mut g = fixture();
        g["edges"][0]["kind"] = json!("GUESS");
        cases.push(g);
        let mut g = fixture();
        let duplicate = g["edges"][0].clone();
        g["edges"].as_array_mut().unwrap().push(duplicate);
        cases.push(g);
        let mut g = fixture();
        g["nodes"][1]["index"] = json!(2);
        cases.push(g);
        let mut g = fixture();
        g["edges"][0]["isDynamic"] = json!(true);
        cases.push(g);
        for g in cases {
            let out = tmp.0.join("invalid");
            assert!(import_json(g.to_string().as_bytes(), &out).is_err());
            assert!(!out.exists());
        }
        let out = tmp.0.join("existing");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("sentinel"), b"keep").unwrap();
        assert!(import_json(fixture().to_string().as_bytes(), &out).is_err());
        assert_eq!(std::fs::read(out.join("sentinel")).unwrap(), b"keep");
    }
    #[test]
    fn duplicate_and_conflicting_relations_report_the_exact_loss_without_writing() {
        let tmp = Temp::new();
        for (relation, expected) in [
            (json!({"from":0,"to":1,"kind":"PARAMETER_PASS"}), "duplicate relationship at 0 -> 1: edge[0] PARAMETER_PASS and edge[6] PARAMETER_PASS"),
            (json!({"from":0,"to":1,"kind":"ASSIGN"}), "conflicting relationships at 0 -> 1: edge[0] PARAMETER_PASS and edge[6] ASSIGN"),
            (json!({"from":3,"to":3,"kind":"CALL","isVirtual":true}), "conflicting relationships at 3 -> 3: edge[3] CALL(virtual=false, dynamic=true) and edge[6] CALL(virtual=true, dynamic=false)"),
        ] {
            let mut g = fixture();
            g["edges"].as_array_mut().unwrap().push(relation);
            let dir = tmp.0.join("rejected");
            let error = import_json(g.to_string().as_bytes(), &dir).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
            assert!(error.contains("persisted v3 stores only one relationship per endpoint pair"), "{error}");
            assert!(!dir.exists());
        }
    }

    #[test]
    fn finite_binary64_values_preserve_bits_and_out_of_range_numbers_are_rejected() {
        let tmp = Temp::new();
        let mut values = vec![
            0.0,
            -0.0,
            1.25,
            1.0000000000000002,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            f64::MAX,
            9_007_199_254_740_992.0,
        ];
        // Fixed bit patterns span exponents/mantissas that a decimal JSON
        // parser must round back to the original JavaScript binary64 value.
        let mut bits = 0x1234_5678_9abc_def0u64;
        for _ in 0..256 {
            bits = bits.wrapping_mul(6364136223846793005).wrapping_add(1);
            let value = f64::from_bits(bits);
            if value.is_finite() {
                values.push(value);
            }
        }
        let nodes: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(id, value)| json!({"id":id,"kind":"DoubleConstant","value":value}))
            .collect();
        let input = json!({"version":1,"methods":[],"nodes":nodes,"edges":[]});
        let dir = tmp.0.join("numbers");
        import_json(input.to_string().as_bytes(), &dir).unwrap();
        let graph = Graph::load(&dir).unwrap();
        for (id, expected) in values.into_iter().enumerate() {
            let NodeKind::DoubleConstant(actual) = graph.node(id as u32).unwrap().kind else {
                panic!("DoubleConstant expected")
            };
            assert_eq!(actual.to_bits(), expected.to_bits(), "number at node {id}");
        }
        let negative_zero = tmp.0.join("negative-zero-token");
        import_json(br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"DoubleConstant","value":-0}],"edges":[]}"#.as_slice(), &negative_zero).unwrap();
        let NodeKind::DoubleConstant(value) =
            Graph::load(&negative_zero).unwrap().node(0).unwrap().kind
        else {
            panic!("DoubleConstant expected")
        };
        assert_eq!(value.to_bits(), (-0.0f64).to_bits());
        for value in ["1e400", "NaN", "Infinity"] {
            let input = format!(
                r#"{{"version":1,"methods":[],"nodes":[{{"id":0,"kind":"DoubleConstant","value":{value}}}],"edges":[]}}"#
            );
            let out = tmp.0.join("invalid");
            assert!(import_json(input.as_bytes(), &out).is_err());
            assert!(!out.exists());
        }
    }

    #[test]
    fn unknown_node_kinds_fields_and_int32_overflow_are_not_silently_coerced() {
        let tmp = Temp::new();
        for node in [
            json!({"id":0,"kind":"UndefinedConstant"}),
            json!({"id":0,"kind":"StringConstant","value":"x","unknownField":"lost"}),
            json!({"id":0,"kind":"IntConstant","value":2147483648_i64}),
            json!({"id":0,"kind":"IntConstant","value":1.25}),
        ] {
            let input = json!({"version":1,"methods":[],"nodes":[node],"edges":[]});
            let out = tmp.0.join("invalid");
            assert!(import_json(input.to_string().as_bytes(), &out).is_err());
            assert!(!out.exists());
        }
    }

    #[test]
    fn every_edge_kind_round_trips_through_the_existing_decoder() {
        use crate::graph::{CONTROL_FLOW_KINDS, DATAFLOW_KINDS, TYPE_KINDS};
        use crate::{Edge, EdgeFamily};
        for (family, kinds) in [
            (EdgeFamily::DataFlow, DATAFLOW_KINDS.as_slice()),
            (EdgeFamily::Type, TYPE_KINDS.as_slice()),
            (EdgeFamily::ControlFlow, CONTROL_FLOW_KINDS.as_slice()),
        ] {
            for &kind in kinds {
                let input = InputEdge {
                    from: 2,
                    to: 1,
                    kind: kind.into(),
                    is_virtual: false,
                    is_dynamic: false,
                };
                let edge = Edge {
                    from: 2,
                    to: 1,
                    label: edge_label(&input).unwrap(),
                    parallel: 0,
                    v2: false,
                };
                assert_eq!(edge.family(), family);
                assert_eq!(edge.kind_name(), Some(kind));
            }
        }
        for is_virtual in [false, true] {
            for is_dynamic in [false, true] {
                let input = InputEdge {
                    from: 2,
                    to: 2,
                    kind: "CALL".into(),
                    is_virtual,
                    is_dynamic,
                };
                let edge = Edge {
                    from: 2,
                    to: 2,
                    label: edge_label(&input).unwrap(),
                    parallel: 0,
                    v2: false,
                };
                assert_eq!(edge.family(), EdgeFamily::Call);
                assert_eq!(edge.is_virtual(), is_virtual);
                assert_eq!(edge.is_dynamic(), is_dynamic);
            }
        }
    }

    #[test]
    fn empty_graph_and_long_unicode_dictionary_round_trip() {
        let tmp = Temp::new();
        let empty = tmp.0.join("empty");
        import_json(
            br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#.as_slice(),
            &empty,
        )
        .unwrap();
        assert_eq!(Graph::load(&empty).unwrap().node_count(), 0);
        let long = "a".repeat(40000);
        let strings = ["", "\0", &long, "🌍", "\u{e000}"];
        let (ids, bytes) = encode_dictionary(strings.iter().copied().collect()).unwrap();
        let table = crate::strings::StringTable::from_serialized(&bytes).unwrap();
        for (i, &s) in strings.iter().enumerate() {
            assert_eq!(ids[s], i);
            assert_eq!(table.get(i), s);
            assert_eq!(table.index_of(s), Some(i));
        }
    }
}
