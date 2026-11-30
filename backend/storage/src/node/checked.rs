//! Explicit checked access to historical records. This does not change ordinary lazy loading.
use super::{frame::FrameReferences, Node, NodeDecodeError, NodeId};
use crate::facts::{FactControl, FactError};
use crate::Graph;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const _: () = assert!(super::TAG_COUNT <= 31);
const ALL_NODE_DOMAINS: u32 = 1 << 31;
const KNOWN_NODE_DOMAINS: u32 = (1 << super::TAG_COUNT) - 1;

/// Absence is `Ok(None)`; unsupported formats, invalid content and caller control
/// failures are separate outcomes. The original control error is never erased.
#[derive(Debug, thiserror::Error)]
pub enum NodeReadError<E> {
    #[error("node validation interrupted: {0}")]
    Control(E),
    #[error("unsupported node {node:?}: {reason}")]
    Unsupported {
        node: Option<NodeId>,
        reason: String,
    },
    #[error("invalid node {node:?}: {reason}")]
    Invalid {
        node: Option<NodeId>,
        reason: String,
    },
}

pub(crate) struct PhysicalFrames {
    starts: Vec<usize>,
    ids: Vec<NodeId>,
    tags: Vec<u8>,
    framed: Vec<AtomicU64>,
    semantic: Vec<AtomicU64>,
    canonical: AtomicU32,
}

struct Control<'a, F, E> {
    check: RefCell<&'a mut F>,
    error: RefCell<Option<E>>,
}
impl<F: FnMut() -> Result<(), E>, E> FactControl for Control<'_, F, E> {
    fn checkpoint(&self, _: u64, _: u64) -> Result<(), FactError> {
        if self.error.borrow().is_some() {
            return Err(FactError::Interrupted);
        }
        match (self.check.borrow_mut())() {
            Ok(()) => Ok(()),
            Err(error) => {
                *self.error.borrow_mut() = Some(error);
                Err(FactError::Interrupted)
            }
        }
    }
}

fn invalid<E>(node: Option<NodeId>, reason: impl Into<String>) -> NodeReadError<E> {
    NodeReadError::Invalid {
        node,
        reason: reason.into(),
    }
}

impl PhysicalFrames {
    pub(crate) fn build<E>(
        graph: &Graph,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Self, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        if let Some(frames) = Self::from_index(graph, check)? {
            match frames.check_offsets(graph, check) {
                Ok(()) => {
                    check().map_err(NodeReadError::Control)?;
                    return Ok(frames);
                }
                Err(NodeReadError::Control(error)) => return Err(NodeReadError::Control(error)),
                Err(NodeReadError::Invalid { .. } | NodeReadError::Unsupported { .. }) => {}
            }
            // An obsolete reconstructible index must not replace the underlying records.
        }
        let mut frames = Self {
            starts: Vec::new(),
            ids: Vec::new(),
            tags: Vec::new(),
            framed: Vec::new(),
            semantic: Vec::new(),
            canonical: AtomicU32::new(0),
        };
        let mut pos = 8;
        while pos < graph.nodedata().len() {
            check().map_err(NodeReadError::Control)?;
            let remaining = &graph.nodedata()[pos..];
            let control = Control {
                check: RefCell::new(&mut *check),
                error: RefCell::new(None),
            };
            let result = Node::legacy_frame_prefix_len(remaining, graph.node_version(), &control);
            if let Some(error) = control.error.into_inner() {
                return Err(NodeReadError::Control(error));
            }
            let length = result.map_err(|e| decode_error(None, e))?;
            frames.starts.push(pos);
            frames
                .ids
                .push(u32::from_be_bytes(remaining[..4].try_into().unwrap()));
            frames.tags.push(remaining[4]);
            pos += length;
        }
        if frames.starts.len() != graph.node_count() {
            return Err(invalid(
                None,
                "physical node occurrence count disagrees with header",
            ));
        }
        frames.check_offsets(graph, check)?;
        frames.semantic = (0..frames.starts.len().div_ceil(64))
            .map(|_| AtomicU64::new(0))
            .collect();
        frames.framed = (0..frames.starts.len().div_ceil(64))
            .map(|_| AtomicU64::new(0))
            .collect();
        check().map_err(NodeReadError::Control)?;
        Ok(frames)
    }

    fn from_index<E>(
        graph: &Graph,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<Self>, NodeReadError<E>> {
        let Some(bytes) = graph.source().bytes("graph.nodeindex").ok().flatten() else {
            return Ok(None);
        };
        let Some(header) = bytes.get(..8) else {
            return Ok(None);
        };
        let magic = i32::from_be_bytes(header[..4].try_into().unwrap());
        if crate::io::check_header(magic, crate::io::MAGIC_NODEINDEX).is_none() {
            return Ok(None);
        }
        let Ok(count) = usize::try_from(i32::from_be_bytes(header[4..].try_into().unwrap())) else {
            return Ok(None);
        };
        if count != graph.node_count()
            || count.checked_mul(13).and_then(|n| n.checked_add(8)) != Some(bytes.len())
        {
            return Ok(None);
        }
        let mut frames = Self {
            starts: Vec::with_capacity(count),
            ids: Vec::with_capacity(count),
            tags: Vec::with_capacity(count),
            framed: (0..count.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
            semantic: (0..count.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
            canonical: AtomicU32::new(0),
        };
        let mut ordered = true;
        for (i, entry) in bytes[8..].as_chunks::<13>().0.iter().enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            let Ok(pos) = usize::try_from(u64::from_be_bytes(entry[5..].try_into().unwrap()))
            else {
                return Ok(None);
            };
            if pos < 8 || graph.nodedata().len().saturating_sub(pos) < 5 {
                return Ok(None);
            }
            ordered &= frames.starts.last().is_none_or(|last| *last < pos);
            if graph.nodedata()[pos + 4] != entry[4] {
                return Ok(None);
            }
            frames.starts.push(pos);
            frames
                .ids
                .push(u32::from_be_bytes(entry[..4].try_into().unwrap()));
            frames.tags.push(entry[4]);
        }
        if !ordered {
            frames.sort_occurrences(check)?;
        }
        for (i, &pos) in frames.starts.iter().enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            if (i == 0 && pos != 8) || (i > 0 && frames.starts[i - 1] > pos.saturating_sub(5)) {
                return Ok(None);
            }
        }
        if count == 0 && graph.nodedata().len() != 8 {
            return Ok(None);
        }
        check().map_err(NodeReadError::Control)?;
        Ok(Some(frames))
    }

    // The common writer order needs no sorting or auxiliary allocation. Imported
    // occurrence metadata may be reordered; IDs remain authoritative after sorting.
    fn sort_occurrences<E>(
        &mut self,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), NodeReadError<E>> {
        let mut entries = Vec::with_capacity(self.starts.len());
        for i in 0..self.starts.len() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            entries.push((self.starts[i], self.ids[i], self.tags[i]));
        }
        for chunk in entries.chunks_mut(1024) {
            check().map_err(NodeReadError::Control)?;
            chunk.sort_unstable_by_key(|entry| entry.0);
        }
        let mut scratch = Vec::with_capacity(entries.len());
        let mut width = 1024usize;
        while width < entries.len() {
            scratch.clear();
            for start in (0..entries.len()).step_by(width.saturating_mul(2)) {
                let mid = start.saturating_add(width).min(entries.len());
                let end = mid.saturating_add(width).min(entries.len());
                let (mut left, mut right) = (start, mid);
                while left < mid || right < end {
                    if scratch.len() % 1024 == 0 {
                        check().map_err(NodeReadError::Control)?;
                    }
                    if right == end || (left < mid && entries[left].0 <= entries[right].0) {
                        scratch.push(entries[left]);
                        left += 1;
                    } else {
                        scratch.push(entries[right]);
                        right += 1;
                    }
                }
            }
            std::mem::swap(&mut entries, &mut scratch);
            width = width.saturating_mul(2);
        }
        for (i, (pos, id, tag)) in entries.into_iter().enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            self.starts[i] = pos;
            self.ids[i] = id;
            self.tags[i] = tag;
        }
        check().map_err(NodeReadError::Control)?;
        Ok(())
    }

    fn check_offsets<E>(
        &self,
        graph: &Graph,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), NodeReadError<E>> {
        let mut latest = std::collections::HashMap::new();
        for (i, (&id, &pos)) in self.ids.iter().zip(&self.starts).enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            latest.insert(id, pos);
        }
        let offsets = graph
            .offset_scan_bytes()
            .map_err(|error| invalid(None, format!("offset scan: {error}")))?;
        for (id, raw) in offsets[8..].as_chunks::<8>().0.iter().enumerate() {
            if id % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            let stored = u64::from_be_bytes(*raw);
            if stored == 0 {
                continue;
            }
            let pos = usize::try_from(stored - 1)
                .map_err(|_| invalid(Some(id as u32), "offset overflow"))?;
            if self.starts.binary_search(&pos).is_err()
                || latest
                    .get(&(id as u32))
                    .is_some_and(|latest| *latest != pos)
            {
                return Err(invalid(
                    Some(id as u32),
                    "lookup offset does not identify its final occurrence or an alias frame",
                ));
            }
        }
        Ok(())
    }

    /// Positive inventory-only proof for the requested physical kinds. Header IDs
    /// are advisory; the occurrence index and current lookup remain authoritative.
    pub(crate) fn canonical_inventory<E>(
        &self,
        graph: &Graph,
        tags: Option<&[u8]>,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<bool, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        let requested = match tags {
            None => ALL_NODE_DOMAINS | KNOWN_NODE_DOMAINS,
            Some(tags) => {
                if tags.iter().any(|&tag| usize::from(tag) >= super::TAG_COUNT) {
                    return Ok(false);
                }
                tags.iter().fold(0u32, |mask, &tag| mask | (1 << tag))
            }
        };
        if self.canonical.load(Ordering::Acquire) & requested == requested {
            check().map_err(NodeReadError::Control)?;
            return Ok(true);
        }
        let mut cursors = [0usize; super::TAG_COUNT];
        for (ordinal, (&id, &tag)) in self.ids.iter().zip(&self.tags).enumerate() {
            if ordinal % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            if tags.is_some_and(|tags| !tags.contains(&tag)) {
                continue;
            }
            if usize::from(tag) >= super::TAG_COUNT {
                return Ok(false);
            }
            check().map_err(NodeReadError::Control)?;
            let offset = (id as usize)
                .checked_mul(8)
                .and_then(|at| graph.checked_offsets().get(at..))
                .and_then(|tail| tail.get(..8))
                .map(|raw| u64::from_be_bytes(raw.try_into().unwrap()));
            if offset != Some(self.starts[ordinal] as u64 + 1) {
                return Ok(false);
            }
            let cursor = &mut cursors[usize::from(tag)];
            if graph.ids_by_tag(tag).get(*cursor) != Some(&id) {
                return Ok(false);
            }
            *cursor += 1;
        }
        for (tag, &count) in cursors.iter().enumerate() {
            if tags.is_none_or(|tags| tags.contains(&(tag as u8)))
                && count != graph.ids_by_tag(tag as u8).len()
            {
                return Ok(false);
            }
        }
        check().map_err(NodeReadError::Control)?;
        self.canonical.fetch_or(requested, Ordering::Release);
        Ok(true)
    }

    fn framing_proven(&self, ordinal: usize) -> bool {
        self.framed[ordinal / 64].load(Ordering::Acquire) & (1u64 << (ordinal % 64)) != 0
    }

    fn publish_framing(&self, ordinal: usize) {
        self.framed[ordinal / 64].fetch_or(1u64 << (ordinal % 64), Ordering::Release);
    }

    fn frame<'a>(&self, graph: &'a Graph, id: NodeId) -> Result<Option<&'a [u8]>, NodeDecodeError> {
        Ok(self.frame_with_ordinal(graph, id)?.map(|(_, frame)| frame))
    }

    fn frame_with_ordinal<'a>(
        &self,
        graph: &'a Graph,
        id: NodeId,
    ) -> Result<Option<(usize, &'a [u8])>, NodeDecodeError> {
        let Some(raw) = (id as usize)
            .checked_mul(8)
            .and_then(|offset| graph.checked_offsets().get(offset..))
            .and_then(|s| s.get(..8))
        else {
            return Ok(None);
        };
        let stored = u64::from_be_bytes(raw.try_into().unwrap());
        if stored == 0 {
            return Ok(None);
        }
        let pos = usize::try_from(stored - 1).map_err(|_| NodeDecodeError::InvalidFrame {
            offset: 0,
            reason: "record offset overflow",
        })?;
        let i = self
            .starts
            .binary_search(&pos)
            .map_err(|_| NodeDecodeError::InvalidFrame {
                offset: pos,
                reason: "record offset outside physical inventory",
            })?;
        let end = self
            .starts
            .get(i + 1)
            .copied()
            .unwrap_or(graph.nodedata().len());
        Ok(Some((i, &graph.nodedata()[pos..end])))
    }
}

struct References<'a> {
    graph: &'a Graph,
    frames: &'a PhysicalFrames,
    control: &'a dyn FactControl,
}
impl FrameReferences for References<'_> {
    fn string(&self, id: u32) -> Result<(), NodeDecodeError> {
        if id as usize >= self.graph.strings().len() {
            return Err(NodeDecodeError::InvalidString(id));
        }
        Ok(())
    }
    fn node(&self, id: u32) -> Result<(), NodeDecodeError> {
        self.control
            .checkpoint(1, 0)
            .map_err(|_| NodeDecodeError::Interrupted)?;
        let (ordinal, frame) = self
            .frames
            .frame_with_ordinal(self.graph, id)?
            .ok_or(NodeDecodeError::MissingReference(id))?;
        if self.frames.framing_proven(ordinal) {
            return Ok(());
        }
        // Validate the referenced record's framing, without recursively following cycles.
        Node::validate_legacy_frame(frame, self.graph.node_version(), None, self.control).map_err(
            |source| NodeDecodeError::Reference {
                id,
                source: Box::new(source),
            },
        )?;
        self.control
            .checkpoint(1, 0)
            .map_err(|_| NodeDecodeError::Interrupted)?;
        self.frames.publish_framing(ordinal);
        Ok(())
    }
}

fn decode_error<E>(id: Option<NodeId>, error: NodeDecodeError) -> NodeReadError<E> {
    fn unsupported(error: &NodeDecodeError) -> bool {
        match error {
            NodeDecodeError::UnknownTag(_) => true,
            NodeDecodeError::Reference { source, .. } => unsupported(source),
            _ => false,
        }
    }
    if unsupported(&error) {
        NodeReadError::Unsupported {
            node: id,
            reason: error.to_string(),
        }
    } else {
        invalid(id, error.to_string())
    }
}

/// Endpoint membership on an immutable graph with a complete physical and semantic node proof.
/// Callers traversing adjacency must provide bounded cancellation and work checks.
pub trait NodeEndpointLookup {
    fn contains(&self, id: NodeId) -> Result<bool, NodeReadError<std::convert::Infallible>>;
}

struct ProvenEndpoints<'a>(&'a Graph);

impl NodeEndpointLookup for ProvenEndpoints<'_> {
    fn contains(&self, id: NodeId) -> Result<bool, NodeReadError<std::convert::Infallible>> {
        Ok(self.0.lookup_endpoint_tag(id)?.is_some())
    }
}

impl Graph {
    /// Available only after all offset slots, physical frames and semantic domains validate.
    pub fn proven_node_endpoints(&self) -> Option<impl NodeEndpointLookup + '_> {
        (self.proven_node_domains() & ALL_NODE_DOMAINS != 0).then_some(ProvenEndpoints(self))
    }

    fn lookup_endpoint_tag<E>(&self, id: NodeId) -> Result<Option<u8>, NodeReadError<E>> {
        let raw = (id as usize)
            .checked_mul(8)
            .and_then(|offset| self.checked_offsets().get(offset..))
            .and_then(|tail| tail.get(..8));
        let Some(raw) = raw.filter(|raw| *raw != [0; 8]) else {
            return Ok(None);
        };
        let pos = usize::try_from(u64::from_be_bytes(raw.try_into().unwrap()) - 1)
            .map_err(|_| invalid(Some(id), "record offset overflow"))?;
        let header = self
            .nodedata()
            .get(pos..)
            .and_then(|tail| tail.get(..5))
            .filter(|_| pos >= 8)
            .ok_or_else(|| invalid(Some(id), "record offset outside nodedata"))?;
        let tag = header[4];
        if usize::from(tag) >= super::TAG_COUNT {
            return Err(NodeReadError::Unsupported {
                node: Some(id),
                reason: format!("node tag {tag}"),
            });
        }
        Ok(Some(tag))
    }

    /// Prove one legacy record without allocating a Node. False means an absent
    /// offset; malformed and unsupported records are explicit errors. A completed
    /// domain proof on this immutable graph makes this a checked, constant-size access.
    pub fn validate_node_record<E>(
        &self,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        let Some(tag) = self.lookup_endpoint_tag(id)? else {
            check().map_err(NodeReadError::Control)?;
            return Ok(false);
        };
        if self.proven_node_domains() & (1 << tag) == 0 {
            let frames = self.checked_frames(&mut check)?;
            let (ordinal, frame) = frames
                .frame_with_ordinal(self, id)
                .map_err(|e| decode_error(Some(id), e))?
                .expect("present offset belongs to checked physical inventory");
            self.validate_checked_frame(frame, ordinal, Some(id), frames, &mut check)?;
        }
        check().map_err(NodeReadError::Control)?;
        Ok(true)
    }

    /// Read one legacy node with exact framing, checked string IDs and node references.
    /// No portable element or wire-size limit applies. An absent offset is not corruption.
    pub fn checked_node<E>(
        &self,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<Node>, NodeReadError<E>> {
        if !self.validate_node_record(id, &mut check)? {
            return Ok(None);
        }
        let frames = self.checked_frames(&mut check)?;
        let frame = frames
            .frame(self, id)
            .map_err(|e| decode_error(Some(id), e))?
            .expect("validated node has a physical frame");
        let mut node =
            Node::read(frame, 0, self.node_version()).map_err(|e| decode_error(Some(id), e))?;
        if let super::NodeKind::CallSite { ordinal, .. } = &mut node.kind {
            *ordinal = self.call_site_ordinal(id);
        }
        check().map_err(NodeReadError::Control)?;
        Ok(Some(node))
    }

    /// Whether selected occurrence indexes have a completed integrity proof and
    /// contain unique IDs whose current records still have the indexed kind.
    /// False includes valid historical replacements/duplicates and unproven domains.
    pub fn type_index_layout_is_current_unique(&self, tags: Option<&[u8]>) -> bool {
        let requested = match tags {
            None => ALL_NODE_DOMAINS | KNOWN_NODE_DOMAINS,
            Some(tags) => {
                let mut mask = 0;
                for &tag in tags {
                    if usize::from(tag) >= super::TAG_COUNT {
                        return false;
                    }
                    mask |= 1 << tag;
                }
                mask
            }
        };
        // Acquire the publication made after the layout flags were stored.
        let proven = self.proven_node_domains();
        let layouts = self.proven_unique_layouts();
        proven & requested == requested
            && layouts & (requested & KNOWN_NODE_DOMAINS) == requested & KNOWN_NODE_DOMAINS
    }

    /// Validate selected physical node kinds without constructing Nodes or facts.
    /// None selects every kind; an empty set selects none. Only complete positive
    /// proofs are reused, and publication follows the final caller checkpoint.
    pub fn validate_node_records<E>(
        &self,
        tags: Option<&[u8]>,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<(), NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        let mut requested = 0;
        if let Some(tags) = tags {
            for &tag in tags {
                if usize::from(tag) >= super::TAG_COUNT {
                    return Err(NodeReadError::Unsupported {
                        node: None,
                        reason: format!("node tag {tag}"),
                    });
                }
                requested |= 1 << tag;
            }
        } else {
            requested = ALL_NODE_DOMAINS;
        }
        let missing = requested & !self.proven_node_domains();
        if missing == 0 {
            check().map_err(NodeReadError::Control)?;
            return Ok(());
        }
        let mut selected = [0u8; super::TAG_COUNT];
        let mut count = 0;
        for tag in 0..super::TAG_COUNT as u8 {
            if missing & (1 << tag) != 0 {
                selected[count] = tag;
                count += 1;
            }
        }
        let compatible = self.validate_uncached_node_records(
            if tags.is_none() {
                None
            } else {
                Some(&selected[..count])
            },
            &mut check,
        )?;
        check().map_err(NodeReadError::Control)?;
        self.publish_unique_layouts(compatible);
        self.publish_node_domains(if tags.is_none() {
            ALL_NODE_DOMAINS | KNOWN_NODE_DOMAINS
        } else {
            missing
        });
        Ok(())
    }

    fn validate_uncached_node_records<E>(
        &self,
        tags: Option<&[u8]>,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<u32, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        if let Some(tag) = tags
            .into_iter()
            .flatten()
            .find(|&&tag| usize::from(tag) >= super::TAG_COUNT)
        {
            return Err(NodeReadError::Unsupported {
                node: None,
                reason: format!("node tag {tag}"),
            });
        }
        if tags.is_some_and(<[u8]>::is_empty) {
            check().map_err(NodeReadError::Control)?;
            return Ok(0);
        }
        let frames = self.checked_frames(&mut check)?;
        if frames.canonical_inventory(self, tags, &mut check)? {
            for (ordinal, &pos) in frames.starts.iter().enumerate() {
                check().map_err(NodeReadError::Control)?;
                if tags.is_some_and(|tags| !tags.contains(&frames.tags[ordinal])) {
                    continue;
                }
                let end = frames
                    .starts
                    .get(ordinal + 1)
                    .copied()
                    .unwrap_or(self.nodedata().len());
                self.validate_checked_frame(
                    &self.nodedata()[pos..end],
                    ordinal,
                    Some(frames.ids[ordinal]),
                    frames,
                    &mut check,
                )?;
            }
            check().map_err(NodeReadError::Control)?;
            return Ok(tags.map_or(KNOWN_NODE_DOMAINS, |tags| {
                tags.iter().fold(0u32, |mask, &tag| mask | (1 << tag))
            }));
        }
        // The index lists occurrences, including duplicates and old kinds. Its
        // IDs resolve through the final lookup; neither list multiplicity nor a
        // cross-kind replacement is corruption.
        let mut remaining = std::collections::HashMap::<(u8, NodeId), usize>::new();
        for (i, (&id, &tag)) in frames.ids.iter().zip(&frames.tags).enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            if tags.is_some_and(|tags| !tags.contains(&tag)) {
                continue;
            }
            if usize::from(tag) >= super::TAG_COUNT {
                return Err(NodeReadError::Unsupported {
                    node: Some(id),
                    reason: format!("node tag {tag}"),
                });
            }
            *remaining.entry((tag, id)).or_default() += 1;
        }
        let mut targets = std::collections::HashSet::new();
        let mut compatible = 0u32;
        for tag in 0..super::TAG_COUNT as u8 {
            if tags.is_some_and(|tags| !tags.contains(&tag)) {
                continue;
            }
            let mut unique = std::collections::HashSet::new();
            let mut current_unique = true;
            for &id in self.ids_by_tag(tag) {
                check().map_err(NodeReadError::Control)?;
                let frame = frames
                    .frame(self, id)
                    .map_err(|e| decode_error(Some(id), e))?
                    .ok_or_else(|| invalid(Some(id), "type index names an absent node"))?;
                current_unique &= unique.insert(id) && frame[4] == tag;
                let pos = frame.as_ptr() as usize - self.nodedata().as_ptr() as usize;
                let direct = remaining.get_mut(&(tag, id)).filter(|count| **count > 0);
                if let Some(count) = direct {
                    *count -= 1;
                } else {
                    // Header IDs remain advisory in ordinary legacy reads. A lookup
                    // alias may name this exact occurrence, but cannot invent another.
                    let at = frames.starts.binary_search(&pos).unwrap();
                    let count = remaining
                        .get_mut(&(tag, frames.ids[at]))
                        .filter(|count| **count > 0 && frames.tags[at] == tag)
                        .ok_or_else(|| {
                            invalid(
                                Some(id),
                                "type-index occurrence missing from physical history",
                            )
                        })?;
                    *count -= 1;
                }
                targets.insert(pos);
            }
            if current_unique {
                compatible |= 1 << tag;
            }
        }
        for (i, count) in remaining.values().enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            if *count != 0 {
                return Err(invalid(None, "physical occurrence missing from type index"));
            }
        }
        // A positive actual-kind certificate also covers alias targets that do not
        // themselves add occurrences to the type index.
        let offsets = self
            .offset_scan_bytes()
            .map_err(|error| invalid(None, format!("offset scan: {error}")))?;
        for (id, raw) in offsets[8..].as_chunks::<8>().0.iter().enumerate() {
            if id % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            let stored = u64::from_be_bytes(*raw);
            if stored == 0 {
                continue;
            }
            let pos = (stored - 1) as usize; // inventory checked conversion and boundaries
            if tags.is_none_or(|tags| tags.contains(&self.nodedata()[pos + 4])) {
                targets.insert(pos);
            }
        }
        drop(offsets);
        for (i, &pos) in frames.starts.iter().enumerate() {
            check().map_err(NodeReadError::Control)?;
            if !targets.contains(&pos) {
                continue;
            }
            let end = frames
                .starts
                .get(i + 1)
                .copied()
                .unwrap_or(self.nodedata().len());
            self.validate_checked_frame(
                &self.nodedata()[pos..end],
                i,
                Some(frames.ids[i]),
                frames,
                &mut check,
            )?;
        }
        check().map_err(NodeReadError::Control)?;
        Ok(compatible)
    }

    fn validate_checked_frame<E>(
        &self,
        frame: &[u8],
        ordinal: usize,
        id: Option<u32>,
        frames: &PhysicalFrames,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), NodeReadError<E>> {
        // This proof is stronger than reference-target framing: it includes this
        // record's string IDs and one-hop reference checks. It does not certify
        // occurrence inventory, layout eligibility, or a complete kind domain.
        if frames.semantic[ordinal / 64].load(Ordering::Acquire) & (1u64 << (ordinal % 64)) != 0 {
            // Cold callers already check entry; only a reused proof needs this
            // replacement checkpoint before returning without the full walker.
            check().map_err(NodeReadError::Control)?;
            return Ok(());
        }
        let control = Control {
            check: RefCell::new(check),
            error: RefCell::new(None),
        };
        let references = References {
            graph: self,
            frames,
            control: &control,
        };
        let result =
            Node::validate_legacy_frame(frame, self.node_version(), Some(&references), &control)
                .and_then(|()| {
                    control
                        .checkpoint(1, 0)
                        .map_err(|_| NodeDecodeError::Interrupted)
                });
        if let Some(error) = control.error.into_inner() {
            return Err(NodeReadError::Control(error));
        }
        result.map_err(|e| decode_error(id, e))?;
        frames.publish_framing(ordinal);
        frames.semantic[ordinal / 64].fetch_or(1u64 << (ordinal % 64), Ordering::Release);
        Ok(())
    }
}
