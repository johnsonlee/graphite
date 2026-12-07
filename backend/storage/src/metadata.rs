//! `graph.metadata`, `graph.comparisons`, `graph.classoverview`, `graph.resources`.

use crate::io::{
    check_header, Cursor, Truncated, MAGIC_CLASS_OVERVIEW, MAGIC_COMPARISONS, MAGIC_METADATA,
    MAGIC_RESOURCES,
};
use crate::node::{AnyValue, MethodDesc, NodeId, StrId};
use std::collections::HashMap;

#[derive(Debug, thiserror::Error)]
pub enum MetadataError {
    #[error(transparent)]
    Truncated(#[from] Truncated),
    #[error("bad header in {0}")]
    BadHeader(&'static str),
    #[error("unsupported format version {0} in {1}")]
    BadVersion(u8, &'static str),
    #[error("graph.metadata of format 4 holds no fact inventory")]
    BadFactInventory,
}

/// The format of a `graph.metadata` that holds a fact inventory; one without stays format 3.
pub const FACT_INVENTORY_VERSION: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonOp {
    Eq,
    Ne,
    Lt,
    Ge,
    Gt,
    Le,
}

impl ComparisonOp {
    pub fn from_ordinal(o: i32) -> ComparisonOp {
        match o {
            0 => ComparisonOp::Eq,
            1 => ComparisonOp::Ne,
            2 => ComparisonOp::Lt,
            3 => ComparisonOp::Ge,
            4 => ComparisonOp::Gt,
            _ => ComparisonOp::Le,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            ComparisonOp::Eq => "EQ",
            ComparisonOp::Ne => "NE",
            ComparisonOp::Lt => "LT",
            ComparisonOp::Ge => "GE",
            ComparisonOp::Gt => "GT",
            ComparisonOp::Le => "LE",
        }
    }
}

/// One annotation on a member: its type and its value pairs.
pub type MemberAnnotation = (StrId, Vec<(StrId, AnyValue)>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchComparison {
    pub op: ComparisonOp,
    pub comparand: NodeId,
}

#[derive(Debug, Clone)]
pub struct BranchScope {
    pub condition_node: NodeId,
    pub method: MethodDesc,
    pub comparison: BranchComparison,
    pub true_branch: Vec<NodeId>,
    pub false_branch: Vec<NodeId>,
}

#[derive(Debug, Default)]
pub struct Metadata {
    pub version: u8,
    /// Methods in file order (the Kotlin map preserves this order).
    pub methods: Vec<MethodDesc>,
    pub supertypes: Vec<(StrId, Vec<StrId>)>,
    pub subtypes: Vec<(StrId, Vec<StrId>)>,
    pub enum_values: Vec<(StrId, Vec<AnyValue>)>,
    pub class_origins: Vec<(StrId, StrId)>,
    pub artifact_dependencies: Vec<(StrId, Vec<(StrId, i32)>)>,
    /// key "$class#$member" -> [(annotation fqn, [(attr, value)])]
    pub member_annotations: Vec<(StrId, Vec<MemberAnnotation>)>,
    pub branch_scopes: Vec<BranchScope>,
    /// SHA-256 of the `graph.callsite-ordinals` entries this metadata was written with, from
    /// the binding section it ends with; `None` for a graph saved without ordinals or by a
    /// writer that predates them.
    pub call_site_ordinal_digest: Option<[u8; 32]>,
    /// The graph's fact inventory, a serialized `FactInventory` of `ir/graphite_facts.proto`,
    /// as a format-4 metadata holds it; `None` for every earlier format.
    pub fact_inventory: Option<Vec<u8>>,
    /// The synthetic identity section's entries as the file holds them, copied and not decoded:
    /// [`SYNTHETIC_IDENTITY_ENTRY`] bytes each, a string id and a 16-byte fingerprint. Empty
    /// for a graph that records none. Nothing but `facts()` reads them.
    pub synthetic_identities: Vec<u8>,
    // Lookup maps
    pub supertypes_index: HashMap<StrId, usize>,
    pub subtypes_index: HashMap<StrId, usize>,
    pub enum_index: HashMap<StrId, usize>,
    pub class_origin_index: HashMap<StrId, StrId>,
    pub member_annotation_index: HashMap<StrId, usize>,
}

impl Metadata {
    pub fn parse(data: &[u8]) -> Result<Metadata, MetadataError> {
        let mut c = Cursor::new(data);
        let version = check_header(c.i32()?, MAGIC_METADATA)
            .ok_or(MetadataError::BadHeader("graph.metadata"))?;
        // Format 4 is format 3 with a fact inventory after the fixed sections.
        if !(1..=FACT_INVENTORY_VERSION).contains(&version) {
            return Err(MetadataError::BadVersion(version, "graph.metadata"));
        }
        let mut m = Metadata {
            version,
            ..Default::default()
        };
        let n = c.i32()?.max(0) as usize;
        m.methods.reserve(n);
        for _ in 0..n {
            m.methods.push(MethodDesc::read(&mut c)?);
        }
        let read_type_map = |c: &mut Cursor| -> Result<Vec<(StrId, Vec<StrId>)>, Truncated> {
            let n = c.i32()?.max(0) as usize;
            let mut out = Vec::with_capacity(n);
            for _ in 0..n {
                let t = c.u32()?;
                let k = c.i32()?.max(0) as usize;
                let mut v = Vec::with_capacity(k);
                for _ in 0..k {
                    v.push(c.u32()?);
                }
                out.push((t, v));
            }
            Ok(out)
        };
        m.supertypes = read_type_map(&mut c)?;
        m.subtypes = read_type_map(&mut c)?;
        let n = c.i32()?.max(0) as usize;
        for _ in 0..n {
            let key = c.u32()?;
            let k = c.i32()?.max(0) as usize;
            let mut v = Vec::with_capacity(k);
            for _ in 0..k {
                v.push(AnyValue::read(&mut c, version)?);
            }
            m.enum_values.push((key, v));
        }
        if version >= 3 {
            let n = c.i32()?.max(0) as usize;
            for _ in 0..n {
                m.class_origins.push((c.u32()?, c.u32()?));
            }
            let n = c.i32()?.max(0) as usize;
            for _ in 0..n {
                let from = c.u32()?;
                let k = c.i32()?.max(0) as usize;
                let mut deps = Vec::with_capacity(k);
                for _ in 0..k {
                    deps.push((c.u32()?, c.i32()?));
                }
                m.artifact_dependencies.push((from, deps));
            }
        }
        let n = c.i32()?.max(0) as usize;
        for _ in 0..n {
            let key = c.u32()?;
            let fqn_count = c.i32()?.max(0) as usize;
            let mut anns = Vec::with_capacity(fqn_count);
            for _ in 0..fqn_count {
                let fqn = c.u32()?;
                let kv_count = c.i32()?.max(0) as usize;
                let mut kv = Vec::with_capacity(kv_count);
                for _ in 0..kv_count {
                    let k = c.u32()?;
                    let v = AnyValue::read_annotation(&mut c, version)?;
                    kv.push((k, v));
                }
                anns.push((fqn, kv));
            }
            m.member_annotations.push((key, anns));
        }
        let n = c.i32()?.max(0) as usize;
        for _ in 0..n {
            let condition_node = c.u32()?;
            let method = MethodDesc::read(&mut c)?;
            let op = ComparisonOp::from_ordinal(c.i32()?);
            let comparand = c.u32()?;
            let tc = c.i32()?.max(0) as usize;
            let mut true_branch = Vec::with_capacity(tc);
            for _ in 0..tc {
                true_branch.push(c.u32()?);
            }
            let fc = c.i32()?.max(0) as usize;
            let mut false_branch = Vec::with_capacity(fc);
            for _ in 0..fc {
                false_branch.push(c.u32()?);
            }
            m.branch_scopes.push(BranchScope {
                condition_node,
                method,
                comparison: BranchComparison { op, comparand },
                true_branch,
                false_branch,
            });
        }
        // A format-4 metadata holds its fact inventory here, before the optional sections. It is
        // required and not empty: a length the file does not hold, or none, fails the load (the
        // cursor never reads past the file, so nothing is allocated for a length it cannot
        // bear out) instead of reading as a graph without one. The bytes are kept as they are
        // and decoded by whoever asks for the families.
        if version >= FACT_INVENTORY_VERSION {
            let length = usize::try_from(c.i32()?).unwrap_or(0);
            if length == 0 {
                return Err(MetadataError::BadFactInventory);
            }
            m.fact_inventory = Some(c.bytes(length)?.to_vec());
        }
        m.call_site_ordinal_digest = read_optional_sections(&mut c, &mut m.synthetic_identities);
        for (i, (k, _)) in m.supertypes.iter().enumerate() {
            m.supertypes_index.insert(*k, i);
        }
        for (i, (k, _)) in m.subtypes.iter().enumerate() {
            m.subtypes_index.insert(*k, i);
        }
        for (i, (k, _)) in m.enum_values.iter().enumerate() {
            m.enum_index.insert(*k, i);
        }
        for (k, v) in &m.class_origins {
            m.class_origin_index.insert(*k, *v);
        }
        for (i, (k, _)) in m.member_annotations.iter().enumerate() {
            m.member_annotation_index.insert(*k, i);
        }
        Ok(m)
    }
}

/// The optional sections after the fixed metadata, in the order the writer appends them: the
/// trailer that binds the branch-definition sidecar (`GRX`, a 32-byte digest), the synthetic
/// identities (`GRS`, a count of 20-byte entries) and, last, the binding of the call-site
/// ordinal sidecar (`GRB`, a 32-byte digest). Reading stops at the end of the file, at a
/// section cut short or at a header that is none of these, and returns the ordinal binding.
/// The synthetic identity entries are copied into `identities` as they are; a section cut
/// short leaves none, as the JVM reader drops it.
fn read_optional_sections(c: &mut Cursor, identities: &mut Vec<u8>) -> Option<[u8; 32]> {
    let mut binding = None;
    while let Ok(header) = c.i32() {
        let (magic, version) = (header & !0xFF, (header & 0xFF) as u8);
        let read = match (magic, version) {
            (MAGIC_METADATA_TRAILER, 1) => c.skip(32),
            (MAGIC_SYNTHETIC_IDENTITIES, 1) => c.i32().and_then(|count| {
                // A count the JVM reader does not take as one (negative, or past its limit) ends
                // the optional sections here too, like a section the file cuts short.
                let length = usize::try_from(count)
                    .ok()
                    .filter(|count| *count <= MAX_SYNTHETIC_IDENTITIES)
                    .map_or(usize::MAX, |count| count * SYNTHETIC_IDENTITY_ENTRY);
                c.bytes(length).map(|entries| {
                    identities.clear();
                    identities.extend_from_slice(entries);
                })
            }),
            (MAGIC_CALL_SITE_ORDINALS_BINDING, 2) => c.bytes(32).map(|bytes| {
                binding = <[u8; 32]>::try_from(bytes).ok();
            }),
            _ => break,
        };
        if read.is_err() {
            break;
        }
    }
    binding
}

/// Appended to `graph.metadata` by the Kotlin writer, see `read_optional_sections`.
pub const MAGIC_METADATA_TRAILER: i32 = 0x47525800;
pub const MAGIC_SYNTHETIC_IDENTITIES: i32 = 0x47525300;
/// Bytes of one synthetic identity entry: an `int32` string id and a 16-byte fingerprint.
pub const SYNTHETIC_IDENTITY_ENTRY: usize = 20;
/// The largest entry count the JVM reader accepts (`NodeSerializer.MAX_SYNTHETIC_IDENTITIES`).
const MAX_SYNTHETIC_IDENTITIES: usize = 1 << 24;
pub const MAGIC_CALL_SITE_ORDINALS_BINDING: i32 = 0x47524200;

/// `graph.comparisons`: sorted (key, comparison) where key = from<<32 | to.
pub struct Comparisons {
    keys: Vec<i64>,
    values: Vec<BranchComparison>,
}

impl Comparisons {
    pub fn parse(data: &[u8]) -> Result<Comparisons, MetadataError> {
        let mut c = Cursor::new(data);
        check_header(c.i32()?, MAGIC_COMPARISONS)
            .ok_or(MetadataError::BadHeader("graph.comparisons"))?;
        let n = c.i32()?.max(0) as usize;
        let mut keys = Vec::with_capacity(n);
        let mut values = Vec::with_capacity(n);
        for _ in 0..n {
            keys.push(c.i64()?);
            let op = ComparisonOp::from_ordinal(c.i32()?);
            let comparand = c.u32()?;
            values.push(BranchComparison { op, comparand });
        }
        // Keys are written ascending, but be robust.
        let mut idx: Vec<usize> = (0..n).collect();
        if !keys.windows(2).all(|w| w[0] <= w[1]) {
            idx.sort_by_key(|&i| keys[i]);
            let keys2 = idx.iter().map(|&i| keys[i]).collect();
            let values2 = idx.iter().map(|&i| values[i]).collect();
            return Ok(Comparisons {
                keys: keys2,
                values: values2,
            });
        }
        Ok(Comparisons { keys, values })
    }

    pub fn empty() -> Comparisons {
        Comparisons {
            keys: vec![],
            values: vec![],
        }
    }

    #[inline]
    pub fn find(&self, from: NodeId, to: NodeId) -> Option<BranchComparison> {
        if self.keys.is_empty() {
            return None;
        }
        let key = ((from as i64) << 32) | (to as i64 & 0xFFFF_FFFF);
        self.keys.binary_search(&key).ok().map(|i| self.values[i])
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct ClassOverview {
    pub call_site_count: i32,
    /// (className, count) sorted by count desc then name asc.
    pub classes: Vec<(StrId, i32)>,
    /// (caller, callee, count) sorted by caller asc then callee asc.
    pub edges: Vec<(StrId, StrId, i32)>,
}

impl ClassOverview {
    pub fn parse(data: &[u8]) -> Result<ClassOverview, MetadataError> {
        let mut c = Cursor::new(data);
        check_header(c.i32()?, MAGIC_CLASS_OVERVIEW)
            .ok_or(MetadataError::BadHeader("graph.classoverview"))?;
        let call_site_count = c.i32()?;
        let n = c.i32()?.max(0) as usize;
        let mut classes = Vec::with_capacity(n);
        for _ in 0..n {
            classes.push((c.u32()?, c.i32()?));
        }
        let n = c.i32()?.max(0) as usize;
        let mut edges = Vec::with_capacity(n);
        for _ in 0..n {
            edges.push((c.u32()?, c.u32()?, c.i32()?));
        }
        Ok(ClassOverview {
            call_site_count,
            classes,
            edges,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Resource {
    pub path: String,
    pub source: String,
    pub content: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct Resources {
    pub entries: Vec<Resource>,
    index: HashMap<String, usize>,
}

impl Resources {
    pub fn parse(data: &[u8]) -> Result<Resources, MetadataError> {
        let mut c = Cursor::new(data);
        let version = check_header(c.i32()?, MAGIC_RESOURCES)
            .ok_or(MetadataError::BadHeader("graph.resources"))?;
        if version != 1 {
            return Err(MetadataError::BadVersion(version, "graph.resources"));
        }
        let n = c.i32()?.max(0) as usize;
        let mut r = Resources::default();
        for _ in 0..n {
            let pl = c.i32()?.max(0) as usize;
            let path = String::from_utf8_lossy(c.bytes(pl)?).into_owned();
            let sl = c.i32()?.max(0) as usize;
            let source = String::from_utf8_lossy(c.bytes(sl)?).into_owned();
            let cl = c.i32()?.max(0) as usize;
            let content = c.bytes(cl)?.to_vec();
            if !r.index.contains_key(&path) {
                r.index.insert(path.clone(), r.entries.len());
                r.entries.push(Resource {
                    path,
                    source,
                    content,
                });
            }
        }
        Ok(r)
    }

    pub fn get(&self, path: &str) -> Option<&Resource> {
        self.index.get(path).map(|&i| &self.entries[i])
    }
}
