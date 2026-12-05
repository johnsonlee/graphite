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
}

mod checked;
pub use checked::{CheckedAnnotations, CheckedMetadata, CheckedOrigins, MetadataReadError};
mod comparison_ops;
mod layout;
#[cfg(test)]
mod layout_tests;
pub use comparison_ops::ComparisonOp;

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
        if !(crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION).contains(&version)
        {
            return Err(MetadataError::BadVersion(version, "graph.metadata"));
        }
        let mut m = Metadata {
            version,
            ..Default::default()
        };
        layout::fixed(&mut c, &mut m)?;
        layout::optional(&mut c, &mut m);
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

/// Preserve the ordinary reader's historical negative-count and truncation behavior.
/// Bound the capacity hint by remaining input before trusting a file-supplied count.
fn read_items<'a, T>(
    c: &mut Cursor<'a>,
    min_size: usize,
    mut read: impl FnMut(&mut Cursor<'a>) -> Result<T, Truncated>,
) -> Result<Vec<T>, Truncated> {
    let count = c.i32()?.max(0) as usize;
    let mut output = Vec::with_capacity(count.min(c.remaining() / min_size));
    for _ in 0..count {
        output.push(read(c)?);
    }
    Ok(output)
}

/// Optional section signatures used by producers of historical metadata.
pub const MAGIC_METADATA_TRAILER: i32 = 0x47525800;
pub const MAGIC_SYNTHETIC_IDENTITIES: i32 = 0x47525300;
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
        if version != crate::sidecar_wire::GRR_VERSION {
            return Err(MetadataError::BadVersion(version, "graph.resources"));
        }
        let n = c.i32()?.max(0) as usize;
        let mut r = Resources::default();
        for _ in 0..n {
            // BEGIN generated sidecar resource-read
            let size = c.i32()?.max(0) as usize;
            let path = String::from_utf8_lossy(c.bytes(size)?).into_owned();
            let size = c.i32()?.max(0) as usize;
            let source = String::from_utf8_lossy(c.bytes(size)?).into_owned();
            let size = c.i32()?.max(0) as usize;
            let content = c.bytes(size)?.to_vec();
            // END generated sidecar resource-read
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
