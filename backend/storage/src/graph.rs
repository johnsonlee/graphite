//! Assembled persisted graph: nodes, edges, metadata, strings.

use crate::bvgraph::{BvError, BvGraph};
use crate::container::Bytes;
use crate::facts::FactReadStep;
use crate::io::{
    check_header, read_i32_at, read_i64_at, Cursor, MAGIC_NODEDATA, MAGIC_NODEOFFSETS,
    MAGIC_TYPEINDEX,
};
use crate::metadata::{
    BranchComparison, ClassOverview, Comparisons, Metadata, MetadataError, Resources,
};
use crate::node::{
    read_call_site_scalar_strings, read_call_site_strings, CallSiteStrings, MethodDesc, Node,
    NodeDecodeError, NodeId, StrId, TAG_CALL_SITE_NODE, TAG_COUNT, TAG_INT_CONSTANT,
};
use crate::source::{GraphSource, SourceError};
use crate::strings::{StringTable, StringTableError};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum GraphError {
    #[error("io error on {0}: {1}")]
    Io(String, std::io::Error),
    #[error(transparent)]
    Bv(#[from] BvError),
    #[error(transparent)]
    Strings(#[from] StringTableError),
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error(transparent)]
    Types(#[from] crate::types::TypeError),
    #[error("edge count {0} exceeds the u32 CSR offset limit")]
    TooManyEdges(u64),
    #[error("bad header in {0}")]
    BadHeader(&'static str),
    #[error("unsupported format version {0} in {1}")]
    BadVersion(u8, &'static str),
    #[error(transparent)]
    Node(#[from] NodeDecodeError),
    #[error("CallSite string index: {0}")]
    CallSiteIndex(String),
    #[error(transparent)]
    Container(#[from] crate::container::ContainerError),
    /// The files are not the graph that was saved: a file is missing, cut short or
    /// inconsistent with another, or the manifest names a newer storage format.
    #[error("corrupt graph: {0}")]
    Integrity(String),
}

impl From<SourceError> for GraphError {
    fn from(e: SourceError) -> GraphError {
        match e {
            SourceError::Io(path, e) => GraphError::Io(path, e),
            SourceError::Container(e) => GraphError::Container(e),
        }
    }
}

/// Edge families and sub-kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeFamily {
    DataFlow,
    Call,
    Type,
    ControlFlow,
    Resource,
}

// The kinds of each family and the relationship types of the resource kinds, in label order
// (`DATAFLOW_KINDS`, `TYPE_KINDS`, `CONTROL_FLOW_KINDS`, `RESOURCE_KINDS`, `RESOURCE_REL_TYPES`),
// and the label's layout, generated from `backend/storage/schema/edge-labels.txt`. What this
// reader does with a label no writer produces is described there; the accessors below are
// written by hand and read the label with the generated constants.
include!("edges_generated.rs");

/// A decoded edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Edge {
    pub from: NodeId,
    pub to: NodeId,
    /// Raw 8-bit label.
    pub label: u8,
    /// Nodedata format version governing the label layout.
    pub v2: bool,
    /// Distinct edge ordinal for this ordered pair. Zero for the primary arc.
    pub parallel: u16,
}

impl Edge {
    #[inline]
    pub fn family(&self) -> EdgeFamily {
        let f = if self.v2 {
            self.label & V2_EDGE_FAMILY_MASK
        } else {
            self.label & V3_EDGE_FAMILY_MASK
        };
        match f {
            EDGE_FAMILY_DATAFLOW => EdgeFamily::DataFlow,
            EDGE_FAMILY_CALL => EdgeFamily::Call,
            EDGE_FAMILY_TYPE => EdgeFamily::Type,
            EDGE_FAMILY_CONTROL_FLOW => EdgeFamily::ControlFlow,
            _ => EdgeFamily::Resource,
        }
    }

    /// Sub-kind ordinal (for non-Call families).
    #[inline]
    pub fn kind_ordinal(&self) -> usize {
        let shift = if self.v2 {
            V2_EDGE_KIND_SHIFT
        } else {
            V3_EDGE_KIND_SHIFT
        };
        ((self.label >> shift) & EDGE_KIND_MASK) as usize
    }

    #[inline]
    pub fn is_virtual(&self) -> bool {
        if self.v2 {
            (self.label >> V2_CALL_VIRTUAL_BIT) & 1 == 1
        } else {
            (self.label >> V3_CALL_VIRTUAL_BIT) & 1 == 1
        }
    }

    #[inline]
    pub fn is_dynamic(&self) -> bool {
        if self.v2 {
            (self.label >> V2_CALL_DYNAMIC_BIT) & 1 == 1
        } else {
            (self.label >> V3_CALL_DYNAMIC_BIT) & 1 == 1
        }
    }

    /// `kind.name` for DataFlow/Type/ControlFlow/Resource edges.
    pub fn kind_name(&self) -> Option<&'static str> {
        let o = self.kind_ordinal();
        match self.family() {
            EdgeFamily::DataFlow => DATAFLOW_KINDS.get(o).copied(),
            EdgeFamily::Type => TYPE_KINDS.get(o).copied(),
            EdgeFamily::ControlFlow => CONTROL_FLOW_KINDS.get(o).copied(),
            EdgeFamily::Resource => RESOURCE_KINDS.get(o).copied(),
            EdgeFamily::Call => None,
        }
    }

    /// Explorer REST `type` (`DataFlow`, `Call`, ...).
    pub fn rest_type(&self) -> &'static str {
        match self.family() {
            EdgeFamily::DataFlow => "DataFlow",
            EdgeFamily::Call => "Call",
            EdgeFamily::Type => "Type",
            EdgeFamily::ControlFlow => "ControlFlow",
            EdgeFamily::Resource => "Resource",
        }
    }

    /// Cypher relationship type (`DATAFLOW`, `CALL`, ...).
    pub fn rel_type(&self) -> &'static str {
        match self.family() {
            EdgeFamily::DataFlow => "DATAFLOW",
            EdgeFamily::Call => "CALL",
            EdgeFamily::Type => "TYPE",
            EdgeFamily::ControlFlow => "CONTROL_FLOW",
            EdgeFamily::Resource => RESOURCE_REL_TYPES
                .get(self.kind_ordinal())
                .copied()
                .unwrap_or("RESOURCE"),
        }
    }
}

type ExtraComparisons = std::collections::HashMap<(u32, u32, u16), BranchComparison>;

#[inline]
pub fn parallel_index(targets: &[u32], index: usize) -> u16 {
    if index == 0 || targets[index - 1] != targets[index] {
        return 0;
    }
    (index - targets[..index].partition_point(|t| *t < targets[index])) as u16
}

fn expand_parallel(
    csr: &mut Csr,
    data: &[u8],
    comparisons: &mut ExtraComparisons,
) -> Result<(), GraphError> {
    let bad = || GraphError::Integrity("invalid graph.parallel".into());
    let mut input = Cursor::new(data);
    let count = input.u32().map_err(|_| bad())? as usize;
    if count == 0 || count > input.remaining() / 6 {
        return Err(bad());
    }
    let old_len = csr.targets.len();
    let len = csr_offset(old_len as u64 + count as u64)? as usize;
    let mut previous = 0;
    let mut extras = Vec::with_capacity(count);
    let mut ordinal = 0u16;
    for _ in 0..count {
        let index = input.u32().map_err(|_| bad())? as usize;
        if index >= old_len || index < previous {
            return Err(bad());
        }
        ordinal = if index == previous {
            ordinal.checked_add(1).ok_or_else(bad)?
        } else {
            1
        };
        previous = index;
        let label = input.u8().map_err(|_| bad())?;
        let op = input.u8().map_err(|_| bad())?;
        if op != 255 {
            if op > 5 || label & V3_EDGE_FAMILY_MASK != EDGE_FAMILY_CONTROL_FLOW {
                return Err(bad());
            }
            let from = csr.offsets.partition_point(|&n| n <= index as u32) - 1;
            let comparand = input.u32().map_err(|_| bad())?;
            comparisons.insert(
                (from as u32, csr.targets[index], ordinal),
                BranchComparison {
                    op: crate::metadata::ComparisonOp::from_ordinal(op.into()),
                    comparand,
                },
            );
        }
        extras.push((index, label));
    }
    if input.remaining() != 0 {
        return Err(bad());
    }
    csr.targets.resize(len, 0);
    csr.labels.resize(len, 0);
    let mut end = old_len;
    for (k, (index, label)) in extras.iter().copied().enumerate().rev() {
        let start = index + 1;
        csr.targets.copy_within(start..end, start + k + 1);
        csr.labels.copy_within(start..end, start + k + 1);
        csr.targets[start + k] = csr.targets[index];
        csr.labels[start + k] = label;
        end = start;
    }
    let mut k = 0;
    for offset in &mut csr.offsets {
        while k < count && extras[k].0 < *offset as usize {
            k += 1;
        }
        *offset += k as u32;
    }
    Ok(())
}

/// Compressed sparse row adjacency with parallel label bytes.
pub struct Csr {
    pub offsets: Vec<u32>,
    pub targets: Vec<u32>,
    pub labels: Vec<u8>,
}

impl Csr {
    #[inline]
    pub fn neighbors(&self, node: usize) -> (&[u32], &[u8]) {
        if node + 1 >= self.offsets.len() {
            return (&[], &[]);
        }
        let s = self.offsets[node] as usize;
        let e = self.offsets[node + 1] as usize;
        (&self.targets[s..e], &self.labels[s..e])
    }

    #[inline]
    pub fn degree(&self, node: usize) -> usize {
        if node + 1 >= self.offsets.len() {
            0
        } else {
            (self.offsets[node + 1] - self.offsets[node]) as usize
        }
    }
}

/// One key-set partition: a representative node and its multiplicity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeclaredKeyPartition {
    pub first: NodeId,
    pub count: usize,
}

/// The node records, with their length beside them. `Graph::node_offset` bounds every stored
/// offset by that length, and a `Bytes` only yields it by slicing its map again (variant, range
/// and map length, about ten instructions): a caller the compiler does not inline the lookup
/// into, and so cannot hoist the slice out of its loop for, paid that per node (Attempt334).
struct NodeData {
    bytes: Bytes,
    len: u64,
}

impl From<Bytes> for NodeData {
    fn from(bytes: Bytes) -> Self {
        let len = bytes.len() as u64;
        Self { bytes, len }
    }
}

impl std::ops::Deref for NodeData {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Clone, Copy, Default)]
struct TypeOrder {
    inversion: bool,
    non_strict: bool,
}

pub struct Graph {
    pub dir: PathBuf,
    node_version: u8,
    strings: StringTable,
    nodedata: NodeData,
    node_count: usize,
    node_offsets: Bytes,
    /// number of entries in nodeoffsets (= maxNodeId + 1)
    node_capacity: usize,
    type_index: Vec<Vec<NodeId>>,
    /// Whether each type list is in ascending id order, decided at load: a sorted list
    /// can be searched for an id; an unsorted one (a legacy or hand-made index) can
    /// only be walked.
    type_order: Vec<TypeOrder>,
    pub forward: Csr,
    pub backward: Csr,
    comparisons: Comparisons,
    extra_comparisons: ExtraComparisons,
    pub metadata: Metadata,
    // Ordinary queries use the specialized graph records. Decode the extra facts only when
    // an operation selects a stored definition, then retain its checked result.
    facts: std::sync::OnceLock<Result<crate::facts::wire::FactInventory, crate::facts::FactError>>,
    facts_initializer: parking_lot::Mutex<()>,
    pub class_overview: Option<ClassOverview>,
    pub resources: Option<Resources>,
    /// The declaration types and the key-set summaries over them, read on first use: the
    /// table is query-only state, and reading, binding and validating it before readiness
    /// charged every graph's load for declarations no request had asked for yet. The load
    /// still refuses a `graph.types` that is not the file `forward.properties` binds.
    declared: std::sync::OnceLock<Result<DeclaredState, crate::types::TypeError>>,
    /// The key-set summary the writer persisted beside the table (`graph.declared-keys`), bound
    /// to the `graph.types` the load verified; absent for a graph written without it or whose
    /// sidecar names another table. It answers the planner's declared-key questions without
    /// reading the table.
    declared_keys: Option<DeclaredKeySummary>,
    /// Persisted CallSite string accelerator, absent when the graph was built without it.
    call_site_index: Option<crate::callsite_index::CallSiteStringIndex>,
    /// Per-property proof that ordered CSR postings exactly describe the matcher's
    /// node domain. First-use validation is query work; cancelled proofs are retriable.
    ordered_call_site_valid: [std::sync::OnceLock<bool>; 4],
    ordered_call_site_initializers: [parking_lot::Mutex<()>; 4],
    /// `CallSite.ordinal` per call site, from the `graph.callsite-ordinals` sidecar; empty
    /// for a graph written before it existed.
    call_site_ordinals: crate::node::CallSiteOrdinals,
    /// Whether each CallSite property name is itself a dictionary string, decided once:
    /// the planner asks it for every graph on every query, and the answer is a fact
    /// about the graph, not the query.
    property_names_in_dictionary: std::sync::OnceLock<[bool; 4]>,
    /// Complete CallSite framing and in-range scalar IDs, proved on first query.
    /// Cancellation never publishes a partial validation result.
    call_site_scalar_validity: std::sync::OnceLock<bool>,
    /// One lazily built column per entry of [`crate::columns::RAW_STRING_FIELDS`].
    string_columns: Vec<std::sync::OnceLock<crate::columns::StringColumn>>,
    /// The build's completeness evidence (`graph.completeness`), read on first use: no
    /// query but a status question needs it.
    completeness: std::sync::OnceLock<Result<Option<CompletenessIndex>, String>>,
    /// The evidence file as the load mapped it, so a later read cannot pick up another
    /// generation of the directory.
    completeness_source: Result<Option<crate::completeness::Bound>, String>,
    /// The inventory the writer sealed the graph with; `None` for a graph written before it.
    manifest: Option<crate::manifest::GraphManifest>,
    fields: Option<Box<crate::fields::FieldSet>>,
}

/// One type a hierarchy walk reached: its name, its level, and the type it was reached from.
pub type HierarchyEntry = (String, usize, String);

/// The completeness evidence with the method identities the graph holds, so a callee's
/// status distinguishes a method the build read from one it never saw.
pub struct CompletenessIndex {
    pub evidence: crate::completeness::Completeness,
    methods_in_graph: std::collections::HashSet<String>,
}

impl crate::fields::GraphFields for Graph {
    fn field_keys(&self) -> impl Iterator<Item = crate::fields::FieldKey> {
        self.fields.iter().flat_map(|fields| fields.keys())
    }

    fn field(
        &self,
        key: crate::fields::FieldKey,
    ) -> Result<Option<&dyn crate::fields::Field>, String> {
        match &self.fields {
            Some(fields) => fields.get(key, &self.nodedata, &self.node_offsets),
            None => Ok(None),
        }
    }
}

impl Graph {
    /// Load a graph from its directory or from a `.graphite` container file.
    pub fn load(path: &Path) -> Result<Graph, GraphError> {
        let src = GraphSource::open(path)?;
        Self::decode(&src, Self::check_source(&src)?)
    }

    /// Finish both decoding and content identification before the server
    /// publishes this generation. As in the registry, failure to fingerprint
    /// an otherwise valid directory leaves just that diagnostic unavailable.
    pub fn load_with_fingerprint(path: &Path) -> Result<(Graph, Option<String>), GraphError> {
        let src = GraphSource::open(path)?;
        let manifest = Self::check_source(&src)?;
        let decode = || Self::decode(&src, manifest);
        let identify = || match &src {
            GraphSource::Dir(dir) => crate::container::fingerprint_of(dir).ok(),
            GraphSource::Container(c) => Some(c.fingerprint().unwrap_or_else(|| c.file_sha256())),
        };
        if src.is_container() || rayon::current_num_threads() == 1 {
            return Ok((decode()?, identify()));
        }
        // Keep the decoder on its original thread. The two hash lanes use the
        // existing pool and never hold the registry lock. Even an error joins
        // both lanes before returning to the caller.
        let mut fingerprint = None;
        let graph = rayon::in_place_scope(|scope| {
            scope.spawn(|_| fingerprint = identify());
            decode()
        })?;
        Ok((graph, fingerprint))
    }

    fn check_source(
        src: &GraphSource,
    ) -> Result<Option<crate::manifest::GraphManifest>, GraphError> {
        // Before anything is decoded: a file the manifest lists at another size is not the
        // file that was saved, and decoding it would answer from the wrong bytes.
        let manifest = crate::manifest::check_sizes(src).map_err(GraphError::Integrity)?;
        // Same-size damage needs every byte hashed: opt in where startup time allows it.
        if crate::manifest::verify_on_load() {
            let failures = crate::manifest::verify(src).map_err(GraphError::Integrity)?;
            if !failures.is_empty() {
                return Err(GraphError::Integrity(failures.join("; ")));
            }
        }
        Ok(manifest)
    }

    fn decode(
        src: &GraphSource,
        manifest: Option<crate::manifest::GraphManifest>,
    ) -> Result<Graph, GraphError> {
        let dir = src.location().to_path_buf();
        let io = |(path, e)| GraphError::Io(path, e);
        // Parallel-ish: strings and bvgraph are the heavy ones.
        let (strings, bv) =
            rayon::join(|| StringTable::load(src), || BvGraph::load(src, "forward"));
        let strings = strings?;
        let bv = bv?;

        let nodedata = src.require("graph.nodedata").map_err(io)?;
        if nodedata.len() < 8 {
            return Err(GraphError::BadHeader("graph.nodedata"));
        }
        // Keep all existing random and sequential decoders inside the core,
        // including reads reached indirectly through a derived index.
        let (nodedata, fields) =
            crate::fields::open(nodedata, manifest.as_ref()).map_err(GraphError::Integrity)?;
        let node_version = check_header(read_i32_at(&nodedata, 0), MAGIC_NODEDATA)
            .ok_or(GraphError::BadHeader("graph.nodedata"))?
            & !crate::fields::MARKER;
        // A newer format holds a kind this reader does not know (`schema/node-records.txt`).
        if !(1..=crate::node::NEWEST_NODE_FORMAT).contains(&node_version) {
            return Err(GraphError::BadVersion(node_version, "graph.nodedata"));
        }
        let node_count = read_i32_at(&nodedata, 4).max(0) as usize;

        let (node_offsets, scan) = if fields.is_some() {
            src.offsets_for_scan().map_err(io)?
        } else {
            (src.require("graph.nodeoffsets").map_err(io)?, None)
        };
        if node_offsets.len() < 8 {
            return Err(GraphError::Integrity(format!(
                "graph.nodeoffsets holds {} bytes, expected at least 8 for the header",
                node_offsets.len()
            )));
        }
        check_header(read_i32_at(&node_offsets, 0), MAGIC_NODEOFFSETS)
            .ok_or(GraphError::BadHeader("graph.nodeoffsets"))?;
        let node_capacity = read_i32_at(&node_offsets, 4).max(0) as usize;
        if node_offsets.len() < 8 + node_capacity * 8 {
            return Err(GraphError::Integrity(format!(
                "graph.nodeoffsets holds {} bytes for {node_capacity} node ids",
                node_offsets.len()
            )));
        }

        if let Some(fields) = &fields {
            fields
                .check_offsets(&nodedata, scan.as_deref().unwrap_or(&node_offsets))
                .map_err(GraphError::Integrity)?;
        }
        drop(scan);
        let (type_index, type_order) =
            load_type_index(&src.require("graph.typeindex").map_err(io)?)?;

        let labels = src.require("graph.labels").map_err(io)?;
        // The compressed graph is decoded without bounds proofs; damaged bytes that pass the
        // size check surface as a decoding panic, which is a corrupt graph, not a crash.
        let forward = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            build_forward_csr(&bv, &labels)
        }))
        .map_err(|_| {
            GraphError::Integrity("forward.graph or forward.offsets does not decode".to_string())
        })??;
        // The CSR owns its copied labels; release the source map before further loading.
        drop(labels);
        drop(bv);
        let mut forward = forward;
        let mut extra_comparisons = ExtraComparisons::new();
        if let Some(entry) = manifest
            .as_ref()
            .and_then(|m| m.entries.get("graph.parallel"))
        {
            use sha2::Digest;
            let bytes = src.require("graph.parallel").map_err(io)?;
            if crate::manifest::hex(&sha2::Sha256::digest(&bytes[..])) != entry.sha256 {
                return Err(GraphError::Integrity(
                    "graph.parallel digest mismatch".into(),
                ));
            }
            expand_parallel(&mut forward, &bytes, &mut extra_comparisons)?;
        }
        let backward = build_backward_csr(&forward);

        let comparisons = match src.bytes("graph.comparisons").map_err(io)? {
            Some(bytes) => Comparisons::parse(&bytes)?,
            None => Comparisons::empty(),
        };
        let metadata_bytes = src.require("graph.metadata").map_err(io)?;
        let metadata = Metadata::parse(&metadata_bytes)?;
        // Parsed metadata owns every value, including the optional ordinal binding.
        drop(metadata_bytes);
        let class_overview = match src.bytes("graph.classoverview").map_err(io)? {
            Some(bytes) => Some(ClassOverview::parse(&bytes)?),
            None => None,
        };
        let resources = match src.bytes("graph.resources").map_err(io)? {
            Some(bytes) => Some(Resources::parse(&bytes)?),
            None => None,
        };
        // The CallSite string accelerator the graph was built with. Its absence only
        // costs speed; a file that does not describe this graph is fatal, since
        // answering from a stale index would be wrong.
        let content_identity = src
            .bytes("graph.callsite-string-content.identity")
            .ok()
            .flatten()
            .and_then(|b| <[u8; 32]>::try_from(&b[..]).ok());
        let call_site_index = crate::callsite_index::CallSiteStringIndex::load_from(
            src,
            strings.len(),
            content_identity.as_ref(),
        )
        .map_err(|e| GraphError::CallSiteIndex(e.to_string()))?;
        // The ordinal sidecar is optional, and one that is not the sidecar graph.metadata
        // binds (left behind by a writer that did not know it) is read as absent: the graph is
        // complete without it, as it is for a reader that predates it.
        let call_site_ordinals = src
            .bytes("graph.callsite-ordinals")
            .map_err(io)?
            .and_then(|bytes| {
                crate::node::CallSiteOrdinals::parse_bytes(
                    bytes,
                    metadata.call_site_ordinal_digest.as_ref(),
                )
            })
            .unwrap_or_default();

        // The key summary is read only against the table digest the binding check just verified
        // and the node layout digest the save recorded beside the nodes: a sidecar left beside a
        // rewritten table, or copied under another graph with the same table and other node ids,
        // names a digest the directory no longer has, and is read as absent, as the ordinal
        // sidecar is. Its own trailing digest refuses a parsable bit flip.
        let types_digest = crate::types::DeclaredTypes::bound_digest(src)?;
        let layout_digest = crate::types::DeclaredTypes::node_layout_binding(src)?;
        let declared_keys = match (types_digest, layout_digest) {
            (Some(types), Some(layout)) => src
                .bytes("graph.declared-keys")
                .map_err(io)?
                .and_then(|bytes| DeclaredKeySummary::parse(&bytes, &types, &layout)),
            _ => None,
        };
        let mut graph = Graph {
            dir,
            node_version,
            strings,
            nodedata: nodedata.into(),
            node_count,
            node_offsets,
            node_capacity,
            type_index,
            type_order,
            forward,
            backward,
            comparisons,
            extra_comparisons,
            metadata,
            facts: std::sync::OnceLock::new(),
            facts_initializer: parking_lot::Mutex::new(()),
            class_overview,
            resources,
            declared: std::sync::OnceLock::new(),
            declared_keys,
            call_site_index,
            ordered_call_site_valid: std::array::from_fn(|_| std::sync::OnceLock::new()),
            ordered_call_site_initializers: Default::default(),
            call_site_ordinals,
            property_names_in_dictionary: std::sync::OnceLock::new(),
            call_site_scalar_validity: std::sync::OnceLock::new(),
            string_columns: (0..crate::columns::RAW_STRING_FIELDS.len())
                .map(|_| std::sync::OnceLock::new())
                .collect(),
            completeness: std::sync::OnceLock::new(),
            completeness_source: crate::completeness::bind(src),
            manifest,
            fields,
        };
        // A summary that is bound but does not describe these nodes (a partition count that is
        // not the tag's node count, a first id no node of the tag has) is refused, and the
        // partitions are computed from the table and the nodes when first asked.
        if let Some(summary) = graph.declared_keys {
            if !graph.summary_describes_nodes(&summary) {
                graph.declared_keys = None;
            }
        }
        if graph.call_site_index.is_none() && graph.count_by_tag(TAG_CALL_SITE_NODE) > 0 {
            // No persisted index: build the same structure in memory, as the Kotlin
            // server does for a graph written before the index existed.
            let mut ids: Vec<NodeId> = graph.ids_by_tag(TAG_CALL_SITE_NODE).to_vec();
            ids.sort_unstable();
            let data = &graph.nodedata;
            let call_sites = ids.iter().map(|&id| {
                let s = graph
                    .node_offset(id)
                    .and_then(|off| read_call_site_scalar_strings(data, off))
                    .ok_or_else(|| {
                        crate::callsite_index::IndexError::Mismatch(format!(
                            "invalid CallSite {id} in graph.nodedata"
                        ))
                    })?;
                Ok((
                    id,
                    [s.caller_class, s.caller_name, s.callee_class, s.callee_name],
                ))
            });
            let strings = &graph.strings;
            let built = crate::callsite_index::CallSiteStringIndex::try_build(
                strings.len(),
                &|i| strings.get(i).to_string(),
                call_sites,
            )
            .map_err(|e| GraphError::CallSiteIndex(e.to_string()))?;
            graph.call_site_index = Some(built);
        }
        Ok(graph)
    }

    /// The build's completeness evidence; `Ok(None)` for a graph whose frontend recorded none,
    /// which answers no status rather than one it cannot know.
    pub fn completeness(&self) -> Result<Option<&CompletenessIndex>, String> {
        self.completeness
            .get_or_init(|| {
                let Some(bound) = self.completeness_source.as_ref().map_err(Clone::clone)? else {
                    return Ok(None);
                };
                Ok(bound.parse()?.map(|evidence| CompletenessIndex {
                    evidence,
                    methods_in_graph: self
                        .metadata
                        .methods
                        .iter()
                        .map(|m| m.identity(&self.strings))
                        .collect(),
                }))
            })
            .as_ref()
            .map(Option::as_ref)
            .map_err(Clone::clone)
    }

    /// The manifest the graph was sealed with: its producer, format and files.
    pub fn manifest(&self) -> Option<&crate::manifest::GraphManifest> {
        self.manifest.as_ref()
    }

    /// The optional files this graph holds, which name the facts its writer recorded: the
    /// manifest's list for a sealed graph, else what the directory or container holds.
    pub fn recorded_files(&self) -> Vec<String> {
        if let Some(manifest) = &self.manifest {
            return manifest.entries.keys().cloned().collect();
        }
        let Ok(src) = GraphSource::open(&self.dir) else {
            return Vec::new();
        };
        crate::container::REQUIRED_ENTRIES
            .iter()
            .chain(crate::container::OPTIONAL_ENTRIES.iter())
            .filter(|name| matches!(src.size(name), Ok(Some(_))))
            .map(|name| name.to_string())
            .collect()
    }

    /// Breadth-first walk of the type hierarchy from `root`, `subtypes` or supertypes,
    /// at most `depth` levels, skipping the first `offset` types and returning at most
    /// `limit`: each `(type, depth, parent)`, in a fixed order (by level, then by name),
    /// and whether a type exists past the page. `Ok(None)` when `root` is not a type the
    /// hierarchy index names.
    ///
    /// A level is ordered whole before the page is cut from it, so a wide level costs its
    /// width whatever the page size: `visit` is called for every hierarchy entry the walk
    /// examines (the root lookup's, then each child's), and the first error it returns
    /// stops the walk. The caller bounds the work there, with a budget, a deadline or
    /// cancellation.
    pub fn type_hierarchy<E>(
        &self,
        root: &str,
        subtypes: bool,
        depth: usize,
        offset: usize,
        limit: usize,
        visit: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<(Vec<HierarchyEntry>, bool)>, E> {
        let (pairs, index) = if subtypes {
            (&self.metadata.subtypes, &self.metadata.subtypes_index)
        } else {
            (&self.metadata.supertypes, &self.metadata.supertypes_index)
        };
        let mut root_id = None;
        'lookup: for (key, values) in self
            .metadata
            .subtypes
            .iter()
            .chain(self.metadata.supertypes.iter())
        {
            for id in std::iter::once(key).chain(values.iter()) {
                visit()?;
                if self.strings.get(*id as usize) == root {
                    root_id = Some(*id);
                    break 'lookup;
                }
            }
        }
        let Some(root_id) = root_id else {
            return Ok(None);
        };
        let mut seen = std::collections::HashSet::from([root_id]);
        let mut level = vec![root_id];
        let mut skipped = 0usize;
        let mut out = Vec::new();
        for d in 1..=depth {
            let mut next: Vec<(StrId, StrId)> = Vec::new();
            for parent in &level {
                if let Some(&i) = index.get(parent) {
                    for child in &pairs[i].1 {
                        visit()?;
                        if seen.insert(*child) {
                            next.push((*child, *parent));
                        }
                    }
                }
            }
            next.sort_by(|a, b| {
                self.strings
                    .get(a.0 as usize)
                    .cmp(self.strings.get(b.0 as usize))
            });
            for (child, parent) in &next {
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                if out.len() == limit {
                    return Ok(Some((out, true)));
                }
                out.push((
                    self.strings.get(*child as usize).to_string(),
                    d,
                    self.strings.get(*parent as usize).to_string(),
                ));
            }
            if next.is_empty() {
                break;
            }
            level = next.into_iter().map(|(child, _)| child).collect();
        }
        Ok(Some((out, false)))
    }

    /// The analysis status of `method` (see `AnalysisStatus` in the JVM core): whether the
    /// graph holds everything its body produces, and if not, why. `None` without evidence.
    pub fn analysis_status(&self, method: &MethodDesc) -> Result<Option<&'static str>, String> {
        Ok(self.completeness()?.map(|index| {
            let identity = method.identity(&self.strings);
            index.evidence.status_of(
                self.strings.get(method.declaring_class as usize),
                &identity,
                index.methods_in_graph.contains(&identity),
            )
        }))
    }

    /// Why the dispatch of the call on a function value `id` is incomplete, if it is.
    pub fn dispatch_gap(&self, id: NodeId) -> Result<Option<&str>, String> {
        Ok(self
            .completeness()?
            .and_then(|index| index.evidence.call_site_gaps.get(&id).map(String::as_str)))
    }

    /// Decoding inputs are immutable once loaded; derived indexes rely on them.
    pub fn strings(&self) -> &StringTable {
        &self.strings
    }

    pub fn node_version(&self) -> u8 {
        self.node_version
    }

    /// The declaration state, read on first use. A table that fails to read is reported
    /// once and absent from then on; [`Self::declared_types_error`] keeps the reason.
    fn declared(&self) -> &Result<DeclaredState, crate::types::TypeError> {
        self.declared.get_or_init(|| {
            let state = DeclaredState::read(self);
            if let Err(error) = &state {
                eprintln!(
                    "{}: declared types unavailable: {error}",
                    self.dir.display()
                );
            }
            state
        })
    }

    pub fn declared_types(&self) -> Option<&crate::types::DeclaredTypes> {
        self.declared().as_ref().ok()?.table.as_ref()
    }

    /// Why [`Self::declared_types`] is absent although the graph binds a table.
    pub fn declared_types_error(&self) -> Option<&crate::types::TypeError> {
        self.declared().as_ref().err()
    }

    /// Whether the declaration state has been read: a query that never consults the table
    /// must leave it unread (`graph.types` untouched).
    pub fn declared_types_initialized(&self) -> bool {
        self.declared.get().is_some()
    }

    /// The read failure of a declaration state that has already been read; `None` for a state
    /// not yet read, which this never reads (unlike [`Self::declared_types_error`]).
    pub fn declared_types_failure(&self) -> Option<&crate::types::TypeError> {
        self.declared.get()?.as_ref().err()
    }

    /// Test hook: a graph whose declaration state failed to read with `message`, as a table
    /// whose internal metadata digest no longer matches does after a successful load.
    #[doc(hidden)]
    pub fn with_declared_types_error(mut self, message: &str) -> Self {
        self.declared = std::sync::OnceLock::from(Err(crate::types::TypeError(message.into())));
        self
    }

    /// Mutations cannot leave derived key partitions stale, including unwinding
    /// from the updater: invalidate first and rebuild only after normal return.
    pub fn update_declared_types(
        &mut self,
        update: impl FnOnce(&mut Option<crate::types::MutableDeclaredTypes>),
    ) {
        self.declared();
        if matches!(self.declared.get(), Some(Err(_))) {
            self.declared = std::sync::OnceLock::from(Ok(DeclaredState {
                table: None,
                partitions: [None; 3],
            }));
        }
        let state = self
            .declared
            .get_mut()
            .and_then(|state| state.as_mut().ok())
            .expect("declared state read above");
        state.partitions = [None; 3];
        crate::types::DeclaredTypes::update_slot(&mut state.table, update);
        let partitions = match self.declared.get() {
            Some(Ok(state)) => self.compute_declared_key_partitions(state.table.as_ref()),
            _ => [None; 3],
        };
        if let Some(Ok(state)) = self.declared.get_mut() {
            state.partitions = partitions;
        }
    }

    /// The key-set partitions of `tag`'s nodes, [unbound, bound]. Answered from the persisted
    /// summary while the table is unread, so a `keys()` histogram over a fresh graph reads no
    /// table; once the table has been read or replaced, its own state answers.
    pub fn declared_key_partitions(&self, tag: u8) -> Option<&[DeclaredKeyPartition; 2]> {
        let index = usize::from(tag.checked_sub(crate::node::TAG_FIELD_NODE)?);
        let state = match (self.declared.get(), &self.declared_keys) {
            (None, Some(summary)) => return summary.partitions.get(index)?.as_ref(),
            (Some(state), _) => state,
            (None, None) => self.declared(),
        };
        state.as_ref().ok()?.partitions.get(index)?.as_ref()
    }

    /// Whether `tag`'s nodes can carry declarations here: the table has fields (Field) or
    /// methods (Parameter, Return). Answered from the persisted summary while the table is
    /// unread, else from the table; `false` for any other tag, or a table that cannot be read.
    pub fn declared_members_present(&self, tag: u8) -> bool {
        use crate::node::{TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE};
        let fields = match tag {
            TAG_FIELD_NODE => true,
            TAG_PARAMETER_NODE | TAG_RETURN_NODE => false,
            _ => return false,
        };
        if let (None, Some(summary)) = (self.declared.get(), &self.declared_keys) {
            return if fields {
                summary.field_count != 0
            } else {
                summary.method_count != 0
            };
        }
        self.declared_types().is_some_and(|table| {
            if fields {
                table.field_count() != 0
            } else {
                table.method_count() != 0
            }
        })
    }

    /// Whether the load bound a persisted key summary to this graph's table.
    pub fn has_persisted_declared_keys(&self) -> bool {
        self.declared_keys.is_some()
    }

    /// Whether `summary` is consistent with this graph's nodes: for every tag it covers, the ids
    /// of that tag are ascending (the only case the writer summarizes), the two partitions add
    /// up to exactly that tag's node count, and each non-empty partition's first id is a node of
    /// the tag (an empty one records 0). The table's own counts are checked when it is read
    /// ([`DeclaredState::read`]).
    fn summary_describes_nodes(&self, summary: &DeclaredKeySummary) -> bool {
        use crate::node::{TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE};
        [TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE]
            .into_iter()
            .zip(&summary.partitions)
            .all(|(tag, partitions)| {
                let Some(partitions) = partitions else {
                    return true;
                };
                let ids = self.ids_by_tag(tag);
                if ids.windows(2).any(|pair| pair[0] >= pair[1]) {
                    return false;
                }
                let total = partitions[0].count.checked_add(partitions[1].count);
                total == Some(ids.len())
                    && partitions.iter().all(|partition| {
                        if partition.count == 0 {
                            partition.first == 0
                        } else {
                            ids.binary_search(&partition.first).is_ok()
                        }
                    })
            })
    }

    /// Test and audit hook: the partitions recomputed from the table and the nodes, ignoring any
    /// persisted summary, so a writer's summary can be checked against this reader's computation.
    #[doc(hidden)]
    pub fn recomputed_declared_key_partitions(&self) -> [Option<[DeclaredKeyPartition; 2]>; 3] {
        self.compute_declared_key_partitions(self.declared_types())
    }

    #[cfg(test)]
    fn rebuild_declared_key_partitions(&mut self) {
        self.update_declared_types(|_| {});
    }

    fn compute_declared_key_partitions(
        &self,
        table: Option<&crate::types::DeclaredTypes>,
    ) -> [Option<[DeclaredKeyPartition; 2]>; 3] {
        use crate::node::{NodeKind, TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE};
        let mut result = [None; 3];
        let Some(table) = table else {
            return result;
        };
        for tag in [TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE] {
            if (tag == TAG_FIELD_NODE && table.field_count() == 0)
                || (tag != TAG_FIELD_NODE && table.method_count() == 0)
            {
                continue;
            }
            let ids = self.ids_by_tag(tag);
            if ids.windows(2).any(|pair| pair[0] > pair[1]) {
                continue;
            }
            let mut partitions = [DeclaredKeyPartition::default(); 2];
            // One previous-method binding is sufficient for adjacent parameter
            // records. It is scratch for this load, never a retained method cache.
            let mut previous_method: Option<(MethodDesc, Option<usize>)> = None;
            let mut complete = true;
            for &id in ids {
                let Some(node) = self.declared_summary_node(id, tag) else {
                    complete = false;
                    break;
                };
                // Summaries are optional accelerators. An undecodable binding
                // leaves the existing query path in charge of malformed input.
                // Do not allocate an unbounded temporary descriptor/key during
                // startup. Oversized identities use the unchanged query fallback.
                let mut key_bytes = 0usize;
                let mut valid_string = |id: StrId| {
                    if (id as usize) >= self.strings.len() {
                        return false;
                    }
                    key_bytes = key_bytes
                        .saturating_add(self.strings.get(id as usize).len().saturating_add(2));
                    key_bytes <= 1_000_000
                };
                let valid_binding = match &node.kind {
                    NodeKind::Field {
                        declaring_class,
                        name,
                        field_type,
                        ..
                    } => [*declaring_class, *name, *field_type]
                        .into_iter()
                        .all(&mut valid_string),
                    NodeKind::Parameter { method, .. } | NodeKind::Return { method, .. } => {
                        [method.declaring_class, method.name, method.return_type]
                            .into_iter()
                            .all(&mut valid_string)
                            && method
                                .parameter_types
                                .iter()
                                .copied()
                                .all(&mut valid_string)
                    }
                    _ => false,
                };
                if !valid_binding {
                    complete = false;
                    break;
                }
                let bound = match &node.kind {
                    NodeKind::Parameter { method, index, .. } => {
                        let count = match &previous_method {
                            Some((previous, count)) if previous == method => *count,
                            _ => {
                                let count = table
                                    .method(method, &self.strings)
                                    .map(|m| m.parameters.len());
                                previous_method = Some((method.clone(), count));
                                count
                            }
                        };
                        count.is_some_and(|count| usize::try_from(*index).is_ok_and(|i| i < count))
                    }
                    _ => table.node_type_id(&node, &self.strings).is_some(),
                };
                let partition = &mut partitions[usize::from(bound)];
                if partition.count == 0 {
                    partition.first = id;
                }
                partition.count += 1;
            }
            if complete {
                result[usize::from(tag - TAG_FIELD_NODE)] = Some(partitions);
            }
        }
        result
    }

    fn declared_summary_node(&self, id: NodeId, tag: u8) -> Option<Node> {
        if id as usize >= self.node_capacity {
            return None;
        }
        let slot = (id as usize).checked_mul(8)?.checked_add(8)?;
        let offset = i64::from_be_bytes(
            self.node_offsets
                .get(slot..slot.checked_add(8)?)?
                .try_into()
                .ok()?,
        );
        let offset = usize::try_from(offset.checked_sub(1)?).ok()?;
        // Slice first: the cursor starts at zero, so malformed offsets cannot
        // overflow its arithmetic. Only these three flat layouts are decoded.
        decode_declared_summary_node(self.nodedata.get(offset..)?, id, tag)
    }

    /// The persisted CallSite string accelerator, when the graph directory carries one.
    #[inline]
    pub fn call_site_index(&self) -> Option<&crate::callsite_index::CallSiteStringIndex> {
        self.call_site_index.as_ref()
    }

    /// Coordinate concurrent query proofs of one immutable property. Keep the
    /// guard only for the call to `validated_ordered_call_site`, never across
    /// graphs. Waiting checks cancellation without charging validation work.
    /// A missing guard means no coordination is needed, not that the index is valid.
    /// Validation is serial even when called from a Rayon worker. While holding
    /// this non-reentrant lock, polls must only check cancellation and work.
    /// Do not yield to Rayon or start another proof from inside a poll.
    pub fn ordered_call_site_proof_guard<E>(
        &self,
        property: usize,
        mut wait: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<impl Drop + '_>, E> {
        let Some(slot) = self.ordered_call_site_valid.get(property) else {
            return Ok(None);
        };
        if slot.get().is_some() || self.call_site_index.is_none() {
            return Ok(None);
        }
        loop {
            wait()?;
            if let Some(guard) = self.ordered_call_site_initializers[property]
                .try_lock_for(std::time::Duration::from_millis(1))
            {
                return Ok(Some(guard));
            }
        }
    }

    /// The index is safe for bounded ordered reads only when it exactly matches
    /// the normal matcher's complete CallSite domain. No rows may be emitted until
    /// this proof has succeeded for every participating graph.
    pub fn validated_ordered_call_site<E>(
        &self,
        property: usize,
        mut poll: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<&crate::callsite_index::CallSiteStringIndex>, E> {
        poll()?;
        let Some(slot) = self.ordered_call_site_valid.get(property) else {
            return Ok(None);
        };
        let Some(index) = self.call_site_index.as_ref() else {
            return Ok(None);
        };
        if let Some(valid) = slot.get() {
            return Ok(valid.then_some(index));
        }
        if !self.strings.try_canonical_dictionary(&mut poll)? {
            let _ = slot.set(false);
            return Ok(None);
        }
        let ids = self.ids_by_tag(TAG_CALL_SITE_NODE);
        if ids.len() != index.call_site_count() {
            let _ = slot.set(false);
            return Ok(None);
        }
        for (at, pair) in ids.windows(2).enumerate() {
            if at & 1023 == 0 {
                poll()?;
            }
            if pair[0] >= pair[1] {
                let _ = slot.set(false);
                return Ok(None);
            }
        }
        let mut seen = vec![0u64; self.node_capacity.div_ceil(64)];
        let mut visited = 0usize;
        let mut valid = index.validate_property(property, |id, sid| {
            if visited & 1023 == 0 {
                poll()?;
            }
            visited += 1;
            if id as usize >= self.node_capacity {
                return Ok(false);
            }
            let word = &mut seen[id as usize / 64];
            let bit = 1u64 << (id % 64);
            if *word & bit != 0 {
                return Ok(false);
            }
            let Some(fields) = self.call_site_scalar_strings(id) else {
                return Ok(false);
            };
            // Ordered reads skip losing rows, including their other safe scalar
            // projections. Every raw field must therefore be a valid dictionary
            // reference, not only the field supplying this index's sort key.
            // On failure the caller keeps the original row evaluator and its
            // encounter-ordered malformed-input panic/error behavior.
            let fields = [
                fields.caller_class,
                fields.caller_name,
                fields.callee_class,
                fields.callee_name,
            ];
            if fields
                .iter()
                .any(|field| *field as usize >= self.strings.len())
                || fields[property] != sid
            {
                return Ok(false);
            }
            *word |= bit;
            Ok(true)
        })?;
        if valid {
            for (at, &id) in ids.iter().enumerate() {
                if at & 1023 == 0 {
                    poll()?;
                }
                if id as usize >= self.node_capacity
                    || seen[id as usize / 64] & (1u64 << (id % 64)) == 0
                {
                    valid = false;
                    break;
                }
            }
        }
        poll()?;
        let _ = slot.set(valid);
        Ok(valid.then_some(index))
    }

    #[inline]
    pub fn str(&self, id: StrId) -> &str {
        self.strings.get(id as usize)
    }

    /// Number of node records.
    #[inline]
    pub fn node_count(&self) -> usize {
        self.node_count
    }

    /// Logical bytes of the mapped entry ranges retained by this graph: node records,
    /// node offsets, the persisted CallSite string index and the ordinal sidecar. A
    /// container entry counts only its range, not the whole shared map. This is neither
    /// unique physical mapping size nor resident memory. Adjacency, strings and the
    /// ordinal rank index are owned memory and are not counted here.
    pub fn mapped_bytes(&self) -> u64 {
        let index = self
            .call_site_index
            .as_ref()
            .map_or(0, |i| i.mapped_bytes());
        self.nodedata.len() as u64
            + self
                .fields
                .as_ref()
                .map_or(0, |fields| fields.mapped as u64)
            + self.node_offsets.len() as u64
            + index
            + self.call_site_ordinals.mapped_bytes()
    }

    /// maxNodeId + 1
    #[inline]
    pub fn node_capacity(&self) -> usize {
        self.node_capacity
    }

    #[inline]
    pub fn edge_count(&self) -> usize {
        self.forward.targets.len()
    }

    /// Byte offset of a node record in nodedata, if the node exists.
    #[inline(always)]
    pub fn node_offset(&self, id: NodeId) -> Option<usize> {
        let i = id as usize;
        if i >= self.node_capacity {
            return None;
        }
        // A stored offset is one past the record's position, and zero says "no node". An offset
        // past the node data is damage the size check cannot see (a flipped bit): it names no
        // record, rather than a slice past the end of the map. One unsigned comparison refuses
        // all three, since zero and a negative offset wrap past any length: the hot scans pay
        // for the bound what they paid for the zero test alone (Attempt329).
        let offset = (read_i64_at(&self.node_offsets, 8 + i * 8) as u64).wrapping_sub(1);
        if offset < self.nodedata.len {
            Some(offset as usize)
        } else {
            None
        }
    }

    #[inline]
    pub fn has_node(&self, id: NodeId) -> bool {
        self.node_offset(id).is_some()
    }

    /// Node tag without decoding the record.
    #[inline]
    pub fn node_tag(&self, id: NodeId) -> Option<u8> {
        self.node_offset(id).map(|o| self.nodedata[o + 4])
    }

    /// The complete fixed IntConstant record, without constructing a Node.
    /// None also means another kind or a truncated record; callers retain their
    /// ordinary node-property fallback in those cases.
    pub fn int_constant_value(&self, id: NodeId) -> Option<i32> {
        read_int_constant_value(&self.nodedata, self.node_offset(id)?)
    }

    /// Selected scalar properties may avoid full Node allocation, but never accept
    /// a CallSite whose complete variable-length record is truncated.
    pub fn call_site_scalar_strings(&self, id: NodeId) -> Option<CallSiteStrings> {
        read_call_site_scalar_strings(&self.nodedata, self.node_offset(id)?)
    }

    /// Whether this generation already has a complete CallSite scalar proof.
    /// Consulting it neither starts validation nor waits for another reader.
    pub fn has_validated_call_site_scalars(&self) -> bool {
        self.call_site_scalar_validity.get() == Some(&true)
    }

    /// Prove the complete CallSite scalar domain before a query omits later rows.
    /// This certificate belongs to an immutable loaded graph, not its path/name.
    /// A malformed record declines the optimization, keeping the eager evaluator's
    /// first-error order. An interrupted attempt publishes neither true nor false.
    pub fn call_site_scalar_records_valid<E>(
        &self,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, E> {
        check()?;
        if let Some(valid) = self.call_site_scalar_validity.get() {
            return Ok(*valid);
        }
        let mut valid = true;
        for &id in self.ids_by_tag(TAG_CALL_SITE_NODE) {
            check()?;
            let Some(fields) = self.call_site_scalar_strings(id) else {
                valid = false;
                break;
            };
            if [
                fields.caller_class,
                fields.caller_name,
                fields.callee_class,
                fields.callee_name,
            ]
            .iter()
            .any(|&sid| sid as usize >= self.strings.len())
            {
                valid = false;
                break;
            }
        }
        check()?;
        let _ = self.call_site_scalar_validity.set(valid);
        Ok(valid)
    }

    pub fn node(&self, id: NodeId) -> Option<Node> {
        let off = self.node_offset(id)?;
        let mut node = Node::read(&self.nodedata, off, self.node_version).ok()?;
        if let crate::node::NodeKind::CallSite { ordinal, .. } = &mut node.kind {
            *ordinal = self.call_site_ordinals.get(id);
        }
        Some(node)
    }

    /// `CallSite.ordinal` of node `id`, from the sidecar; `None` for another node or a graph
    /// without the sidecar.
    #[inline]
    pub fn call_site_ordinal(&self, id: NodeId) -> Option<i32> {
        self.call_site_ordinals.get(id)
    }

    /// `CallSite.origin` of node `id`: the call site a derived one was resolved from, from
    /// the sidecar; `None` for any other node or a graph without the sidecar.
    #[inline]
    pub fn call_site_origin(&self, id: NodeId) -> Option<NodeId> {
        self.call_site_ordinals.origin(id)
    }

    /// The call sites derived from call site `origin`: the lambda bodies a call on a
    /// function value was resolved to.
    pub fn call_sites_derived_from(&self, origin: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.call_site_ordinals.derived_from(origin)
    }

    /// Raw nodedata bytes (for zero-copy property probes).
    #[inline]
    pub fn nodedata(&self) -> &[u8] {
        &self.nodedata
    }

    #[inline]
    pub fn call_site_strings_at(&self, offset: usize) -> CallSiteStrings {
        read_call_site_strings(&self.nodedata, offset)
    }

    /// Whether the name of CallSite property `property` (in
    /// [`crate::node::CALL_SITE_PROPERTY_NAMES`] order) occurs in this graph's dictionary.
    ///
    /// An Annotation node can carry any dictionary string as a value-pair key, so this is
    /// what decides whether a CallSite property name could reach one. Four binary
    /// searches over a front-coded dictionary, done once per graph rather than per plan.
    pub fn property_name_in_dictionary(&self, property: usize) -> bool {
        self.property_names_in_dictionary.get_or_init(|| {
            std::array::from_fn(|i| {
                self.strings
                    .index_of(crate::node::CALL_SITE_PROPERTY_NAMES[i])
                    .is_some()
            })
        })[property]
    }

    /// The string column for slot `slot` of [`crate::columns::RAW_STRING_FIELDS`],
    /// built on first use from the tag's records.
    pub fn string_column(&self, slot: usize) -> &crate::columns::StringColumn {
        self.string_columns[slot].get_or_init(|| {
            let field = crate::columns::RAW_STRING_FIELDS[slot];
            crate::columns::StringColumn::build(
                &self.nodedata,
                self.ids_by_tag(field.tag),
                &|id| self.node_offset(id),
                field.offset,
            )
        })
    }

    pub fn call_site_strings(&self, id: NodeId) -> Option<CallSiteStrings> {
        let off = self.node_offset(id)?;
        if self.nodedata[off + 4] != TAG_CALL_SITE_NODE {
            return None;
        }
        Some(read_call_site_strings(&self.nodedata, off))
    }

    /// Node ids with the given tag, in nodedata write order.
    #[inline]
    pub fn ids_by_tag(&self, tag: u8) -> &[NodeId] {
        self.type_index
            .get(tag as usize)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Whether [`Graph::ids_by_tag`] for `tag` is in ascending order, so that the
    /// entries equal to an id are one contiguous run a binary search finds.
    pub fn ids_by_tag_sorted(&self, tag: u8) -> bool {
        self.type_order
            .get(tag as usize)
            .is_none_or(|order| !order.inversion)
    }

    /// The merged node walk can use ID order only for strictly increasing lists.
    /// Unlike a binary search, this excludes adjacent equal IDs.
    pub fn ids_by_tag_strictly_increasing(&self, tag: u8) -> bool {
        self.type_order
            .get(tag as usize)
            .is_none_or(|order| !order.non_strict)
    }

    pub fn count_by_tag(&self, tag: u8) -> usize {
        self.ids_by_tag(tag).len()
    }

    /// All node ids in typeindex order (tag 0..15).
    pub fn all_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.type_index.iter().flat_map(|v| v.iter().copied())
    }

    #[inline]
    pub fn outgoing(&self, id: NodeId) -> impl Iterator<Item = Edge> + '_ {
        let (t, l) = self.forward.neighbors(id as usize);
        let v2 = self.node_version < 3;
        t.iter()
            .zip(l.iter())
            .enumerate()
            .map(move |(i, (&to, &label))| Edge {
                parallel: parallel_index(t, i),
                from: id,
                to,
                label,
                v2,
            })
    }

    #[inline]
    pub fn incoming(&self, id: NodeId) -> impl Iterator<Item = Edge> + '_ {
        let (t, l) = self.backward.neighbors(id as usize);
        let v2 = self.node_version < 3;
        t.iter()
            .zip(l.iter())
            .enumerate()
            .map(move |(i, (&from, &label))| Edge {
                parallel: parallel_index(t, i),
                from,
                to: id,
                label,
                v2,
            })
    }

    #[inline]
    pub fn out_degree(&self, id: NodeId) -> usize {
        self.forward.degree(id as usize)
    }

    #[inline]
    pub fn in_degree(&self, id: NodeId) -> usize {
        self.backward.degree(id as usize)
    }

    pub fn comparison(&self, e: &Edge) -> Option<BranchComparison> {
        if e.family() != EdgeFamily::ControlFlow {
            return None;
        }
        if e.parallel != 0 {
            return self
                .extra_comparisons
                .get(&(e.from, e.to, e.parallel))
                .copied();
        }
        self.comparisons.find(e.from, e.to)
    }

    pub fn methods(&self) -> &[MethodDesc] {
        &self.metadata.methods
    }

    pub fn method_count(&self) -> usize {
        self.metadata.methods.len()
    }

    /// One hierarchy table with its index, which names for each type the row a lookup answers
    /// with (the last, for a type the table lists more than once).
    #[allow(clippy::type_complexity)]
    fn type_table(
        &self,
        supertypes: bool,
    ) -> (
        &[(StrId, Vec<StrId>)],
        &std::collections::HashMap<StrId, usize>,
    ) {
        if supertypes {
            (
                self.metadata.supertypes.as_slice(),
                &self.metadata.supertypes_index,
            )
        } else {
            (
                self.metadata.subtypes.as_slice(),
                &self.metadata.subtypes_index,
            )
        }
    }

    pub fn supertypes(&self, class: &str) -> &[StrId] {
        self.strings
            .index_of(class)
            .and_then(|i| self.metadata.supertypes_index.get(&(i as u32)))
            .map(|&i| self.metadata.supertypes[i].1.as_slice())
            .unwrap_or(&[])
    }

    pub fn subtypes(&self, class: &str) -> &[StrId] {
        self.strings
            .index_of(class)
            .and_then(|i| self.metadata.subtypes_index.get(&(i as u32)))
            .map(|&i| self.metadata.subtypes[i].1.as_slice())
            .unwrap_or(&[])
    }

    /// `memberAnnotations(className, memberName)` → list of (fqn, [(attr, value)]).
    pub fn member_annotations(
        &self,
        class: &str,
        member: &str,
    ) -> &[(StrId, Vec<(StrId, crate::node::AnyValue)>)] {
        let key = format!("{class}#{member}");
        self.strings
            .index_of(&key)
            .and_then(|i| self.metadata.member_annotation_index.get(&(i as u32)))
            .map(|&i| self.metadata.member_annotations[i].1.as_slice())
            .unwrap_or(&[])
    }

    pub fn class_origin(&self, class: &str) -> Option<&str> {
        let i = self.strings.index_of(class)? as u32;
        self.metadata
            .class_origin_index
            .get(&i)
            .map(|&s| self.str(s))
    }

    /// How many records [`Graph::fact_family`] builds for `identity` when the identity is a
    /// definition this reader derives from the metadata, `None` for any other identity. A
    /// derived family is built whole on each call; a caller that works under a budget charges
    /// this many records before asking for it. For the two hierarchy tables the number also
    /// counts the names each record lists, so a wide row is charged for its width.
    pub fn derived_fact_records(
        &self,
        identity: &crate::facts::wire::FactIdentity,
    ) -> Option<usize> {
        let id = (
            identity.namespace.as_str(),
            identity.name.as_str(),
            identity.version,
        );
        if id == crate::facts::ENUM_DECLARATION {
            Some(self.metadata.enum_index.len())
        } else if id == crate::facts::CLASS_ORIGIN {
            Some(self.metadata.class_origin_index.len())
        } else if id == crate::facts::ARTIFACT_DEPENDENCY {
            let dependencies = self.metadata.artifact_dependencies.iter();
            Some(dependencies.map(|(_, targets)| targets.len()).sum())
        } else if id == crate::facts::SYNTHETIC_IDENTITY {
            let entries = self.metadata.synthetic_identities.len();
            Some(entries / crate::metadata::SYNTHETIC_IDENTITY_ENTRY)
        } else if id == crate::facts::TYPE_SUPERTYPES || id == crate::facts::TYPE_SUBTYPES {
            // One record per type the table names, an entry that lists none included, and one
            // more unit per type its row lists: a few types with wide rows are charged for the
            // names that are copied and sorted, not for the number of records alone. Only the
            // row the lookup answers with is counted, as only that row is read.
            let (table, index) = self.type_table(id == crate::facts::TYPE_SUPERTYPES);
            Some(index.values().map(|&row| 1 + table[row].1.len()).sum())
        } else if id == crate::facts::ANALYSIS_SCOPE
            || id == crate::facts::ANALYSIS_ARTIFACT
            || id == crate::facts::METHOD_ANALYSIS_GAP
            || id == crate::facts::CLASS_ANALYSIS_GAP
            || id == crate::facts::METHOD_BODY_GAP
            || id == crate::facts::DUPLICATE_CLASS
        {
            // Evidence that does not read builds nothing here; `fact_family` reports it.
            let evidence = self
                .completeness()
                .ok()
                .flatten()
                .map(|index| &index.evidence);
            Some(match evidence {
                // The gaps of the attested domain are among the listed methods: no more than
                // these are built, and fewer when some are outside the domain.
                Some(evidence)
                    if id == crate::facts::METHOD_ANALYSIS_GAP
                        || id == crate::facts::METHOD_BODY_GAP =>
                {
                    evidence.methods.len()
                }
                Some(evidence) if id == crate::facts::ANALYSIS_ARTIFACT => evidence.artifacts.len(),
                // The listed classes are among the recorded ones: every recorded class is
                // looked at, and a record is built for each that is not ANALYZED.
                Some(evidence) if id == crate::facts::CLASS_ANALYSIS_GAP => evidence.classes.len(),
                Some(evidence) if id == crate::facts::DUPLICATE_CLASS => {
                    evidence.duplicate_classes.count
                }
                Some(_) => 1,
                None => 0,
            })
        } else {
            None
        }
    }

    /// Prepare a stored inventory on a query's first use. Method-body coverage also reads its
    /// stored statement. Cancellation leaves the cache available for a later retry.
    pub fn prepare_fact_inventory(
        &self,
        identity: &crate::facts::wire::FactIdentity,
        check: &mut dyn FnMut(FactReadStep) -> Result<(), crate::facts::FactError>,
    ) -> Result<(), crate::facts::FactError> {
        let id = (
            identity.namespace.as_str(),
            identity.name.as_str(),
            identity.version,
        );
        if id == crate::facts::METHOD_BODY_GAP || !crate::facts::DERIVED_DEFINITIONS.contains(&id) {
            self.read_fact_inventory(check)?;
        }
        Ok(())
    }

    fn read_fact_inventory(
        &self,
        check: &mut dyn FnMut(FactReadStep) -> Result<(), crate::facts::FactError>,
    ) -> Result<Option<&crate::facts::wire::FactInventory>, crate::facts::FactError> {
        let Some(bytes) = self.metadata.fact_inventory.as_deref() else {
            return Ok(None);
        };
        if self.facts.get().is_none() {
            let _initializer = loop {
                check(FactReadStep::Waiting)?;
                if let Some(guard) = self
                    .facts_initializer
                    .try_lock_for(std::time::Duration::from_millis(1))
                {
                    break guard;
                }
            };
            if self.facts.get().is_none() {
                let parsed =
                    crate::facts::parse_checked(bytes, &|id| self.node(id).is_some(), &mut || {
                        check(FactReadStep::Work)
                    });
                if matches!(parsed, Err(crate::facts::FactError::Interrupted)) {
                    return Err(crate::facts::FactError::Interrupted);
                }
                let _ = self.facts.set(parsed);
            }
        }
        self.facts
            .get()
            .expect("stored inventory was initialized")
            .as_ref()
            .map(Some)
            .map_err(Clone::clone)
    }

    /// The definition of `identity` in this snapshot, its roles and what it depends on,
    /// without building or decoding a record: what a reader needs to compare definitions
    /// across graphs and to name the key a record reference holds. `None` when the graph
    /// neither derives nor stores the definition. A stored inventory is checked on its first
    /// use here as it is by [`Graph::fact_family`].
    #[allow(clippy::type_complexity)]
    pub fn fact_definition(
        &self,
        identity: &crate::facts::wire::FactIdentity,
    ) -> Result<
        Option<(
            Vec<crate::facts::wire::FactRole>,
            Vec<crate::facts::wire::FactIdentity>,
        )>,
        crate::facts::FactError,
    > {
        if let Some(derived) = crate::facts::definition(None, identity) {
            return Ok(Some(derived));
        }
        if (
            identity.namespace.as_str(),
            identity.name.as_str(),
            identity.version,
        ) == crate::facts::METHOD_GAP_ENUMERATION
        {
            return Ok(self
                .fact_family(identity)?
                .map(|family| (family.roles.clone(), family.dependencies.clone())));
        }
        let Some(inventory) = self.read_fact_inventory(&mut |_| Ok(()))? else {
            return Ok(None);
        };
        Ok(crate::facts::definition(Some(inventory), identity))
    }

    /// Select a fact family by definition identity within this snapshot. A missing family
    /// remains absent; a declared family with no records is still present.
    pub fn fact_family(
        &self,
        identity: &crate::facts::wire::FactIdentity,
    ) -> Result<Option<std::borrow::Cow<'_, crate::facts::wire::FactFamily>>, crate::facts::FactError>
    {
        self.fact_family_checked(identity, &mut |_| Ok(()))
    }

    /// Select a family with cooperative checks during first-use validation and value conversion.
    pub fn fact_family_checked(
        &self,
        identity: &crate::facts::wire::FactIdentity,
        check: &mut dyn FnMut(FactReadStep) -> Result<(), crate::facts::FactError>,
    ) -> Result<Option<std::borrow::Cow<'_, crate::facts::wire::FactFamily>>, crate::facts::FactError>
    {
        // The definitions this reader derives from the metadata (`schema/fact-definitions.txt`),
        // each from the section every other reader of that metadata answers from.
        let id = (
            identity.namespace.as_str(),
            identity.name.as_str(),
            identity.version,
        );
        if id == crate::facts::ENUM_DECLARATION {
            return crate::facts::enum_family(
                self,
                self.metadata.enum_index.values().map(|&index| {
                    let (key, values) = &self.metadata.enum_values[index];
                    (self.str(*key), values.as_slice())
                }),
                &mut || check(FactReadStep::Work),
            )
            .map(|family| Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::CLASS_ORIGIN {
            let origins = self.metadata.class_origin_index.iter();
            let family = crate::facts::class_origin_family(
                origins.map(|(&class, &origin)| (self.str(class), self.str(origin))),
            );
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::ARTIFACT_DEPENDENCY {
            let dependencies = self.metadata.artifact_dependencies.iter();
            let family = crate::facts::artifact_dependency_family(dependencies.flat_map(
                |(from, targets)| {
                    targets
                        .iter()
                        .map(|&(to, weight)| (self.str(*from), self.str(to), weight))
                },
            ));
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::SYNTHETIC_IDENTITY {
            // Decoded here and nowhere else: the load copied the entries without reading them.
            let (entries, _) = self
                .metadata
                .synthetic_identities
                .as_chunks::<{ crate::metadata::SYNTHETIC_IDENTITY_ENTRY }>();
            let entries = entries
                .iter()
                .map(|entry| {
                    let member = u32::from_be_bytes([entry[0], entry[1], entry[2], entry[3]]);
                    ((member as usize) < self.strings.len())
                        .then(|| (self.str(member), &entry[4..]))
                        .ok_or_else(|| {
                            crate::facts::FactError::Invalid(format!(
                                "synthetic identity names string {member}, which graph.strings does not hold"
                            ))
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let family = crate::facts::synthetic_identity_family(entries.into_iter());
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::TYPE_SUPERTYPES || id == crate::facts::TYPE_SUBTYPES {
            // Each hierarchy table as the load already holds it, read here and nowhere else for
            // this: one record per entry, an entry that lists no type included, and no record for
            // a type the table does not name. Neither table is derived from the other.
            let supertypes = id == crate::facts::TYPE_SUPERTYPES;
            let roles = if supertypes {
                crate::facts::type_supertypes_roles()
            } else {
                crate::facts::type_subtypes_roles()
            };
            // Through the index: for a type the table lists twice, only the row the lookup
            // answers with is read, and an earlier row costs nothing here.
            let (table, index) = self.type_table(supertypes);
            let entries = index.values().map(|&row| {
                let (name, related) = &table[row];
                let related = related.iter().map(|&other| self.str(other)).collect();
                (self.str(*name), related)
            });
            let family = crate::facts::type_relation_family(id, roles, entries);
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::ANALYSIS_ARTIFACT {
            // The evidence the status questions already read holds these; nothing more is read.
            // A graph without the evidence does not hold the definition. Evidence whose producer
            // listed no artifact holds it with no record, under unknown coverage: that says
            // nothing of the input, and is another answer than having no evidence.
            let Some(index) = self
                .completeness()
                .map_err(crate::facts::FactError::Invalid)?
            else {
                return Ok(None);
            };
            let artifacts = index.evidence.artifacts.iter();
            let family = crate::facts::analysis_artifact_family(
                artifacts.map(|(name, role, flag)| (name.as_str(), role.as_str(), *flag)),
            );
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::ANALYSIS_SCOPE || id == crate::facts::METHOD_ANALYSIS_GAP {
            // From the completeness evidence, read on first use as `analysisStatus` reads it. A
            // graph without the evidence holds the definition and no record; evidence that is
            // bound and does not read is an error, as it is for every reader of it.
            let evidence = self
                .completeness()
                .map_err(crate::facts::FactError::Invalid)?
                .map(|index| &index.evidence);
            let family = if id == crate::facts::ANALYSIS_SCOPE {
                crate::facts::analysis_scope_family(evidence.map(|evidence| &evidence.scope))
            } else {
                let methods = evidence.into_iter().flat_map(|evidence| &evidence.methods);
                crate::facts::method_analysis_gap_family(methods.map(
                    |(identity, (status, message))| {
                        (identity.as_str(), *status, message.as_deref())
                    },
                ))
            };
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::CLASS_ANALYSIS_GAP {
            // The classes the evidence records as anything but ANALYZED, from the evidence the
            // status questions already read. A graph without the evidence does not hold the
            // definition, which is another answer than evidence that records no exception (the
            // definition with no record, under unknown coverage). Evidence that is bound and
            // does not read is an error.
            let Some(index) = self
                .completeness()
                .map_err(crate::facts::FactError::Invalid)?
            else {
                return Ok(None);
            };
            let classes = index.evidence.classes.iter();
            let family = crate::facts::class_analysis_gap_family(
                classes
                    .filter(|(_, (_, status))| *status != crate::completeness::ANALYZED)
                    .map(|(class, (_, status))| (class.as_str(), *status)),
            );
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::METHOD_BODY_GAP {
            // Held only by a graph that answers its producer's statement: without it the list of
            // method exceptions is the producer's record and bounds nothing, so the graph does not
            // hold this definition at all, which is neither "no gap" nor "unknown coverage".
            let statement = crate::facts::wire::FactIdentity {
                namespace: crate::facts::METHOD_GAP_ENUMERATION.0.into(),
                name: crate::facts::METHOD_GAP_ENUMERATION.1.into(),
                version: crate::facts::METHOD_GAP_ENUMERATION.2,
            };
            if self.fact_family_checked(&statement, check)?.is_none() {
                return Ok(None);
            }
            // A graph that answers the statement binds evidence that reads.
            let Some(index) = self
                .completeness()
                .map_err(crate::facts::FactError::Invalid)?
            else {
                return Ok(None);
            };
            // In the domain, and so in the bounded list, only when both are shown: the method
            // inventory holds the method, and the evidence records its class as analysed. A
            // listed method of an excluded, unexpanded or failed class, or one the graph does not
            // hold, is left to `method-analysis-gap` and stays outside the claim.
            let in_domain = |identity: &str| {
                crate::facts::in_method_gap_domain(
                    identity,
                    |identity| index.methods_in_graph.contains(identity),
                    |class| index.evidence.class_status(class),
                )
            };
            let gaps = index.evidence.methods.iter();
            let family = crate::facts::method_body_gap_family(
                gaps.filter(|(identity, _)| in_domain(identity))
                    .map(|(identity, (status, _))| (identity.as_str(), *status)),
            )?;
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        if id == crate::facts::DUPLICATE_CLASS {
            // The evidence is read for the status questions without keeping these; that read
            // found where they are, and only that range of the same mapped bytes is decoded
            // here. Evidence that is bound and does not read is an error; a graph without it
            // holds the definition and no record.
            let section = self
                .completeness()
                .map_err(crate::facts::FactError::Invalid)?
                .map(|index| index.evidence.duplicate_classes);
            let bound = self
                .completeness_source
                .as_ref()
                .ok()
                .and_then(Option::as_ref);
            let duplicates = match (section, bound) {
                (Some(section), Some(bound)) => bound
                    .duplicate_classes(section)
                    .map_err(crate::facts::FactError::Invalid)?,
                _ => Vec::new(),
            };
            // Each record refers to the origin this same graph recorded for its class, when it
            // recorded one that is among the record's sources: one index lookup per class.
            let family = crate::facts::duplicate_class_family(
                duplicates
                    .iter()
                    .map(|(class, sources)| (class.as_str(), sources.as_slice())),
                |class| self.class_origin(class),
            );
            return Ok(Some(std::borrow::Cow::Owned(family)));
        }
        let Some(inventory) = self.read_fact_inventory(check)? else {
            return Ok(None);
        };
        let stored = inventory
            .families
            .iter()
            .find(|family| family.identity.as_ref() == Some(identity));
        if id == crate::facts::METHOD_GAP_ENUMERATION {
            // A statement about the completeness evidence, answered only while this graph still
            // binds the evidence it names and that evidence reads. Otherwise it is withheld: the
            // graph then makes no statement, as one that never held it.
            let Some(family) = stored else {
                return Ok(None);
            };
            let evidence = self
                .completeness()
                .map_err(crate::facts::FactError::Invalid)?
                .and(
                    self.completeness_source
                        .as_ref()
                        .ok()
                        .and_then(Option::as_ref),
                )
                .map(crate::completeness::Bound::binding);
            return Ok(
                crate::facts::bound_statement(family, evidence).map(std::borrow::Cow::Borrowed)
            );
        }
        Ok(stored.map(std::borrow::Cow::Borrowed))
    }

    pub fn enum_values(
        &self,
        enum_class: &str,
        enum_name: &str,
    ) -> Option<&[crate::node::AnyValue]> {
        let key = format!("{enum_class}#{enum_name}");
        let i = self.strings.index_of(&key)? as u32;
        self.metadata
            .enum_index
            .get(&i)
            .map(|&i| self.metadata.enum_values[i].1.as_slice())
    }
}

/// Header of the `graph.declared-keys` sidecar: "GDK" and the format version.
pub const MAGIC_DECLARED_KEYS: u32 = 0x4744_4B00;
const DECLARED_KEYS_VERSION: u32 = 2;

/// The `graph.declared-keys` sidecar: what [`Graph::compute_declared_key_partitions`] computes
/// from the table and the nodes, written by the Kotlin saver in the same pass that writes the
/// nodes. Layout, big-endian: `u32 header = "GDK" | 2`, the 32-byte SHA-256 of `graph.types`
/// (the digest `forward.properties` binds, which the load verifies anyway), the 32-byte SHA-256
/// of `graph.nodedata` (the node layout `forward.properties` binds: the partitions name node
/// ids, so another graph's summary over the same table must not be accepted), `i64 fieldCount`,
/// `i64 methodCount`, then for Field, Parameter and Return in turn `u8 present` and, when 1,
/// `u32 first, i64 count` for the unbound partition and again for the bound one, then the
/// SHA-256 of every byte before it. Nothing else: a file of another length, or one that does not
/// hash, is refused, and the reader computes the partitions itself. Without it, the first
/// `keys()` over a fresh graph read and parsed every table and walked every declaration-bearing
/// node of all 64 graphs before it could answer (3.8 s on the hosted runner, Attempt301); with
/// it, the planner's questions are answered from under 200 bytes and the table is read only by
/// a query that needs a declared type's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeclaredKeySummary {
    pub field_count: usize,
    pub method_count: usize,
    pub partitions: [Option<[DeclaredKeyPartition; 2]>; 3],
}

impl DeclaredKeySummary {
    /// The summary in `bytes` when it is well-formed, hashes, and names `types_digest` and
    /// `layout_digest`; `None` otherwise.
    pub fn parse(bytes: &[u8], types_digest: &[u8; 32], layout_digest: &[u8; 32]) -> Option<Self> {
        use sha2::Digest;
        if bytes.len() < 32 {
            return None;
        }
        let (payload, trailer) = bytes.split_at(bytes.len() - 32);
        if sha2::Sha256::digest(payload).as_slice() != trailer {
            return None;
        }
        let mut c = Cursor::new(payload);
        if c.u32().ok()? != MAGIC_DECLARED_KEYS | DECLARED_KEYS_VERSION {
            return None;
        }
        if c.bytes(32).ok()? != types_digest {
            return None;
        }
        if c.bytes(32).ok()? != layout_digest {
            return None;
        }
        let count = |c: &mut Cursor<'_>| usize::try_from(c.i64().ok()?).ok();
        let field_count = count(&mut c)?;
        let method_count = count(&mut c)?;
        let mut partitions = [None; 3];
        for slot in &mut partitions {
            *slot = match c.u8().ok()? {
                0 => None,
                1 => {
                    let mut pair = [DeclaredKeyPartition::default(); 2];
                    for partition in &mut pair {
                        partition.first = c.u32().ok()?;
                        partition.count = count(&mut c)?;
                    }
                    Some(pair)
                }
                _ => return None,
            };
        }
        if c.remaining() != 0 {
            return None;
        }
        Some(Self {
            field_count,
            method_count,
            partitions,
        })
    }
}

/// Query-only declaration state: the table bound to the dictionary bytes and the
/// metadata, and the Field/Parameter/Return key-set summaries over it, each
/// [unbound, bound]. Only ascending ID lists have summaries: replacing an unsorted
/// walk by first representatives changes order.
struct DeclaredState {
    table: Option<crate::types::DeclaredTypes>,
    partitions: [Option<[DeclaredKeyPartition; 2]>; 3],
}

impl DeclaredState {
    fn read(graph: &Graph) -> Result<Self, crate::types::TypeError> {
        let src = GraphSource::open(&graph.dir)
            .map_err(|error| crate::types::TypeError(error.to_string()))?;
        let table = crate::types::DeclaredTypes::load_bound(&src, &graph.strings)?;
        // The writer's summary is the same function of the table and the nodes; a table that
        // reads at all and has the member counts the summary names keeps it rather than walking
        // every declaration-bearing node again. Other counts mean another table: recompute.
        let partitions = match (&graph.declared_keys, &table) {
            (Some(summary), Some(table))
                if summary.field_count == table.field_count()
                    && summary.method_count == table.method_count() =>
            {
                summary.partitions
            }
            _ => graph.compute_declared_key_partitions(table.as_ref()),
        };
        Ok(Self { table, partitions })
    }
}

/// Optional-summary decoder, deliberately bounded independently of file counts.
/// Declining an unsupported record keeps the normal query path authoritative.
fn decode_declared_summary_node(data: &[u8], id: NodeId, tag: u8) -> Option<Node> {
    fn method(c: &mut Cursor<'_>) -> Option<MethodDesc> {
        let declaring_class = c.u32().ok()?;
        let name = c.u32().ok()?;
        let count = usize::try_from(c.i32().ok()?).ok()?;
        // JVM descriptors have at most255 parameter slots. Higher counts need
        // no startup allocation; they simply cannot use this optional summary.
        if count > 256 || count > c.remaining().saturating_sub(4) / 4 {
            return None;
        }
        let parameter_types = (0..count)
            .map(|_| c.u32().ok())
            .collect::<Option<Vec<_>>>()?;
        let return_type = c.u32().ok()?;
        Some(MethodDesc {
            declaring_class,
            name,
            parameter_types,
            return_type,
        })
    }
    let mut c = Cursor::new(data);
    if c.u32().ok()? != id || c.u8().ok()? != tag {
        return None;
    }
    // The fields of each kind, in the record's order: generated from the schema.
    let kind = crate::schema_generated::read_kind_bounded(&mut c, tag, method)?;
    Some(Node { id, kind })
}

fn load_type_index(data: &[u8]) -> Result<(Vec<Vec<NodeId>>, Vec<TypeOrder>), GraphError> {
    if data.len() < 8 {
        return Err(GraphError::BadHeader("graph.typeindex"));
    }
    check_header(read_i32_at(data, 0), MAGIC_TYPEINDEX)
        .ok_or(GraphError::BadHeader("graph.typeindex"))?;
    let entries = read_i32_at(data, 4).max(0) as usize;
    let mut out: Vec<Vec<NodeId>> = vec![Vec::new(); TAG_COUNT];
    let mut order = vec![TypeOrder::default(); TAG_COUNT];
    for i in 0..entries {
        let p = 8 + i * 13;
        if p + 13 > data.len() {
            return Err(GraphError::BadHeader("graph.typeindex"));
        }
        let tag = data[p] as usize;
        let count = read_i32_at(data, p + 1).max(0) as usize;
        let off = read_i64_at(data, p + 5).max(0) as usize;
        if tag >= TAG_COUNT {
            // A writer that knows more kinds lists them all; an empty list is no node. Nodes of
            // a kind this reader cannot decode are not skipped: every count, scan and label
            // match would answer as if they were not in the graph.
            if count == 0 {
                continue;
            }
            return Err(GraphError::Integrity(format!(
                "graph.typeindex lists {count} nodes of tag {tag}, a kind this reader does not know; \
                 the graph was written by a newer producer"
            )));
        }
        let end = off + count * 4;
        if end > data.len() {
            return Err(GraphError::BadHeader("graph.typeindex"));
        }
        let mut ids = Vec::with_capacity(count);
        let mut previous = None;
        // A repeated header replaces the list. Keep the historical conservative
        // search flag, but prove strict order for exactly the IDs retained below.
        order[tag].non_strict = false;
        for j in 0..count {
            let id = read_i32_at(data, off + j * 4) as u32;
            if let Some(prev) = previous {
                if prev >= id {
                    order[tag].non_strict = true;
                    order[tag].inversion |= prev > id;
                }
            }
            previous = Some(id);
            ids.push(id);
        }
        out[tag] = ids;
    }
    Ok((out, order))
}

fn csr_offset(edges: u64) -> Result<u32, GraphError> {
    u32::try_from(edges).map_err(|_| GraphError::TooManyEdges(edges))
}

fn build_forward_csr(bv: &BvGraph, labels: &[u8]) -> Result<Csr, GraphError> {
    let n = bv.num_nodes();
    // The declared count is a capacity hint. A bad hint must not reserve
    // billions of targets for a tiny graph. Short label files still pad below.
    let arcs = (csr_offset(bv.num_arcs())? as usize).min(labels.len());
    let mut offsets = Vec::with_capacity(n + 1);
    let mut targets: Vec<u32> = Vec::with_capacity(arcs);
    let mut buf = Vec::new();
    offsets.push(0u32);
    for node in 0..n {
        if bv.is_empty_gamma_row(node) {
            offsets.push(offsets[node]);
            continue;
        }
        bv.successors_into_with_prefix(node, &mut buf, &offsets, &targets);
        let end = csr_offset(targets.len() as u64 + buf.len() as u64)?;
        targets.extend_from_slice(&buf);
        offsets.push(end);
    }
    check_arc_targets(&offsets, &targets, n)?;
    // One label per arc: a label file of another length belongs to another graph or was
    // cut short, and padding it would type the remaining arcs as data flow.
    // A graph without arcs keeps a one-byte label file, since an empty file cannot be mapped.
    let empty_placeholder = targets.is_empty() && labels.len() <= 1;
    if labels.len() != targets.len() && !empty_placeholder {
        return Err(GraphError::Integrity(format!(
            "graph.labels holds {} labels for {} arcs",
            labels.len(),
            targets.len()
        )));
    }
    let lab = labels[..targets.len()].to_vec();
    Ok(Csr {
        offsets,
        targets,
        labels: lab,
    })
}

/// An arc to a node the graph does not hold decodes from damaged bytes; it would index past
/// every per-node array, beginning with the transpose's offsets. Checked once over the whole
/// target array, before anything reads it: the largest target decides, which a loop over
/// plain integers finds at a fraction of an instruction per arc, where a search of every
/// node's row as it was decoded cost the load 1.3% of its instructions (Attempt328). The
/// row that holds the arc is looked for only once there is one to report.
fn check_arc_targets(offsets: &[u32], targets: &[u32], nodes: usize) -> Result<(), GraphError> {
    let largest = targets.iter().copied().max().unwrap_or(0);
    if (largest as usize) < nodes || targets.is_empty() {
        return Ok(());
    }
    let at = targets
        .iter()
        .position(|&target| target as usize >= nodes)
        .unwrap_or(0);
    let node = offsets.partition_point(|&start| start as usize <= at) - 1;
    Err(GraphError::Integrity(format!(
        "forward.graph gives node {node} an arc to node {}, past the graph's {nodes} nodes",
        targets[at]
    )))
}

fn build_backward_csr(fwd: &Csr) -> Csr {
    let n = fwd.offsets.len() - 1;
    let m = fwd.targets.len();
    let mut offsets = vec![0u32; n + 1];
    if m == 0 {
        return Csr {
            offsets,
            targets: Vec::new(),
            labels: Vec::new(),
        };
    }

    let (mut first_to, mut last_to) = (n, 0);
    for &target in &fwd.targets {
        let to = target as usize;
        offsets[to + 1] += 1;
        first_to = first_to.min(to);
        last_to = last_to.max(to);
    }
    // Initially offsets[to + 1] is the start of row `to`. Each write advances
    // it once, leaving the required end offset without a second cursor array.
    let mut total = 0;
    for count in &mut offsets[first_to + 1..=last_to + 1] {
        let degree = *count;
        *count = total;
        total += degree;
    }
    offsets[last_to + 2..].fill(total);
    let mut targets = vec![0u32; m];
    let mut labels = vec![0u8; m];
    // The forward offsets are monotone and end at the actual decoded edge
    // count. Skip empty prefix/suffix rows, preserving source and edge order.
    let first_from = fwd.offsets.partition_point(|&off| off == 0) - 1;
    let end_from = fwd.offsets.partition_point(|&off| (off as usize) < m);
    for from in first_from..end_from {
        let s = fwd.offsets[from] as usize;
        let e = fwd.offsets[from + 1] as usize;
        for k in s..e {
            let cursor = &mut offsets[fwd.targets[k] as usize + 1];
            let p = *cursor as usize;
            targets[p] = from as u32;
            labels[p] = fwd.labels[k];
            *cursor += 1;
        }
    }
    Csr {
        offsets,
        targets,
        labels,
    }
}

// Match Node::read's id/tag/value reads: do not trust the type index, add an id
// equality requirement, or use node_tag's unchecked indexing on a truncated record.
fn read_int_constant_value(data: &[u8], offset: usize) -> Option<i32> {
    let mut c = Cursor::at(data, offset);
    c.u32().ok()?;
    if c.u8().ok()? != TAG_INT_CONSTANT {
        return None;
    }
    c.i32().ok()
}

#[cfg(test)]
#[path = "int_constant_tests.rs"]
mod int_constant_tests;

#[cfg(test)]
mod stored_facts_load_tests {
    use super::Graph;
    use crate::facts::wire::FactIdentity;
    use std::path::Path;

    #[test]
    fn an_unbound_method_gap_statement_has_no_query_definition() {
        use crate::facts::wire::{FactCoverage, FactFamily, FactInventory};
        use crate::facts::{method_gap_enumeration_roles, FACT_CONTRACT_VERSION};
        use prost::Message;

        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/facts-graph");
        let mut graph = Graph::load(&path).unwrap();
        let identity = FactIdentity {
            namespace: "graphite".to_owned(),
            name: "method-gap-enumeration".to_owned(),
            version: 1,
        };
        let inventory = FactInventory {
            contract_version: FACT_CONTRACT_VERSION,
            families: vec![FactFamily {
                identity: Some(identity.clone()),
                roles: method_gap_enumeration_roles(),
                coverage: FactCoverage::Unknown as i32,
                ..Default::default()
            }],
        };
        graph.metadata.fact_inventory = Some(inventory.encode_to_vec());

        assert!(graph.fact_family(&identity).unwrap().is_none());
        assert!(graph.fact_definition(&identity).unwrap().is_none());
    }

    #[test]
    fn stored_inventory_is_checked_on_first_use() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/facts-graph");
        let graph = Graph::load(&path).unwrap();
        assert!(graph.metadata.fact_inventory.is_some());
        assert!(graph.facts.get().is_none());
        assert!(graph.node(1).is_some());
        assert!(graph.facts.get().is_none());

        let identity = FactIdentity {
            namespace: "acme.http".to_owned(),
            name: "request".to_owned(),
            version: 1,
        };
        let mut checks = 0;
        let aborted = graph.prepare_fact_inventory(&identity, &mut |_| {
            checks += 1;
            if checks == 5 {
                Err(crate::facts::FactError::Interrupted)
            } else {
                Ok(())
            }
        });
        assert!(matches!(aborted, Err(crate::facts::FactError::Interrupted)));
        assert!(graph.facts.get().is_none());
        assert!(graph.fact_family(&identity).unwrap().is_some());
        assert!(graph.facts.get().unwrap().is_ok());

        let mut damaged = Graph::load(&path).unwrap();
        damaged.metadata.fact_inventory = Some(vec![0xff]);
        assert!(damaged.node(1).is_some());
        assert!(damaged.facts.get().is_none());
        assert!(damaged.fact_family(&identity).is_err());
    }
}

#[cfg(test)]
mod declared_key_tests {
    use super::*;
    use crate::node::{NodeKind, TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE};

    fn fixture() -> Option<Graph> {
        let path = std::env::var_os("GRAPHITE_TYPES_FIXTURE")?;
        Some(Graph::load(Path::new(&path)).unwrap())
    }

    fn partitions(graph: &Graph) -> [Option<[DeclaredKeyPartition; 2]>; 3] {
        [TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE]
            .map(|tag| graph.declared_key_partitions(tag).copied())
    }

    #[test]
    fn declared_state_is_read_on_first_use_and_matches_a_fresh_load() {
        let Some(graph) = fixture() else {
            return;
        };
        assert!(
            graph.declared.get().is_none(),
            "load reads no declared types"
        );
        assert!(graph.declared_types().is_some());
        assert!(graph.declared_types_error().is_none());
        let fresh = fixture().unwrap();
        assert_eq!(partitions(&fresh), partitions(&graph));
        assert!(partitions(&graph).iter().all(Option::is_some));
    }

    #[test]
    fn dual_java_wire_versions_directory_and_packed_summaries_match_all_bindings() {
        let fixtures = [
            std::env::var_os("GRAPHITE_TYPES_V1_FIXTURE"),
            std::env::var_os("GRAPHITE_TYPES_V2_FIXTURE")
                .or_else(|| std::env::var_os("GRAPHITE_TYPES_FIXTURE")),
        ];
        let [Some(v1), Some(v2)] = fixtures else {
            assert!(
                std::env::var_os("GRAPHITE_REQUIRE_DUAL_TYPES_FIXTURES").is_none(),
                "strict interoperability requires GRAPHITE_TYPES_V1_FIXTURE and GRAPHITE_TYPES_FIXTURE"
            );
            eprintln!(
                "dual_java_wire_versions_directory_and_packed_summaries_match_all_bindings: both Java fixture variables are required; skipped"
            );
            return;
        };
        let root =
            std::env::temp_dir().join(format!("graphite-summary-dual-wire-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut graphs = Vec::new();
        for (version, path) in [(1u8, PathBuf::from(v1)), (2u8, PathBuf::from(v2))] {
            let mut header = [0; 4];
            std::io::Read::read_exact(
                &mut std::fs::File::open(path.join("graph.types")).unwrap(),
                &mut header,
            )
            .unwrap();
            assert_eq!(header, [0x47, 0x54, 0x59, version], "fixture wire version");
            let packed = root.join(format!("v{version}.graphite"));
            crate::container::pack(&path, &packed).unwrap();
            graphs.push(Graph::load(&path).unwrap());
            graphs.push(Graph::load(&packed).unwrap());
        }
        for phase in 0..3 {
            for graph in &mut graphs {
                match phase {
                    0 => assert!(graph.declared_types().is_some()),
                    1 => graph.update_declared_types(|table| {
                        let table = table.as_mut().unwrap();
                        let fields = table.fields.len();
                        let methods = table.methods.len();
                        table.fields.retain(|key, _| key.1.as_ref() != "first");
                        table.methods.retain(|key, _| key.1.as_ref() != "echo");
                        assert!(table.fields.len() < fields && table.methods.len() < methods);
                        assert!(!table.fields.is_empty() && !table.methods.is_empty());
                    }),
                    _ => graph.update_declared_types(|table| *table = None),
                }
                let expected = partitions(graph);
                // Validate every representative/count against independent query
                // node decoding and binding, including partial external members.
                for tag in 0..TAG_COUNT as u8 {
                    let Some(partitions) = graph.declared_key_partitions(tag) else {
                        assert!(
                            ![TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE].contains(&tag)
                                || phase == 2
                        );
                        continue;
                    };
                    let mut actual = [DeclaredKeyPartition::default(); 2];
                    for &id in graph.ids_by_tag(tag) {
                        let node = graph.node(id).unwrap();
                        let bound = graph
                            .declared_types()
                            .unwrap()
                            .node_type_id(&node, graph.strings())
                            .is_some();
                        let partition = &mut actual[usize::from(bound)];
                        if partition.count == 0 {
                            partition.first = id;
                        }
                        partition.count += 1;
                    }
                    assert_eq!(*partitions, actual, "phase {phase}, tag {tag}");
                }
                // All four forms also use exactly the same mutation supplier.
                graph.update_declared_types(|_| {});
                assert_eq!(partitions(graph), expected);
            }
            for graph in &graphs[1..] {
                assert_eq!(partitions(graph), partitions(&graphs[0]), "phase {phase}");
            }
        }
        drop(graphs);
        std::fs::remove_dir_all(root).unwrap();
        eprintln!(
            "dual Java GTY01/GTY02 directory+packed complete partitions, partial bindings and legacy mutation PASS"
        );
    }

    fn encode_summary(
        digest: &[u8; 32],
        layout: &[u8; 32],
        summary: &DeclaredKeySummary,
    ) -> Vec<u8> {
        let mut bytes = encode_summary_payload(digest, layout, summary);
        bytes.extend(sign_summary(&bytes));
        bytes
    }

    fn sign_summary(payload: &[u8]) -> [u8; 32] {
        use sha2::Digest;
        sha2::Sha256::digest(payload).into()
    }

    fn encode_summary_payload(
        digest: &[u8; 32],
        layout: &[u8; 32],
        summary: &DeclaredKeySummary,
    ) -> Vec<u8> {
        let mut bytes = (MAGIC_DECLARED_KEYS | DECLARED_KEYS_VERSION)
            .to_be_bytes()
            .to_vec();
        bytes.extend_from_slice(digest);
        bytes.extend_from_slice(layout);
        bytes.extend((summary.field_count as i64).to_be_bytes());
        bytes.extend((summary.method_count as i64).to_be_bytes());
        for slot in &summary.partitions {
            match slot {
                None => bytes.push(0),
                Some(pair) => {
                    bytes.push(1);
                    for partition in pair {
                        bytes.extend(partition.first.to_be_bytes());
                        bytes.extend((partition.count as i64).to_be_bytes());
                    }
                }
            }
        }
        bytes
    }

    #[test]
    fn persisted_key_summary_parses_exactly_and_refuses_every_other_shape() {
        let digest = [7u8; 32];
        let layout = [9u8; 32];
        let summary = DeclaredKeySummary {
            field_count: 3,
            method_count: 0,
            partitions: [
                Some([
                    DeclaredKeyPartition { first: 4, count: 2 },
                    DeclaredKeyPartition { first: 9, count: 1 },
                ]),
                None,
                Some([DeclaredKeyPartition::default(); 2]),
            ],
        };
        let bytes = encode_summary(&digest, &layout, &summary);
        assert_eq!(
            DeclaredKeySummary::parse(&bytes, &digest, &layout),
            Some(summary)
        );
        assert_eq!(
            DeclaredKeySummary::parse(&bytes, &[8u8; 32], &layout),
            None,
            "another table"
        );
        assert_eq!(
            DeclaredKeySummary::parse(&bytes, &digest, &[8u8; 32]),
            None,
            "another node layout: the same table over other node ids"
        );
        assert_eq!(
            DeclaredKeySummary::parse(&bytes[..bytes.len() - 1], &digest, &layout),
            None,
            "cut short"
        );
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(
            DeclaredKeySummary::parse(&trailing, &digest, &layout),
            None,
            "trailing bytes"
        );
        let mut flipped = bytes.clone();
        flipped[4 + 64 + 16 + 1] ^= 1;
        assert_eq!(
            DeclaredKeySummary::parse(&flipped, &digest, &layout),
            None,
            "a parsable bit flip no longer hashes"
        );
        // Every other refusal is of a signed payload, so the shape itself is what is refused.
        let resign = |mut payload: Vec<u8>| {
            let trailer = sign_summary(&payload);
            payload.extend(trailer);
            payload
        };
        let mut other_version = encode_summary_payload(&digest, &layout, &summary);
        other_version[3] = 3;
        assert_eq!(
            DeclaredKeySummary::parse(&resign(other_version), &digest, &layout),
            None,
            "unknown version"
        );
        let mut older_version = encode_summary_payload(&digest, &layout, &summary);
        older_version[3] = 1;
        assert_eq!(
            DeclaredKeySummary::parse(&resign(older_version), &digest, &layout),
            None,
            "the unbound version 1 layout is not read"
        );
        let mut flag = encode_summary_payload(&digest, &layout, &summary);
        flag[4 + 64 + 16] = 2;
        assert_eq!(
            DeclaredKeySummary::parse(&resign(flag), &digest, &layout),
            None,
            "presence flag must be 0 or 1"
        );
        let mut negative = encode_summary_payload(&digest, &layout, &summary);
        negative[4 + 64] = 0xff;
        assert_eq!(
            DeclaredKeySummary::parse(&resign(negative), &digest, &layout),
            None,
            "negative count"
        );
        assert_eq!(DeclaredKeySummary::parse(&[], &digest, &layout), None);
        assert_eq!(
            DeclaredKeySummary::parse(&sign_summary(&[]), &digest, &layout),
            None,
            "a trailer alone"
        );
    }

    #[test]
    fn persisted_key_summary_answers_before_the_table_is_read_and_agrees_with_it() {
        let Some(graph) = fixture() else {
            return;
        };
        if !graph.has_persisted_declared_keys() {
            assert!(
                std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none(),
                "the fixture writer persists graph.declared-keys"
            );
            eprintln!(
                "persisted_key_summary_answers_before_the_table_is_read_and_agrees_with_it: fixture without a summary; skipped"
            );
            return;
        }
        let before = partitions(&graph);
        let members: Vec<bool> = [TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE]
            .iter()
            .map(|&tag| graph.declared_members_present(tag))
            .collect();
        assert!(
            graph.declared.get().is_none(),
            "the summary answers without reading the table"
        );
        assert!(before.iter().all(Option::is_some));
        assert_eq!(members, vec![true, true, true]);
        assert!(!graph.declared_members_present(crate::node::TAG_CALL_SITE_NODE));
        let computed = graph.recomputed_declared_key_partitions();
        assert!(graph.declared_types().is_some());
        assert_eq!(
            before, computed,
            "the writer's summary is the reader's computation"
        );
        assert_eq!(
            partitions(&graph),
            computed,
            "the read state keeps the same partitions"
        );
        // A sidecar that names another table is read as absent, and the table answers instead.
        let root =
            std::env::temp_dir().join(format!("graphite-declared-keys-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for entry in std::fs::read_dir(&graph.dir).unwrap() {
            let entry = entry.unwrap();
            // The copy rewrites sidecars to reach the reader's own binding checks: as a graph
            // written before manifests, whose seal would refuse the rewritten files first.
            if entry.file_type().unwrap().is_file() && entry.file_name() != "graph.manifest" {
                std::fs::copy(entry.path(), root.join(entry.file_name())).unwrap();
            }
        }
        let sidecar = root.join("graph.declared-keys");
        let original = std::fs::read(&sidecar).unwrap();
        let payload = &original[..original.len() - 32];
        assert_eq!(
            sign_summary(payload).as_slice(),
            &original[original.len() - 32..],
            "the writer signs the summary"
        );
        let mut bytes = original.clone();
        bytes[4] ^= 1;
        std::fs::write(&sidecar, &bytes).unwrap();
        let stale = Graph::load(&root).unwrap();
        assert!(!stale.has_persisted_declared_keys());
        assert_eq!(partitions(&stale), computed);
        assert!(
            stale.declared.get().is_some(),
            "without a summary the table is read"
        );
        drop(stale);
        // A sidecar of another node layout, re-signed so only the binding differs, is not read.
        let mut other_layout = payload.to_vec();
        other_layout[4 + 32] ^= 1;
        let trailer = sign_summary(&other_layout);
        other_layout.extend(trailer);
        std::fs::write(&sidecar, &other_layout).unwrap();
        let foreign = Graph::load(&root).unwrap();
        assert!(!foreign.has_persisted_declared_keys());
        assert_eq!(partitions(&foreign), computed);
        drop(foreign);
        // A signed and bound summary whose Field partitions do not add up to the Field nodes is
        // refused at load, and the partitions are computed instead.
        let mut miscounted = payload.to_vec();
        assert_eq!(
            miscounted[4 + 64 + 16],
            1,
            "the fixture summarizes Field nodes"
        );
        let count_at = 4 + 64 + 16 + 1 + 4;
        let count = i64::from_be_bytes(miscounted[count_at..count_at + 8].try_into().unwrap());
        miscounted[count_at..count_at + 8].copy_from_slice(&(count + 1).to_be_bytes());
        let trailer = sign_summary(&miscounted);
        miscounted.extend(trailer);
        std::fs::write(&sidecar, &miscounted).unwrap();
        let miscounted = Graph::load(&root).unwrap();
        assert!(!miscounted.has_persisted_declared_keys());
        assert_eq!(partitions(&miscounted), computed);
        drop(miscounted);
        // A first id no Field node has is refused the same way.
        let mut misplaced = payload.to_vec();
        let first_at = 4 + 64 + 16 + 1;
        misplaced[first_at..first_at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        let trailer = sign_summary(&misplaced);
        misplaced.extend(trailer);
        std::fs::write(&sidecar, &misplaced).unwrap();
        let misplaced = Graph::load(&root).unwrap();
        assert!(!misplaced.has_persisted_declared_keys());
        assert_eq!(partitions(&misplaced), computed);
        drop(misplaced);
        // Without the node layout binding in forward.properties no summary is accepted at all.
        std::fs::write(&sidecar, &original).unwrap();
        let properties = std::fs::read_to_string(root.join("forward.properties")).unwrap();
        let without: String = properties
            .lines()
            .filter(|line| !line.starts_with("graphite.nodeLayout.sha256="))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_ne!(
            without, properties,
            "the save records the node layout binding"
        );
        std::fs::write(root.join("forward.properties"), without).unwrap();
        let unbound = Graph::load(&root).unwrap();
        assert!(!unbound.has_persisted_declared_keys());
        assert_eq!(partitions(&unbound), computed);
        drop(unbound);
        std::fs::write(root.join("forward.properties"), properties).unwrap();
        assert!(Graph::load(&root).unwrap().has_persisted_declared_keys());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn summary_decoder_bounds_counts_and_never_decodes_other_tags() {
        let record = |count: i32, parameters: &[u32]| {
            let mut bytes = 7u32.to_be_bytes().to_vec();
            bytes.push(TAG_RETURN_NODE);
            for value in [1u32, 2u32] {
                bytes.extend(value.to_be_bytes());
            }
            bytes.extend(count.to_be_bytes());
            for value in parameters {
                bytes.extend(value.to_be_bytes());
            }
            bytes.extend(4u32.to_be_bytes());
            bytes.push(0);
            bytes
        };
        let valid = record(1, &[3]);
        assert_eq!(
            decode_declared_summary_node(&valid, 7, TAG_RETURN_NODE),
            Some(Node {
                id: 7,
                kind: NodeKind::Return {
                    method: MethodDesc {
                        declaring_class: 1,
                        name: 2,
                        parameter_types: vec![3],
                        return_type: 4,
                    },
                    actual_type: None
                },
            })
        );
        for count in [-1, 257, i32::MAX] {
            assert!(
                decode_declared_summary_node(&record(count, &[]), 7, TAG_RETURN_NODE).is_none()
            );
        }
        for end in 0..valid.len() {
            assert!(decode_declared_summary_node(&valid[..end], 7, TAG_RETURN_NODE).is_none());
        }
        assert!(decode_declared_summary_node(&valid, 8, TAG_RETURN_NODE).is_none());
        let mut wrong_tag = valid;
        wrong_tag[4] = crate::node::TAG_ANNOTATION_NODE;
        assert!(decode_declared_summary_node(&wrong_tag, 7, TAG_RETURN_NODE).is_none());
        assert!(
            decode_declared_summary_node(&wrong_tag, 7, crate::node::TAG_ANNOTATION_NODE).is_none()
        );
    }

    #[test]
    fn declaration_summary_declines_invalid_offsets_without_changing_query_decoder() {
        let Some(mut graph) = fixture() else {
            return;
        };
        let id = graph.ids_by_tag(TAG_FIELD_NODE)[0];
        let slot = 8 + id as usize * 8;
        let original = graph.node_offsets.to_vec();
        for offset in [0, -1, i64::MIN, i64::MAX] {
            let mut offsets = original.clone();
            offsets[slot..slot + 8].copy_from_slice(&offset.to_be_bytes());
            graph.node_offsets = Bytes::owned(offsets);
            graph.rebuild_declared_key_partitions();
            assert!(graph.declared_key_partitions(TAG_FIELD_NODE).is_none());
        }
        graph.node_offsets = Bytes::owned(original[..slot + 7].to_vec());
        graph.rebuild_declared_key_partitions();
        assert!(graph.declared_key_partitions(TAG_FIELD_NODE).is_none());
    }

    #[test]
    fn declaration_key_summary_tracks_exact_binding_updates_and_first_nodes() {
        let Some(mut graph) = fixture() else {
            return;
        };
        let field = graph.ids_by_tag(TAG_FIELD_NODE).iter().copied().find(|id| {
            matches!(graph.node(*id).unwrap().kind, NodeKind::Field { name, .. } if graph.str(name) == "first")
        }).unwrap();
        let before = *graph.declared_key_partitions(TAG_FIELD_NODE).unwrap();
        assert!(before[1].count > 1);
        let parameters = *graph.declared_key_partitions(TAG_PARAMETER_NODE).unwrap();
        let returns = *graph.declared_key_partitions(TAG_RETURN_NODE).unwrap();
        graph.update_declared_types(|table| {
            let table = table.as_mut().unwrap();
            table
                .fields
                .retain(|(_, name, _), _| name.as_ref() != "first");
            table
                .methods
                .retain(|(_, name, _), _| name.as_ref() != "echo");
        });
        let after = graph.declared_key_partitions(TAG_FIELD_NODE).unwrap();
        assert_eq!(after[1].count, before[1].count - 1);
        assert_eq!(after[0].count, before[0].count + 1);
        assert_eq!(
            after[0].first,
            if before[0].count == 0 {
                field
            } else {
                before[0].first.min(field)
            }
        );
        assert_eq!(
            graph.declared_key_partitions(TAG_PARAMETER_NODE).unwrap()[1].count,
            parameters[1].count - 1
        );
        assert_eq!(
            graph.declared_key_partitions(TAG_RETURN_NODE).unwrap()[1].count,
            returns[1].count - 1
        );
        for tag in [TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE] {
            let summary = graph.declared_key_partitions(tag).unwrap();
            assert_eq!(
                summary.iter().map(|p| p.count).sum::<usize>(),
                graph.count_by_tag(tag)
            );
            for (bound, partition) in summary.iter().enumerate().filter(|(_, p)| p.count > 0) {
                let node = graph.node(partition.first).unwrap();
                assert_eq!(
                    graph
                        .declared_types()
                        .unwrap()
                        .node_type_id(&node, &graph.strings)
                        .is_some(),
                    bound == 1
                );
            }
        }
        graph.update_declared_types(|table| *table = None);
        assert!(graph.declared_types().is_none());
        assert!(graph.declared_key_partitions(TAG_FIELD_NODE).is_none());
    }

    #[test]
    fn declaration_key_summary_declines_unsorted_lists_and_unwound_updates() {
        let Some(mut graph) = fixture() else {
            return;
        };
        assert!(graph.type_index[TAG_FIELD_NODE as usize].len() > 1);
        graph.type_index[TAG_FIELD_NODE as usize].reverse();
        graph.rebuild_declared_key_partitions();
        assert!(graph.declared_key_partitions(TAG_FIELD_NODE).is_none());
        assert!(graph.declared_key_partitions(TAG_PARAMETER_NODE).is_some());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            graph.update_declared_types(|table| {
                table.as_mut().unwrap().fields.clear();
                panic!("updater did not complete");
            });
        }));
        assert!(result.is_err());
        assert!(graph.declared_types().unwrap().field_count() == 0);
        for tag in [TAG_FIELD_NODE, TAG_PARAMETER_NODE, TAG_RETURN_NODE] {
            assert!(graph.declared_key_partitions(tag).is_none());
        }
    }
}

#[cfg(test)]
#[path = "csr_prefix_tests.rs"]
mod csr_prefix_tests;

#[cfg(test)]
#[path = "call_site_scalar_tests.rs"]
mod call_site_scalar_tests;

#[cfg(test)]
mod call_site_validity_tests {
    use super::*;

    fn fixture() -> Option<Graph> {
        let path = std::env::var_os("GRAPHITE_INDEX_FIXTURE")?;
        Some(Graph::load(Path::new(&path)).unwrap())
    }

    #[test]
    fn complete_validity_is_cached_per_graph_and_cancelled_attempts_retry() {
        let Some(graph) = fixture() else { return };
        let count = graph.ids_by_tag(TAG_CALL_SITE_NODE).len();
        assert!(count > 0);
        let mut checks = 0;
        let result = graph.call_site_scalar_records_valid(|| {
            checks += 1;
            if checks == 2 {
                Err("cancelled during first record")
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err("cancelled during first record"));
        assert!(graph.call_site_scalar_validity.get().is_none());
        checks = 0;
        assert_eq!(
            graph.call_site_scalar_records_valid(|| {
                checks += 1;
                Ok::<(), ()>(())
            }),
            Ok(true)
        );
        assert_eq!(checks, count + 2);
        checks = 0;
        assert_eq!(
            graph.call_site_scalar_records_valid(|| {
                checks += 1;
                Ok::<(), ()>(())
            }),
            Ok(true)
        );
        assert_eq!(checks, 1, "warm proof does not reread records");
        let Some(reloaded) = fixture() else { return };
        assert!(reloaded.call_site_scalar_validity.get().is_none());
    }

    #[test]
    fn invalid_ids_phantoms_and_truncated_records_decline_without_panicking() {
        for kind in 0..3 {
            let Some(mut graph) = fixture() else { return };
            let id = graph.ids_by_tag(TAG_CALL_SITE_NODE)[0];
            let offset = graph.node_offset(id).unwrap();
            let mut bytes = graph.nodedata.to_vec();
            match kind {
                0 => bytes[offset + 5..offset + 9].copy_from_slice(&u32::MAX.to_be_bytes()),
                1 => graph.type_index[TAG_CALL_SITE_NODE as usize].push(u32::MAX),
                _ => bytes.truncate(offset + 6),
            }
            graph.nodedata = Bytes::owned(bytes).into();
            if kind == 0 {
                let mut checks = 0;
                assert_eq!(
                    graph.call_site_scalar_records_valid(|| {
                        checks += 1;
                        if checks == 3 {
                            Err("cancel before publishing false")
                        } else {
                            Ok(())
                        }
                    }),
                    Err("cancel before publishing false")
                );
                assert!(graph.call_site_scalar_validity.get().is_none());
            }
            assert_eq!(
                graph.call_site_scalar_records_valid(|| Ok::<(), ()>(())),
                Ok(false)
            );
            assert_eq!(graph.call_site_scalar_validity.get(), Some(&false));
            let mut checks = 0;
            assert_eq!(
                graph.call_site_scalar_records_valid(|| {
                    checks += 1;
                    Ok::<(), ()>(())
                }),
                Ok(false)
            );
            assert_eq!(checks, 1);
        }
    }
}

#[cfg(test)]
#[path = "ordered_callsite_tests.rs"]
mod ordered_callsite_tests;
