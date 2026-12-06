//! Explicit checked access to historical records. This does not change ordinary lazy loading.
use super::{frame::FrameReferences, Node, NodeDecodeError, NodeId};
use crate::facts::{FactControl, FactError};
use crate::Graph;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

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

/// Selected type-list occurrences reconciled with the captured frame directory and lookup offsets.
/// This observation applies only to the graph and selected tags of the call that returned it.
/// Its fields describe membership and layout, not transferable authority to skip checks.
/// It does not certify record values or the decoding of every frame in a sidecar-supplied directory.
#[derive(Debug, PartialEq, Eq)]
pub struct OccurrenceInventory {
    /// Multiplicity in the selected type lists. Lookup-only aliases contribute no rows.
    pub occurrences: usize,
    /// Each selected type list has distinct lookup IDs whose current records retain that type.
    /// Distinct lookup IDs may alias the same current physical frame. Historical duplicates and
    /// replacements are valid inventory and can make this false.
    pub current_unique: bool,
}

fn selected_tag_mask(tags: Option<&[u8]>) -> u32 {
    tags.map_or(KNOWN_NODE_DOMAINS, |tags| {
        tags.iter().fold(0u32, |mask, &tag| mask | (1 << tag))
    })
}

// Callers have checked all requested tags. Only an unfiltered scan can cover unknown kinds.
fn inventory_domain_mask(tags: Option<&[u8]>) -> u32 {
    selected_tag_mask(tags) | if tags.is_none() { ALL_NODE_DOMAINS } else { 0 }
}

enum InventoryFrames<'a> {
    Empty,
    Canonical(&'a PhysicalFrames),
    Historical {
        frames: &'a PhysicalFrames,
        unique_layouts: u32,
    },
}

// Owner IDs from the occurrence directory, in physical frame order. Payload
// header IDs may differ. A contiguous sequence is verified before publication.
enum OwnerIds {
    Contiguous { first: NodeId, count: usize },
    Explicit(Vec<NodeId>),
}

impl OwnerIds {
    fn first(&self) -> Option<NodeId> {
        match self {
            Self::Contiguous { first, .. } => Some(*first),
            Self::Explicit(ids) => ids.first().copied(),
        }
    }

    fn at(&self, ordinal: usize) -> NodeId {
        match self {
            Self::Contiguous { first, count } => {
                assert!(ordinal < *count);
                first + ordinal as u32
            }
            Self::Explicit(ids) => ids[ordinal],
        }
    }
}

fn index_position(entry: &[u8; 13]) -> u64 {
    u64::from_be_bytes(entry[5..].try_into().unwrap())
}

fn index_owner(entry: &[u8; 13]) -> NodeId {
    NodeId::from_be_bytes(entry[..4].try_into().unwrap())
}

// Dense physical owners can reuse the already retained lookup mapping only after
// every slot has been compared with the authoritative occurrence directory.
enum FrameStarts {
    Owned(Vec<usize>),
    DenseOffsets {
        bytes: crate::container::Bytes,
        first: usize,
        count: usize,
    },
}

impl FrameStarts {
    fn len(&self) -> usize {
        match self {
            Self::Owned(v) => v.len(),
            Self::DenseOffsets { count, .. } => *count,
        }
    }
    fn get(&self, ordinal: usize) -> Option<usize> {
        match self {
            Self::Owned(v) => v.get(ordinal).copied(),
            Self::DenseOffsets {
                bytes,
                first,
                count,
            } => {
                if ordinal >= *count {
                    return None;
                }
                let at = 8 + (first + ordinal) * 8;
                // Construction proved this exact slot is a representable nonzero offset.
                // Like Graph point lookups and positive proofs, this borrows the
                // immutable captured generation; in-place mutation is not supported.
                Some((u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap()) - 1) as usize)
            }
        }
    }
    fn at(&self, ordinal: usize) -> usize {
        self.get(ordinal).unwrap()
    }
    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.len()).map(|i| self.at(i))
    }
    fn covers_lookup_domain(&self) -> bool {
        let Self::DenseOffsets {
            bytes,
            first,
            count,
        } = self
        else {
            return false;
        };
        bytes.len() / 8 == 1 + first + count
            && (*first == 0 || (*first == 1 && bytes[8..16] == [0; 8]))
    }
    fn binary_search(&self, pos: &usize) -> Result<usize, usize> {
        if let Self::Owned(starts) = self {
            return starts.binary_search(pos);
        }
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.at(mid).cmp(pos) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Ok(mid),
            }
        }
        Err(lo)
    }
    fn owned_mut(&mut self) -> &mut Vec<usize> {
        match self {
            Self::Owned(v) => v,
            Self::DenseOffsets { .. } => unreachable!("published dense starts are immutable"),
        }
    }
}

pub(crate) struct PhysicalFrames {
    indexed: bool,
    lookup_boundaries: AtomicBool,
    exact_dense_lookup: AtomicBool,
    dense_framing_complete: AtomicBool,
    // An inventory comparison only. Registration still has to prove the lookup.
    ordered_postings_match: bool,
    starts: FrameStarts,
    ids: OwnerIds,
    tags: Vec<u8>,
    // Two bits per physical occurrence: framing, then full semantic validation.
    proofs: Vec<AtomicU64>,
    canonical: AtomicU32,
    membership: AtomicU32,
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

fn match_ordered_posting(
    graph: &Graph,
    cursors: &mut [usize; super::TAG_COUNT],
    tag: u8,
    owner: NodeId,
) -> bool {
    let Some(cursor) = cursors.get_mut(usize::from(tag)) else {
        return false;
    };
    if graph.ids_by_tag(tag).get(*cursor) != Some(&owner) {
        return false;
    }
    *cursor += 1;
    true
}

impl PhysicalFrames {
    #[cfg(test)]
    pub(crate) fn test_directory(graph: &Graph, starts: Vec<usize>, ids: Vec<NodeId>) -> Self {
        assert_eq!(starts.len(), ids.len());
        let tags = starts
            .iter()
            .map(|&start| graph.nodedata()[start + 4])
            .collect();
        let proofs = (0..starts.len().div_ceil(32))
            .map(|_| AtomicU64::new(0))
            .collect();
        Self {
            indexed: true,
            lookup_boundaries: AtomicBool::new(false),
            exact_dense_lookup: AtomicBool::new(false),
            dense_framing_complete: AtomicBool::new(false),
            ordered_postings_match: false,
            starts: FrameStarts::Owned(starts),
            ids: OwnerIds::Explicit(ids),
            tags,
            proofs,
            canonical: AtomicU32::new(0),
            membership: AtomicU32::new(0),
        }
    }

    pub(crate) fn call_site_scalars<E>(
        &self,
        graph: &Graph,
        id: NodeId,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<super::CallSiteStrings>, E> {
        let attempt = FrameAttempt {
            frames: self,
            disputed: Cell::new(None),
        };
        let Ok(Some((ordinal, frame))) = attempt.frame_with_ordinal(graph, id) else {
            return Ok(None);
        };
        attempt.call_site_scalars_in_frame(graph, id, ordinal, frame, check)
    }

    pub(crate) fn call_site_framed_scalars<E>(
        &self,
        graph: &Graph,
        id: NodeId,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<super::CallSiteStrings>, E> {
        let attempt = FrameAttempt {
            frames: self,
            disputed: Cell::new(None),
        };
        let Ok(Some((ordinal, frame))) = attempt.frame_with_ordinal(graph, id) else {
            return Ok(None);
        };
        if frame.get(4).copied() != Some(super::TAG_CALL_SITE_NODE) {
            return Ok(None);
        }
        let control = Control {
            check: RefCell::new(check),
            error: RefCell::new(None),
        };
        let result = attempt.check_framing(graph, ordinal, frame, &control);
        if let Some(error) = control.error.borrow_mut().take() {
            return Err(error);
        }
        if result.is_err() {
            return Ok(None);
        }
        // The checked frame already establishes both method layouts and the
        // bounds of their scalar fields. Read those IDs without reparsing the
        // rest of the CallSite.
        Ok(Some(super::read_call_site_strings(frame, 0)))
    }

    pub(crate) fn replace_retained_offsets(&mut self, replacement: crate::container::Bytes) {
        if let FrameStarts::DenseOffsets { bytes, .. } = &mut self.starts {
            *bytes = replacement;
        }
    }

    pub(crate) fn lookup_boundaries_complete(&self) -> bool {
        self.lookup_boundaries.load(Ordering::Acquire)
    }

    pub(crate) fn build<E>(
        graph: &Graph,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Self, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        if let Some(frames) = Self::from_index::<false, E>(graph, check)? {
            return Ok(frames);
        }
        Self::from_records(graph, check)
    }

    fn from_records<E>(
        graph: &Graph,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Self, NodeReadError<E>> {
        let mut frames = Self {
            indexed: false,
            starts: FrameStarts::Owned(Vec::new()),
            ids: OwnerIds::Explicit(Vec::new()),
            tags: Vec::new(),
            proofs: Vec::new(),
            canonical: AtomicU32::new(0),
            membership: AtomicU32::new(0),
            lookup_boundaries: AtomicBool::new(false),
            exact_dense_lookup: AtomicBool::new(false),
            dense_framing_complete: AtomicBool::new(false),
            ordered_postings_match: false,
        };
        let mut ids = Vec::new();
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
            frames.starts.owned_mut().push(pos);
            ids.push(u32::from_be_bytes(remaining[..4].try_into().unwrap()));
            frames.tags.push(remaining[4]);
            pos += length;
        }
        if frames.starts.len() != graph.node_count() {
            return Err(invalid(
                None,
                "physical node occurrence count disagrees with header",
            ));
        }
        frames.ids = OwnerIds::Explicit(ids);
        frames.proofs = (0..frames.starts.len().div_ceil(32))
            .map(|_| AtomicU64::new(0))
            .collect();
        check().map_err(NodeReadError::Control)?;
        Ok(frames)
    }

    fn from_index<const ALLOW_UNKNOWN_TAG: bool, E>(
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
            indexed: true,
            starts: FrameStarts::Owned(Vec::new()),
            ids: OwnerIds::Explicit(Vec::new()),
            tags: Vec::with_capacity(count),
            proofs: (0..count.div_ceil(32)).map(|_| AtomicU64::new(0)).collect(),
            canonical: AtomicU32::new(0),
            membership: AtomicU32::new(0),
            lookup_boundaries: AtomicBool::new(false),
            exact_dense_lookup: AtomicBool::new(false),
            dense_framing_complete: AtomicBool::new(false),
            ordered_postings_match: false,
        };
        let directory = bytes[8..].as_chunks::<13>().0;
        let mut dense_first = directory.first().map(index_owner);
        let mut dense_lookup = dense_first.is_some();
        let mut ordered_postings_match = dense_lookup && !ALLOW_UNKNOWN_TAG;
        let mut posting_cursors = [0; super::TAG_COUNT];
        let mut ordered = true;
        let mut previous = None;
        let mut invalid_boundary = None;
        for (i, entry) in directory.iter().enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            let Ok(pos) = usize::try_from(index_position(entry)) else {
                return Ok(None);
            };
            if pos < 8 || graph.nodedata().len().saturating_sub(pos) < 5 {
                return Ok(None);
            }
            let actual = graph.nodedata()[pos + 4];
            if actual != entry[4] && (!ALLOW_UNKNOWN_TAG || usize::from(actual) < super::TAG_COUNT)
            {
                return Ok(None);
            }
            ordered &= previous.is_none_or(|last| last < pos);
            if invalid_boundary.is_none()
                && previous.map_or(pos != 8, |last| last > pos.saturating_sub(5))
            {
                invalid_boundary = Some(i);
            }
            previous = Some(pos);
            // The directory count is a nonnegative i32, so its ordinal fits u32.
            let owner = index_owner(entry);
            dense_first = dense_first.filter(|first| first.checked_add(i as u32) == Some(owner));
            if dense_lookup {
                dense_lookup = ordered
                    && dense_first.is_some_and(|first| {
                        graph.stored_node_offset(first + i as u32) == Some(pos as u64 + 1)
                    });
            }
            if ordered_postings_match {
                ordered_postings_match = dense_lookup
                    && match_ordered_posting(graph, &mut posting_cursors, entry[4], owner);
            }
            frames.tags.push(actual);
        }

        let explicit = if dense_lookup {
            // Keep the original second pass's polling and reject at the same
            // boundary. The validated offset mapping supplies every start.
            let checked = invalid_boundary.map_or(count, |ordinal| ordinal + 1);
            for _ in (0..checked).step_by(1024) {
                check().map_err(NodeReadError::Control)?;
            }
            if invalid_boundary.is_some() {
                return Ok(None);
            }
            Vec::new()
        } else {
            let mut explicit = if ordered {
                *frames.starts.owned_mut() = Vec::with_capacity(count);
                if dense_first.is_none() {
                    Vec::with_capacity(count)
                } else {
                    Vec::new()
                }
            } else {
                frames.sort_occurrences(directory, check)?
            };
            let mut previous = None;
            for (i, entry) in directory.iter().enumerate() {
                if i % 1024 == 0 {
                    check().map_err(NodeReadError::Control)?;
                }
                let pos = if ordered {
                    // The first pass checked conversion and bounds.
                    let pos = index_position(entry) as usize;
                    frames.starts.owned_mut().push(pos);
                    if dense_first.is_none() {
                        explicit.push(index_owner(entry));
                    }
                    pos
                } else {
                    frames.starts.at(i)
                };
                if previous.map_or(pos != 8, |last| last > pos.saturating_sub(5)) {
                    return Ok(None);
                }
                previous = Some(pos);
            }
            explicit
        };
        frames.ids = match (ordered, dense_first) {
            (true, Some(first)) => OwnerIds::Contiguous { first, count },
            _ => OwnerIds::Explicit(explicit),
        };
        if count == 0 && graph.nodedata().len() != 8 {
            return Ok(None);
        }
        check().map_err(NodeReadError::Control)?;
        if dense_lookup {
            frames.starts = FrameStarts::DenseOffsets {
                bytes: graph.retained_node_offsets(),
                first: dense_first.unwrap() as usize,
                count,
            };
            frames.ordered_postings_match = ordered_postings_match
                && frames.starts.covers_lookup_domain()
                && posting_cursors
                    .iter()
                    .enumerate()
                    .all(|(tag, &count)| graph.ids_by_tag(tag as u8).len() == count);
        }
        Ok(Some(frames))
    }

    // The common writer order needs no sorting or auxiliary allocation. Imported
    // occurrence metadata may be reordered; IDs remain authoritative after sorting.
    fn sort_occurrences<E>(
        &mut self,
        directory: &[[u8; 13]],
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Vec<NodeId>, NodeReadError<E>> {
        let mut entries = Vec::with_capacity(directory.len());
        for (i, entry) in directory.iter().enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            entries.push((
                index_position(entry) as usize,
                index_owner(entry),
                self.tags[i],
            ));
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
        let mut ids = Vec::with_capacity(entries.len());
        *self.starts.owned_mut() = Vec::with_capacity(entries.len());
        for (i, (pos, id, tag)) in entries.into_iter().enumerate() {
            if i % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            self.starts.owned_mut().push(pos);
            ids.push(id);
            self.tags[i] = tag;
        }
        check().map_err(NodeReadError::Control)?;
        Ok(ids)
    }

    /// Positive inventory-only proof for the requested physical kinds. Header IDs
    /// are advisory; the occurrence index and current lookup remain authoritative.
    pub(crate) fn canonical_inventory<E>(
        &self,
        graph: &Graph,
        tags: Option<&[u8]>,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<bool, NodeReadError<E>> {
        self.inventory_in_physical_order::<true, E, _>(
            graph,
            tags,
            check,
            None::<&mut fn() -> Result<(), E>>,
        )
    }

    // Identical per-kind posting order proves membership directly. A layout
    // proof also needs exact lookup identity for the physical owners.
    fn inventory_in_physical_order<const CHECK_LAYOUT: bool, E, F: FnMut() -> Result<(), E>>(
        &self,
        graph: &Graph,
        tags: Option<&[u8]>,
        check: &mut impl FnMut() -> Result<(), E>,
        mut fixed: Option<&mut F>,
    ) -> Result<bool, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        if tags.is_some_and(|tags| tags.iter().any(|&tag| usize::from(tag) >= super::TAG_COUNT)) {
            return Ok(false);
        }
        let requested = inventory_domain_mask(tags);
        let canonical = self.canonical.load(Ordering::Acquire);
        let proven = if CHECK_LAYOUT {
            canonical
        } else {
            canonical | self.membership.load(Ordering::Acquire)
        };
        if proven & requested == requested {
            check().map_err(NodeReadError::Control)?;
            return Ok(true);
        }
        // Membership compares fixed-size posting IDs. Poll by physical ordinal
        // even when the requested tag is absent, and before falling back on a
        // mismatch. The stronger layout proof retains its per-target callback.
        let check_decline = !CHECK_LAYOUT || fixed.is_some();
        let mismatch = |check: &mut dyn FnMut() -> Result<(), E>| {
            if check_decline {
                check().map_err(NodeReadError::Control)?;
            }
            Ok(false)
        };
        let mut cursors = [0usize; super::TAG_COUNT];
        for (ordinal, &tag) in self.tags.iter().enumerate() {
            let id = self.ids.at(ordinal);
            if ordinal % 1024 == 0 {
                check().map_err(NodeReadError::Control)?;
            }
            if tags.is_some_and(|tags| !tags.contains(&tag)) {
                continue;
            }
            if usize::from(tag) >= super::TAG_COUNT {
                return mismatch(check);
            }
            if CHECK_LAYOUT {
                match fixed.as_mut() {
                    Some(step) => step(),
                    None => check(),
                }
                .map_err(NodeReadError::Control)?;
                let offset = (id as usize)
                    .checked_mul(8)
                    .and_then(|at| graph.checked_offsets().get(at..))
                    .and_then(|tail| tail.get(..8))
                    .map(|raw| u64::from_be_bytes(raw.try_into().unwrap()));
                if offset != Some(self.starts.at(ordinal) as u64 + 1) {
                    return mismatch(check);
                }
            }
            if !match_ordered_posting(graph, &mut cursors, tag, id) {
                return mismatch(check);
            }
        }
        for (tag, &count) in cursors.iter().enumerate() {
            if tags.is_none_or(|tags| tags.contains(&(tag as u8)))
                && count != graph.ids_by_tag(tag as u8).len()
            {
                return mismatch(check);
            }
        }
        check().map_err(NodeReadError::Control)?;
        // Dense lookup validation already checked each owner's exact slot.
        // Only the ordered posting scan can combine that with membership.
        if CHECK_LAYOUT || self.exact_dense_lookup.load(Ordering::Acquire) {
            self.canonical.fetch_or(requested, Ordering::Release);
        } else {
            self.membership.fetch_or(requested, Ordering::Release);
        }
        Ok(true)
    }

    fn occurrence_counts<E>(
        &self,
        tags: Option<&[u8]>,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<OccurrenceCounts, NodeReadError<E>> {
        let mut remaining = OccurrenceCounts::new();
        for (i, &tag) in self.tags.iter().enumerate() {
            let id = self.ids.at(i);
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
        Ok(remaining)
    }

    fn framing_proven(&self, ordinal: usize) -> bool {
        self.proofs[ordinal / 32].load(Ordering::Acquire) & (1u64 << (2 * (ordinal % 32))) != 0
    }

    fn semantic_proven(&self, ordinal: usize) -> bool {
        self.proofs[ordinal / 32].load(Ordering::Acquire) & (2u64 << (2 * (ordinal % 32))) != 0
    }

    fn publish_framing(&self, ordinal: usize) {
        self.proofs[ordinal / 32].fetch_or(1u64 << (2 * (ordinal % 32)), Ordering::Release);
    }
}
type OccurrenceCounts = std::collections::HashMap<(u8, NodeId), usize>;

fn finish_occurrence_counts<E>(
    remaining: &OccurrenceCounts,
    check: &mut impl FnMut() -> Result<(), E>,
) -> Result<(), NodeReadError<E>> {
    for (i, count) in remaining.values().enumerate() {
        if i % 1024 == 0 {
            check().map_err(NodeReadError::Control)?;
        }
        if *count != 0 {
            return Err(invalid(None, "physical occurrence missing from type index"));
        }
    }
    Ok(())
}

/// Boundary evidence and retry signal are local to this operation. Proven frame
/// bits belong to its selected table; a reconstruction never replaces the cache.
struct FrameAttempt<'a> {
    frames: &'a PhysicalFrames,
    // Required start and, when the generated prefix reader found it, its end.
    disputed: Cell<Option<(usize, Option<usize>)>>,
}

impl std::ops::Deref for FrameAttempt<'_> {
    type Target = PhysicalFrames;
    fn deref(&self) -> &Self::Target {
        self.frames
    }
}

impl FrameAttempt<'_> {
    fn call_site_scalars_in_frame<E>(
        &self,
        graph: &Graph,
        id: NodeId,
        ordinal: usize,
        frame: &[u8],
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<super::CallSiteStrings>, E> {
        if frame.get(4).copied() != Some(super::TAG_CALL_SITE_NODE) {
            return Ok(None);
        }
        if !self.semantic_proven(ordinal) {
            match graph.validate_checked_frame(frame, ordinal, Some(id), self, check) {
                Ok(()) => {}
                Err(NodeReadError::Control(error)) => return Err(error),
                // The optional optimization cannot change the required reader's error order.
                Err(_) => return Ok(None),
            }
        }
        Ok(super::read_call_site_scalar_frame(frame))
    }

    fn check_extent(
        &self,
        graph: &Graph,
        ordinal: usize,
        error: &NodeDecodeError,
        control: &dyn FactControl,
    ) {
        if !self.indexed
            || self.disputed.get().is_some()
            || !matches!(
                error,
                NodeDecodeError::InvalidFrame { .. } | NodeDecodeError::Truncated(_)
            )
        {
            return;
        }
        let pos = self.starts.at(ordinal);
        let end = self
            .starts
            .get(ordinal + 1)
            .unwrap_or(graph.nodedata().len());
        if let Ok(len) =
            Node::legacy_frame_prefix_len(&graph.nodedata()[pos..], graph.node_version(), control)
        {
            if len != end - pos {
                self.disputed.set(Some((pos, Some(pos + len))));
            }
        }
    }

    /// Structural proof for this physical occurrence, independent of its value references.
    fn check_framing(
        &self,
        graph: &Graph,
        ordinal: usize,
        frame: &[u8],
        control: &dyn FactControl,
    ) -> Result<(), NodeDecodeError> {
        if self.framing_proven(ordinal) {
            return Ok(());
        }
        self.validate_frame_extent(graph, ordinal, frame, control)?;
        self.publish_framing(ordinal);
        Ok(())
    }

    fn validate_frame_extent(
        &self,
        graph: &Graph,
        ordinal: usize,
        frame: &[u8],
        control: &dyn FactControl,
    ) -> Result<(), NodeDecodeError> {
        Node::validate_legacy_frame(frame, graph.node_version(), None, control).inspect_err(
            |source| {
                self.check_extent(graph, ordinal, source, control);
            },
        )?;
        control
            .checkpoint(1, 0)
            .map_err(|_| NodeDecodeError::Interrupted)
    }

    // Return the checked byte position with its ordinal so callers do not
    // decode the same offset again to obtain the record's start.
    fn resolve_offset(
        &self,
        graph: &Graph,
        lookup_id: NodeId,
        stored: u64,
    ) -> Result<(usize, usize), NodeDecodeError> {
        let pos = usize::try_from(stored - 1).map_err(|_| NodeDecodeError::InvalidFrame {
            offset: 0,
            reason: "record offset overflow",
        })?;
        // Dense runs may start at a nonzero ID. The captured lookup offset,
        // including for aliases or replacements, always decides the frame.
        if let Some(ordinal) = self
            .ids
            .first()
            .and_then(|first| lookup_id.checked_sub(first))
        {
            let ordinal = ordinal as usize;
            if self.starts.get(ordinal) == Some(pos) {
                return Ok((ordinal, pos));
            }
        }
        self.starts
            .binary_search(&pos)
            .map(|ordinal| (ordinal, pos))
            .map_err(|_| {
                if self.indexed && pos >= 8 && graph.nodedata().len().saturating_sub(pos) >= 5 {
                    self.disputed.set(Some((pos, None)));
                }
                NodeDecodeError::InvalidFrame {
                    offset: pos,
                    reason: "record offset outside physical inventory",
                }
            })
    }
    fn frame<'a>(&self, graph: &'a Graph, id: NodeId) -> Result<Option<&'a [u8]>, NodeDecodeError> {
        Ok(self.frame_with_ordinal(graph, id)?.map(|(_, frame)| frame))
    }

    fn frame_with_ordinal<'a>(
        &self,
        graph: &'a Graph,
        id: NodeId,
    ) -> Result<Option<(usize, &'a [u8])>, NodeDecodeError> {
        let Some(stored) = graph.stored_node_offset(id) else {
            return Ok(None);
        };
        let (i, pos) = self.resolve_offset(graph, id, stored)?;
        let end = self.starts.get(i + 1).unwrap_or(graph.nodedata().len());
        let frame = graph
            .nodedata()
            .get(pos..end)
            .ok_or(NodeDecodeError::InvalidFrame {
                offset: pos,
                reason: "record crosses physical inventory",
            })?;
        Ok(Some((i, frame)))
    }
}

struct References<'a> {
    graph: &'a Graph,
    frames: &'a FrameAttempt<'a>,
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
            .frame_with_ordinal(self.graph, id)
            .map_err(|source| NodeDecodeError::Reference {
                id,
                source: Box::new(source),
            })?
            .ok_or(NodeDecodeError::MissingReference(id))?;
        self.frames
            .check_framing(self.graph, ordinal, frame, self.control)
            .map_err(|source| NodeDecodeError::Reference {
                id,
                source: Box::new(source),
            })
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
    /// Borrow the current posting kinds in logical-ID order after proving complete
    /// membership and a dense one-to-one lookup. This certifies no frame payloads.
    pub fn proven_dense_posting_tags(&self) -> Option<(usize, &[u8])> {
        let frames = self.published_frames()?;
        let OwnerIds::Contiguous { first, count } = frames.ids else {
            return None;
        };
        let first = first as usize;
        let complete = inventory_domain_mask(None);
        let checked =
            frames.membership.load(Ordering::Acquire) | frames.canonical.load(Ordering::Acquire);
        if !frames.lookup_boundaries_complete()
            || !frames.exact_dense_lookup.load(Ordering::Acquire)
            || checked & complete != complete
            || first.checked_add(count) != Some(self.node_capacity())
        {
            return None;
        }
        Some((first, &frames.tags))
    }

    /// Prove the selected frames of a dense current registration in physical
    /// order. The result is the owner range of the canonical occurrence index.
    /// The registration caller falls back to the original checked scan when
    /// the stronger layout or framing requirement does not hold.
    pub(crate) fn prepare_dense_registration_frames<E>(
        &mut self,
        included: u32,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<std::ops::Range<usize>>, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        let frames = self.checked_frames(&mut check)?;
        // DenseOffsets proves every owner slot names its own frame, and complete
        // coverage leaves no populated alias slots. In this layout exact
        // occurrence membership also proves that each posting retains its kind.
        if !frames.starts.covers_lookup_domain() {
            return Ok(None);
        }
        let OwnerIds::Contiguous { first, count } = frames.ids else {
            return Ok(None);
        };
        let attempt = FrameAttempt {
            frames,
            disputed: Cell::new(None),
        };
        self.require_lookup_boundaries(&attempt, &mut check)?;
        let complete = inventory_domain_mask(None);
        if frames.ordered_postings_match
            && frames.canonical.load(Ordering::Acquire) & complete != complete
        {
            // Registration has now checked the generation-bound offset header
            // and full lookup coverage. The directory pass already compared
            // every posting, including the lengths of empty kinds.
            check().map_err(NodeReadError::Control)?;
            for _ in (0..count).step_by(1024) {
                check().map_err(NodeReadError::Control)?;
            }
            check().map_err(NodeReadError::Control)?;
            frames.canonical.fetch_or(complete, Ordering::Release);
        } else if !frames.inventory_in_physical_order::<false, E, _>(
            self,
            None,
            &mut check,
            None::<&mut fn() -> Result<(), E>>,
        )? {
            return Ok(None);
        }
        if frames.tags.is_empty() {
            return Ok(None);
        }
        let data = self.nodedata();
        let FrameStarts::DenseOffsets {
            bytes,
            first: offset_first,
            ..
        } = &frames.starts
        else {
            unreachable!("complete lookup coverage has dense offsets");
        };
        let slots = &bytes.as_chunks::<8>().0[1 + offset_first..];
        // Coverage and the directory pass established one exact lookup slot
        // per physical frame, in the same order as the retained tags.
        let mut boundaries = slots
            .iter()
            .map(|raw| (u64::from_be_bytes(*raw) - 1) as usize)
            .chain(std::iter::once(data.len()));
        let mut start = boundaries.next().unwrap();
        let control = Control {
            check: RefCell::new(&mut check),
            error: RefCell::new(None),
        };
        for (word, tags) in frames.tags.chunks(32).enumerate() {
            let proof = &frames.proofs[word];
            let start_ordinal = word * 32;
            if start_ordinal % 1024 == 0 {
                (*control.check.borrow_mut())().map_err(NodeReadError::Control)?;
            }
            let present = proof.load(Ordering::Acquire);
            let mut validated = 0;
            let result = (|| {
                for (index, &tag) in tags.iter().enumerate() {
                    let end = boundaries.next().unwrap();
                    let frame_start = std::mem::replace(&mut start, end);
                    let bit = 1u64 << (index * 2);
                    if included & (1u32 << tag) == 0 || present & bit != 0 {
                        continue;
                    }
                    let ordinal = start_ordinal + index;
                    let frame = &data[frame_start..end];
                    let result = attempt.validate_frame_extent(self, ordinal, frame, &control);
                    if let Some(error) = control.error.borrow_mut().take() {
                        return Err(NodeReadError::Control(error));
                    }
                    result.map_err(|error| decode_error(Some(frames.ids.at(ordinal)), error))?;
                    validated |= bit;
                }
                Ok(())
            })();
            // Publish every completed frame even when the next frame stopped
            // this word. Preserve any framing or semantic bits added by a reader.
            if validated != 0 {
                proof.fetch_or(validated, Ordering::Release);
            }
            result?;
        }
        (*control.check.borrow_mut())().map_err(NodeReadError::Control)?;
        if included & KNOWN_NODE_DOMAINS == KNOWN_NODE_DOMAINS {
            frames.dense_framing_complete.store(true, Ordering::Release);
        }
        let first = first as usize;
        Ok(Some(first..first + count))
    }

    /// Return the kind of a present owner whose whole frame was checked during
    /// dense registration. Field values still need their normal checks.
    pub fn registered_framed_kind(&self, id: NodeId) -> Option<u8> {
        let frames = self.published_frames()?;
        if !frames.dense_framing_complete.load(Ordering::Acquire) {
            return None;
        }
        let OwnerIds::Contiguous { first, .. } = frames.ids else {
            return None;
        };
        frames.tags.get(id.checked_sub(first)? as usize).copied()
    }

    /// Every posting resolves to its current, completely framed owner in this
    /// captured generation. Field values still need their normal checks.
    pub fn registered_postings_are_framed(&self) -> bool {
        self.published_frames()
            .is_some_and(|frames| frames.dense_framing_complete.load(Ordering::Acquire))
    }

    /// Available only after all offset slots, physical frames and semantic domains validate.
    pub fn proven_node_endpoints(&self) -> Option<impl NodeEndpointLookup + '_> {
        (self.proven_node_domains() & ALL_NODE_DOMAINS != 0).then_some(ProvenEndpoints(self))
    }

    fn stored_node_offset(&self, id: NodeId) -> Option<u64> {
        let offset = (id as usize).checked_mul(8)?;
        let raw = self.checked_offsets().get(offset..)?.get(..8)?;
        Some(u64::from_be_bytes(raw.try_into().unwrap())).filter(|stored| *stored != 0)
    }

    fn lookup_endpoint_tag<E>(&self, id: NodeId) -> Result<Option<u8>, NodeReadError<E>> {
        let Some(stored) = self.stored_node_offset(id) else {
            return Ok(None);
        };
        let pos =
            usize::try_from(stored - 1).map_err(|_| invalid(Some(id), "record offset overflow"))?;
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

    fn with_required_frames<T, E, F>(
        &self,
        check: &mut F,
        mut operation: impl FnMut(&FrameAttempt<'_>, &mut F) -> Result<T, NodeReadError<E>>,
    ) -> Result<T, NodeReadError<E>>
    where
        F: FnMut() -> Result<(), E>,
    {
        let attempt = FrameAttempt {
            frames: self.checked_frames(check)?,
            disputed: Cell::new(None),
        };
        let original = match operation(&attempt, check) {
            Err(error @ NodeReadError::Invalid { .. }) if attempt.disputed.get().is_some() => error,
            result => return result,
        };
        check().map_err(NodeReadError::Control)?;
        let recovered = match PhysicalFrames::from_records(self, check) {
            Ok(frames) => frames,
            Err(NodeReadError::Control(e)) => return Err(NodeReadError::Control(e)),
            Err(_) => return Err(original),
        };
        let (pos, end) = attempt
            .disputed
            .get()
            .expect("retry requires a disputed span");
        let Ok(ordinal) = recovered.starts.binary_search(&pos) else {
            return Err(original);
        };
        if end.is_some_and(|end| {
            end != recovered
                .starts
                .get(ordinal + 1)
                .unwrap_or(self.nodedata().len())
        }) {
            return Err(original);
        }
        operation(
            &FrameAttempt {
                frames: &recovered,
                disputed: Cell::new(None),
            },
            check,
        )
    }

    fn checked_record_on<'a, E>(
        &'a self,
        id: NodeId,
        frames: &FrameAttempt<'_>,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<&'a [u8]>, NodeReadError<E>> {
        let Some((ordinal, frame)) = frames
            .frame_with_ordinal(self, id)
            .map_err(|e| decode_error(Some(id), e))?
        else {
            return Ok(None);
        };
        // The old two-checkpoint domain hit is safe only for this exact frame
        // in this table. A locally reconstructed table has its own proof bits.
        let tag = frames.tags[ordinal];
        let proven = usize::from(tag) < super::TAG_COUNT
            && self.proven_node_domains() & (1 << tag) != 0
            && frames.semantic_proven(ordinal);
        if !proven {
            self.validate_checked_frame(frame, ordinal, Some(id), frames, check)?;
        }
        Ok(Some(frame))
    }

    /// Prove one legacy record without allocating a Node. False means an absent
    /// offset; malformed and unsupported records are explicit errors. A completed
    /// domain proof on this immutable graph makes this a checked, constant-size access.
    pub fn validate_node_record<E>(
        &self,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, NodeReadError<E>> {
        self.read_record(id, &mut check, |_| Ok(()))
            .map(|r| r.is_some())
    }

    /// Check a node in a traversal. A fixed-step check can poll time periodically
    /// while checking cancellation on every call, including at cold entry. Frame
    /// recovery, record validation and proof publication use exact checks. Cold
    /// success, absence and terminal data errors also check the exact deadline.
    pub fn validate_traversal_node<E>(
        &self,
        id: NodeId,
        mut fixed: impl FnMut() -> Result<(), E>,
        mut exact: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, NodeReadError<E>> {
        self.traversal_kind::<true, E>(id, &mut fixed, &mut exact)
            .map(|tag| tag.is_some())
    }

    /// Resolve the actual header of a candidate occurrence before any matching arc is known.
    /// Checking its physical lookup boundary does not certify the rest of its record.
    pub fn checked_candidate_kind<E>(
        &self,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<u8>, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        let Some(stored) = self.stored_node_offset(id) else {
            check().map_err(NodeReadError::Control)?;
            return Ok(None);
        };
        let result = self.with_required_frames(&mut check, |attempt, _| {
            attempt
                .resolve_offset(self, id, stored)
                .map_err(|e| decode_error(Some(id), e))?;
            self.lookup_endpoint_tag(id)
        });
        if !matches!(result, Err(NodeReadError::Control(_))) {
            check().map_err(NodeReadError::Control)?;
        }
        result
    }

    /// Check a traversal candidate with fixed-work polling on a resolved physical
    /// header. An absent slot, unsupported tag or disputed boundary takes the
    /// exact path, including any necessary frame-directory reconstruction.
    pub fn traversal_candidate_kind<E>(
        &self,
        id: NodeId,
        mut fixed: impl FnMut() -> Result<(), E>,
        exact: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<u8>, NodeReadError<E>> {
        fixed().map_err(NodeReadError::Control)?;
        if let (Some(frames), Some(stored)) = (self.published_frames(), self.stored_node_offset(id))
        {
            let attempt = FrameAttempt {
                frames,
                disputed: Cell::new(None),
            };
            if let Ok((_, pos)) = attempt.resolve_offset(self, id, stored) {
                // Every published start has a bounded five-byte header. Read its
                // actual tag, as on the exact path, including for a lookup alias.
                let tag = self.nodedata()[pos + 4];
                if usize::from(tag) < super::TAG_COUNT {
                    fixed().map_err(NodeReadError::Control)?;
                    return Ok(Some(tag));
                }
            }
        }
        self.checked_candidate_kind(id, exact)
    }

    /// Resolve an endpoint's actual tag and validate the complete physical frame.
    /// String IDs and referenced node values are checked when a consumer reads the record.
    pub fn checked_endpoint_kind<E>(
        &self,
        id: NodeId,
        mut fixed: impl FnMut() -> Result<(), E>,
        mut exact: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<u8>, NodeReadError<E>> {
        self.traversal_kind::<false, E>(id, &mut fixed, &mut exact)
    }

    fn traversal_kind<const VALUES: bool, E>(
        &self,
        id: NodeId,
        fixed: &mut impl FnMut() -> Result<(), E>,
        exact: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Option<u8>, NodeReadError<E>> {
        let result = (|| {
            fixed().map_err(NodeReadError::Control)?;
            if let Some(stored) = self.stored_node_offset(id) {
                let frames = self.checked_frames(exact)?;
                let attempt = FrameAttempt {
                    frames,
                    disputed: Cell::new(None),
                };
                if let Ok((ordinal, _)) = attempt.resolve_offset(self, id, stored) {
                    if (VALUES && frames.semantic_proven(ordinal))
                        || (!VALUES && frames.framing_proven(ordinal))
                    {
                        fixed().map_err(NodeReadError::Control)?;
                        return Ok(Some(frames.tags[ordinal]));
                    }
                }
            }
            // Only the fixed-size entry uses the cadence. Delegate all variable
            // work, recovery and the cold exit to the ordinary record reader.
            fixed().map_err(NodeReadError::Control)?;
            if VALUES {
                return self.read_record_after_entry(id, exact, |frame| Ok(frame[4]));
            }
            if self.stored_node_offset(id).is_none() {
                exact().map_err(NodeReadError::Control)?;
                return Ok(None);
            }
            self.with_required_frames(exact, |attempt, check| {
                let (ordinal, frame) = attempt
                    .frame_with_ordinal(self, id)
                    .map_err(|e| decode_error(Some(id), e))?
                    .expect("present immutable slot");
                let control = Control {
                    check: RefCell::new(&mut *check),
                    error: RefCell::new(None),
                };
                let result = attempt.check_framing(self, ordinal, frame, &control);
                if let Some(error) = control.error.into_inner() {
                    return Err(NodeReadError::Control(error));
                }
                result.map_err(|e| decode_error(Some(id), e))?;
                check().map_err(NodeReadError::Control)?;
                Ok(Some(frame[4]))
            })
        })();
        if matches!(
            result,
            Err(NodeReadError::Invalid { .. } | NodeReadError::Unsupported { .. })
        ) {
            exact().map_err(NodeReadError::Control)?;
        }
        result
    }

    fn read_record<E, T>(
        &self,
        id: NodeId,
        check: &mut impl FnMut() -> Result<(), E>,
        consume: impl FnMut(&[u8]) -> Result<T, NodeDecodeError>,
    ) -> Result<Option<T>, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        self.read_record_after_entry(id, check, consume)
    }

    fn read_record_after_entry<E, T>(
        &self,
        id: NodeId,
        check: &mut impl FnMut() -> Result<(), E>,
        mut consume: impl FnMut(&[u8]) -> Result<T, NodeDecodeError>,
    ) -> Result<Option<T>, NodeReadError<E>> {
        if self.stored_node_offset(id).is_none() {
            check().map_err(NodeReadError::Control)?;
            return Ok(None);
        }
        self.with_required_frames(check, |frames, check| {
            let frame = self
                .checked_record_on(id, frames, check)?
                .expect("present immutable slot");
            let result = consume(frame).map_err(|e| decode_error(Some(id), e))?;
            check().map_err(NodeReadError::Control)?;
            Ok(Some(result))
        })
    }

    /// Decode a structurally valid record for a selected-property consumer.
    /// This grants no authority over string IDs or node references: the caller
    /// must validate the dependencies it subsequently dereferences.
    pub fn framed_node<E>(
        &self,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<Node>, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        self.with_required_frames(&mut check, |attempt, check| {
            let Some((ordinal, frame)) = attempt
                .frame_with_ordinal(self, id)
                .map_err(|error| decode_error(Some(id), error))?
            else {
                return Ok(None);
            };
            let control = Control {
                check: RefCell::new(check),
                error: RefCell::new(None),
            };
            let result = attempt.check_framing(self, ordinal, frame, &control);
            if let Some(error) = control.error.borrow_mut().take() {
                return Err(NodeReadError::Control(error));
            }
            result.map_err(|error| decode_error(Some(id), error))?;
            let mut node = Node::read(frame, 0, self.node_version())
                .map_err(|error| decode_error(Some(id), error))?;
            if let super::NodeKind::CallSite { ordinal, .. } = &mut node.kind {
                *ordinal = self.call_site_ordinal(id);
            }
            (*control.check.borrow_mut())().map_err(NodeReadError::Control)?;
            Ok(Some(node))
        })
    }

    /// Read one legacy node with exact framing, checked string IDs and node references.
    /// No portable element or wire-size limit applies. An absent offset is not corruption.
    pub fn checked_node<E>(
        &self,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<Node>, NodeReadError<E>> {
        self.read_record(id, &mut check, |frame| self.decode_checked_node(id, frame))
    }

    /// Inspect one node even if a separate record cannot be used to rebuild the
    /// physical directory. A structurally valid persisted index can still supply
    /// the selected span. Its fallback is local to this lookup.
    pub fn checked_node_for_inspection<E>(
        &self,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<Node>, NodeReadError<E>> {
        let original = match self.checked_node(id, &mut check) {
            Err(error @ NodeReadError::Unsupported { node: None, .. }) => error,
            result => return result,
        };
        let Some(frames) = PhysicalFrames::from_index::<true, E>(self, &mut check)? else {
            return Err(original);
        };
        let attempt = FrameAttempt {
            frames: &frames,
            disputed: Cell::new(None),
        };
        let Some(frame) = self.checked_record_on(id, &attempt, &mut check)? else {
            return Err(original);
        };
        let node = self
            .decode_checked_node(id, frame)
            .map_err(|error| decode_error(Some(id), error))?;
        check().map_err(NodeReadError::Control)?;
        Ok(Some(node))
    }

    fn decode_checked_node(&self, id: NodeId, frame: &[u8]) -> Result<Node, NodeDecodeError> {
        let mut node = Node::read(frame, 0, self.node_version())?;
        if let super::NodeKind::CallSite { ordinal, .. } = &mut node.kind {
            *ordinal = self.call_site_ordinal(id);
        }
        Ok(node)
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

    /// Maximum number of postings for one exact ID and historical kind that the
    /// physical inventory can support, without consulting any type posting list.
    /// Counting needs the existing lookup-boundary proof. Only explicit owner
    /// lists need to scan the whole occurrence directory.
    /// This bound is for a single ID; two aliases can draw on the same occurrences.
    /// A positive count does not validate the current target or its properties.
    pub fn occurrence_support<E>(
        &self,
        tag: u8,
        id: NodeId,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<usize, NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        if usize::from(tag) >= super::TAG_COUNT {
            return Err(NodeReadError::Unsupported {
                node: Some(id),
                reason: format!("node tag {tag}"),
            });
        }
        self.with_required_frames(&mut check, |attempt, check| {
            self.require_lookup_boundaries(attempt, check)?;
            let alias_owner = attempt
                .frame_with_ordinal(self, id)
                .map_err(|error| decode_error(Some(id), error))?
                .and_then(|(ordinal, _)| {
                    (attempt.tags[ordinal] == tag).then_some(attempt.ids.at(ordinal))
                });
            if let OwnerIds::Contiguous { first, .. } = &attempt.ids {
                let direct = id
                    .checked_sub(*first)
                    .and_then(|ordinal| attempt.tags.get(ordinal as usize))
                    == Some(&tag);
                // The resolved alias already has the requested kind. Count it
                // only if it names a different owner than the direct match.
                let alias = alias_owner.is_some_and(|owner| owner != id);
                check().map_err(NodeReadError::Control)?;
                return Ok(usize::from(direct) + usize::from(alias));
            }
            let mut count = 0;
            for (index, &kind) in attempt.tags.iter().enumerate() {
                let owner = attempt.ids.at(index);
                if index % 1024 == 0 {
                    check().map_err(NodeReadError::Control)?;
                }
                if kind == tag && (owner == id || Some(owner) == alias_owner) {
                    count += 1;
                }
            }
            check().map_err(NodeReadError::Control)?;
            Ok(count)
        })
    }

    /// Verify the multiset of historical occurrences in the requested type lists.
    /// A direct occurrence can be accounted for even if its current lookup is
    /// absent. Consumers must check the current target of each consumed posting.
    /// This operation proves neither its present kind, its value, nor uniqueness.
    pub fn validate_occurrence_membership<E>(
        &self,
        tags: Option<&[u8]>,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<(), NodeReadError<E>> {
        check().map_err(NodeReadError::Control)?;
        if tags.is_some_and(<[u8]>::is_empty) {
            return Ok(());
        }
        if let Some(&tag) = tags
            .into_iter()
            .flatten()
            .find(|&&tag| usize::from(tag) >= super::TAG_COUNT)
        {
            return Err(NodeReadError::Unsupported {
                node: None,
                reason: format!("node tag {tag}"),
            });
        }
        self.with_required_frames(&mut check, |attempt, check| {
            self.require_lookup_boundaries(attempt, check)?;
            if attempt.inventory_in_physical_order::<false, E, _>(
                self,
                tags,
                check,
                None::<&mut fn() -> Result<(), E>>,
            )? {
                return Ok(());
            }
            let mut remaining = attempt.occurrence_counts(tags, check)?;
            // First reserve every direct match, independent of serialization
            // order. Only excess postings require evidence from an alias slot.
            let mut aliases = Vec::new();
            let mut direct = OccurrenceCounts::new();
            for tag in 0..super::TAG_COUNT as u8 {
                if tags.is_some_and(|tags| !tags.contains(&tag)) {
                    continue;
                }
                for &id in self.ids_by_tag(tag) {
                    check().map_err(NodeReadError::Control)?;
                    if let Some(count) = remaining.get_mut(&(tag, id)).filter(|count| **count > 0) {
                        *count -= 1;
                        *direct.entry((tag, id)).or_default() += 1;
                    } else {
                        aliases.push((tag, id));
                    }
                }
            }
            while let Some((tag, id)) = aliases.pop() {
                check().map_err(NodeReadError::Control)?;
                let frame = attempt
                    .frame(self, id)
                    .map_err(|e| decode_error(Some(id), e))?
                    .ok_or_else(|| invalid(Some(id), "type index names an absent node"))?;
                let pos = frame.as_ptr() as usize - self.nodedata().as_ptr() as usize;
                let ordinal = attempt
                    .starts
                    .binary_search(&pos)
                    .expect("frame start resolved above");
                let owner = (tag, attempt.ids.at(ordinal));
                if attempt.tags[ordinal] == tag {
                    if let Some(count) = remaining.get_mut(&owner).filter(|count| **count > 0) {
                        *count -= 1;
                        continue;
                    }
                    // A direct posting for this occurrence can itself be an
                    // alias. Move that posting to its lookup target. Each such
                    // move consumes one direct reservation, including in cycles.
                    if let Some(count) = direct.get_mut(&owner).filter(|count| **count > 0) {
                        *count -= 1;
                        aliases.push(owner);
                        continue;
                    }
                }
                return Err(invalid(
                    Some(id),
                    "type-index occurrence missing from physical history",
                ));
            }
            finish_occurrence_counts(&remaining, check)?;
            check().map_err(NodeReadError::Control)?;
            attempt
                .membership
                .fetch_or(inventory_domain_mask(tags), Ordering::Release);
            Ok(())
        })
    }

    /// Verify type-list membership, multiplicity and the current lookup targets without
    /// validating property values. No node-value proof is published. A legacy file without
    /// usable occurrence offsets can still require structural parsing to recover its frames.
    pub fn validate_occurrence_inventory<E>(
        &self,
        tags: Option<&[u8]>,
        check: impl FnMut() -> Result<(), E>,
    ) -> Result<OccurrenceInventory, NodeReadError<E>> {
        self.occurrence_inventory(tags, check, None::<fn() -> Result<(), E>>)
    }

    /// As in `validate_occurrence_inventory`, with a separate control for the
    /// bounded comparison of a selected occurrence against its lookup and posting.
    /// Every 1,024 physical entries, including filtered entries, use an exact check.
    /// Longer tag lists than the physical tag count use exact comparisons throughout.
    /// Frame recovery, historical reconciliation and proof publication use `exact`.
    pub fn validate_traversal_inventory<E>(
        &self,
        tags: Option<&[u8]>,
        fixed: impl FnMut() -> Result<(), E>,
        exact: impl FnMut() -> Result<(), E>,
    ) -> Result<OccurrenceInventory, NodeReadError<E>> {
        let bounded = tags.is_none_or(|tags| tags.len() <= super::TAG_COUNT);
        self.occurrence_inventory(tags, exact, bounded.then_some(fixed))
    }

    fn occurrence_inventory<E>(
        &self,
        tags: Option<&[u8]>,
        mut check: impl FnMut() -> Result<(), E>,
        mut fixed: Option<impl FnMut() -> Result<(), E>>,
    ) -> Result<OccurrenceInventory, NodeReadError<E>> {
        if let Some(tag) = tags
            .into_iter()
            .flatten()
            .find(|tag| usize::from(**tag) >= super::TAG_COUNT)
        {
            check().map_err(NodeReadError::Control)?;
            return Err(NodeReadError::Unsupported {
                node: None,
                reason: format!("node tag {tag}"),
            });
        }
        let mask = selected_tag_mask(tags);
        if tags.is_some_and(<[u8]>::is_empty) {
            check().map_err(NodeReadError::Control)?;
            return Ok(OccurrenceInventory {
                occurrences: 0,
                current_unique: true,
            });
        }
        let current_unique = self.with_required_frames(&mut check, |attempt, check| {
            let result =
                match self.inventory_frames(attempt, tags, check, fixed.as_mut(), |_| {})? {
                    InventoryFrames::Empty | InventoryFrames::Canonical(_) => true,
                    InventoryFrames::Historical { unique_layouts, .. } => {
                        unique_layouts & mask == mask
                    }
                };
            check().map_err(NodeReadError::Control)?;
            Ok(result)
        })?;
        let occurrences = (0..super::TAG_COUNT as u8)
            .filter(|tag| mask & (1u32 << tag) != 0)
            .map(|tag| self.ids_by_tag(tag).len())
            .sum();
        Ok(OccurrenceInventory {
            occurrences,
            current_unique,
        })
    }

    fn inventory_frames<'a, E>(
        &self,
        attempt: &'a FrameAttempt<'_>,
        tags: Option<&[u8]>,
        check: &mut impl FnMut() -> Result<(), E>,
        fixed: Option<&mut impl FnMut() -> Result<(), E>>,
        mut target: impl FnMut(usize),
    ) -> Result<InventoryFrames<'a>, NodeReadError<E>> {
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
            return Ok(InventoryFrames::Empty);
        }
        let frames: &PhysicalFrames = attempt.frames;
        self.require_lookup_boundaries(attempt, check)?;
        let canonical = match fixed {
            Some(step) => {
                frames.inventory_in_physical_order::<true, E, _>(self, tags, check, Some(step))?
            }
            None => frames.canonical_inventory(self, tags, check)?,
        };
        if canonical {
            return Ok(InventoryFrames::Canonical(frames));
        }

        // The index lists occurrences, including duplicates and old kinds. Its
        // IDs resolve through the final lookup; neither list multiplicity nor a
        // cross-kind replacement is corruption.
        let mut remaining = frames.occurrence_counts(tags, check)?;
        let mut compatible = 0u32;
        for tag in 0..super::TAG_COUNT as u8 {
            if tags.is_some_and(|tags| !tags.contains(&tag)) {
                continue;
            }
            let mut unique = std::collections::HashSet::new();
            let mut current_unique = true;
            for &id in self.ids_by_tag(tag) {
                check().map_err(NodeReadError::Control)?;
                let frame = attempt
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
                        .get_mut(&(tag, frames.ids.at(at)))
                        .filter(|count| **count > 0 && frames.tags[at] == tag)
                        .ok_or_else(|| {
                            invalid(
                                Some(id),
                                "type-index occurrence missing from physical history",
                            )
                        })?;
                    *count -= 1;
                }
                target(pos);
            }
            if current_unique {
                compatible |= 1 << tag;
            }
        }
        finish_occurrence_counts(&remaining, check)?;
        Ok(InventoryFrames::Historical {
            frames,
            unique_layouts: compatible,
        })
    }

    fn require_lookup_boundaries<E>(
        &self,
        attempt: &FrameAttempt<'_>,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), NodeReadError<E>> {
        let frames = attempt.frames;
        // A stale occurrence directory can hide a selected kind, even when no
        // posting names its true offset. Check all occupied lookups, including
        // aliases, before deriving a positive or negative inventory answer.
        if !frames.lookup_boundaries_complete() {
            let exact_dense_lookup = if frames.starts.covers_lookup_domain() {
                // Dense adoption matched every occupied slot to a frame start.
                // Still validate the scan backing's generation-bound header.
                self.offset_scan_bytes()
                    .map_err(|error| invalid(None, format!("offset scan: {error}")))?;
                true
            } else if let FrameStarts::DenseOffsets { first, count, .. } = &frames.starts {
                // Dense adoption checked the owner interval against this captured
                // generation. Only populated exterior slots can be aliases.
                let mut aliases = false;
                self.visit_lookup_targets(attempt, *first..*first + *count, check, |_, _| {
                    aliases = true;
                })?;
                !aliases
            } else {
                self.visit_lookup_targets(attempt, 0..0, check, |_, _| {})?;
                false
            };
            check().map_err(NodeReadError::Control)?;
            if exact_dense_lookup {
                frames.exact_dense_lookup.store(true, Ordering::Release);
            }
            frames.lookup_boundaries.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn validate_uncached_node_records<E>(
        &self,
        tags: Option<&[u8]>,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<u32, NodeReadError<E>> {
        self.with_required_frames(&mut check, |attempt, check| {
            let mut targets = std::collections::HashSet::new();
            let inventory = self.inventory_frames(
                attempt,
                tags,
                check,
                None::<&mut fn() -> Result<(), E>>,
                |pos| {
                    targets.insert(pos);
                },
            )?;
            let (frames, compatible) = match inventory {
                InventoryFrames::Empty => return Ok(0),
                InventoryFrames::Canonical(frames) => {
                    for (ordinal, pos) in frames.starts.iter().enumerate() {
                        check().map_err(NodeReadError::Control)?;
                        if tags.is_some_and(|tags| !tags.contains(&frames.tags[ordinal])) {
                            continue;
                        }
                        let end = frames
                            .starts
                            .get(ordinal + 1)
                            .unwrap_or(self.nodedata().len());
                        self.validate_checked_frame(
                            &self.nodedata()[pos..end],
                            ordinal,
                            Some(frames.ids.at(ordinal)),
                            attempt,
                            check,
                        )?;
                    }
                    check().map_err(NodeReadError::Control)?;
                    return Ok(selected_tag_mask(tags));
                }
                InventoryFrames::Historical {
                    frames,
                    unique_layouts,
                } => (frames, unique_layouts),
            };
            // A positive actual-kind certificate also covers alias targets that do not
            // themselves add occurrences to the type index.
            self.visit_lookup_targets(attempt, 0..0, check, |pos, tag| {
                if tags.is_none_or(|tags| tags.contains(&tag)) {
                    targets.insert(pos);
                }
            })?;
            for (i, pos) in frames.starts.iter().enumerate() {
                check().map_err(NodeReadError::Control)?;
                if !targets.contains(&pos) {
                    continue;
                }
                let end = frames.starts.get(i + 1).unwrap_or(self.nodedata().len());
                self.validate_checked_frame(
                    &self.nodedata()[pos..end],
                    i,
                    Some(frames.ids.at(i)),
                    attempt,
                    check,
                )?;
            }
            check().map_err(NodeReadError::Control)?;
            Ok(compatible)
        })
    }

    fn visit_lookup_targets<E>(
        &self,
        frames: &FrameAttempt<'_>,
        proven_owners: std::ops::Range<usize>,
        check: &mut impl FnMut() -> Result<(), E>,
        mut visit: impl FnMut(usize, u8),
    ) -> Result<(), NodeReadError<E>> {
        let offsets = self
            .offset_scan_bytes()
            .map_err(|error| invalid(None, format!("offset scan: {error}")))?;
        for (block, slots) in offsets[8..].as_chunks::<8>().0.chunks(1024).enumerate() {
            check().map_err(NodeReadError::Control)?;
            let start = block * 1024;
            let prefix = proven_owners.start.saturating_sub(start).min(slots.len());
            let suffix = proven_owners.end.saturating_sub(start).min(slots.len());
            for (first, exterior) in [
                (start, &slots[..prefix]),
                (start + suffix, &slots[suffix..]),
            ] {
                for (index, raw) in exterior.iter().enumerate() {
                    let stored = u64::from_be_bytes(*raw);
                    if stored != 0 {
                        let id = (first + index) as NodeId;
                        let (ordinal, pos) = frames
                            .resolve_offset(self, id, stored)
                            .map_err(|error| decode_error(Some(id), error))?;
                        visit(pos, frames.tags[ordinal]);
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_checked_frame<E>(
        &self,
        frame: &[u8],
        ordinal: usize,
        id: Option<u32>,
        frames: &FrameAttempt<'_>,
        check: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), NodeReadError<E>> {
        // This proof is stronger than reference-target framing: it includes this
        // record's string IDs and one-hop reference checks. It does not certify
        // occurrence inventory, layout eligibility, or a complete kind domain.
        if frames.semantic_proven(ordinal) {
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
        if let Err(error) = &result {
            frames.check_extent(self, ordinal, error, &control);
        }
        if let Some(error) = control.error.into_inner() {
            return Err(NodeReadError::Control(error));
        }
        result.map_err(|e| decode_error(id, e))?;
        // Full validation proves framing too; publish both states atomically.
        frames.proofs[ordinal / 32].fetch_or(3u64 << (2 * (ordinal % 32)), Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod owner_id_tests {
    use super::*;
    use crate::node::TAG_INT_CONSTANT;

    #[test]
    fn dense_starts_reuse_retained_offsets_with_aliases_and_decline_replacements() {
        for (replacement, alias, extra_slot) in [
            (false, false, false),
            (false, true, false),
            (false, false, true),
            (true, true, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph");
            let json = serde_json::json!({"version":1,"methods":[],"nodes":[
                {"id":0,"kind":"IntConstant","value":10},
                {"id":1,"kind":"IntConstant","value":20},
                {"id":2,"kind":"IntConstant","value":30}],"edges":[]});
            crate::interchange::import_json(json.to_string().as_bytes(), &path).unwrap();
            let index = path.join("graph.nodeindex");
            let mut bytes = std::fs::read(&index).unwrap();
            let mut starts = Vec::new();
            for (i, entry) in bytes[8..].as_chunks_mut::<13>().0.iter_mut().enumerate() {
                entry[..4].copy_from_slice(&(i as u32 + 1).to_be_bytes());
                starts.push(u64::from_be_bytes(entry[5..].try_into().unwrap()));
            }
            std::fs::write(index, bytes).unwrap();
            let offset_path = path.join("graph.nodeoffsets");
            let mut offsets = std::fs::read(&offset_path).unwrap()[..4].to_vec();
            let capacity = 4 + i32::from(extra_slot);
            offsets.extend(capacity.to_be_bytes());
            // Alias 0 and absent slot 4 lie outside the dense owner interval.
            for pos in [
                if alias { starts[1] + 1 } else { 0 },
                starts[usize::from(replacement)] + 1,
                starts[1] + 1,
                starts[2] + 1,
            ] {
                offsets.extend(pos.to_be_bytes());
            }
            if extra_slot {
                offsets.extend(0u64.to_be_bytes());
            }
            std::fs::write(offset_path, offsets).unwrap();
            crate::manifest::GraphManifest::write_dir(&path).unwrap();
            let graph = Graph::load(&path).unwrap();
            let mut polls = 0;
            let probe = PhysicalFrames::from_index::<false, _>(&graph, &mut || {
                polls += 1;
                Ok::<(), ()>(())
            })
            .unwrap()
            .unwrap();
            assert_eq!(
                matches!(probe.starts, FrameStarts::DenseOffsets { .. }),
                !replacement
            );
            assert_eq!(
                probe.starts.iter().collect::<Vec<_>>(),
                starts.iter().map(|&v| v as usize).collect::<Vec<_>>()
            );
            if let FrameStarts::DenseOffsets { bytes, .. } = &probe.starts {
                assert_eq!(bytes[8..].as_ptr(), graph.checked_offsets().as_ptr());
            }
            let mut seen = 0;
            assert!(matches!(
                PhysicalFrames::from_index::<false, _>(&graph, &mut || {
                    seen += 1;
                    if seen == polls {
                        Err("final stop")
                    } else {
                        Ok(())
                    }
                }),
                Err(NodeReadError::Control("final stop"))
            ));
            assert!(graph.published_frames().is_none());
            let ok = || Ok::<(), ()>(());
            let frames = graph.checked_frames(&mut { ok }).unwrap();
            assert_eq!(
                matches!(frames.starts, FrameStarts::DenseOffsets { .. }),
                !replacement
            );
            let attempt = FrameAttempt {
                frames,
                disputed: Cell::new(None),
            };
            let fully_covered = !replacement && !alias && !extra_slot;
            assert_eq!(frames.starts.covers_lookup_domain(), fully_covered);
            if fully_covered {
                assert!(matches!(
                    graph.require_lookup_boundaries(&attempt, &mut || Err("final stop")),
                    Err(NodeReadError::Control("final stop"))
                ));
                assert!(!frames.lookup_boundaries_complete());
            }
            graph
                .require_lookup_boundaries(&attempt, &mut { ok })
                .unwrap();
            assert!(frames.lookup_boundaries_complete());
            let mut values = vec![(1, if replacement { 20 } else { 10 }), (2, 20), (3, 30)];
            if alias {
                values.push((0, 20));
            } else {
                assert!(graph.checked_node(0, ok).unwrap().is_none());
            }
            for (id, value) in values {
                let frame = attempt.frame(&graph, id).unwrap().unwrap();
                assert_eq!(frame[4], TAG_INT_CONSTANT);
                assert_eq!(i32::from_be_bytes(frame[5..9].try_into().unwrap()), value);
                assert!(graph.checked_node(id, ok).unwrap().is_some());
            }
            assert!(graph.checked_node(4, ok).unwrap().is_none());
        }
    }

    #[test]
    fn range_of_historical_owner_ids_borrows_tags_only_without_prefix_aliases() {
        for (alias, reordered, invalid_suffix) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("graph");
            let json = serde_json::json!({
                "version": 1, "methods": [], "edges": [], "nodes": [
                    {"id": 0, "kind": "IntConstant", "value": 10},
                    {"id": 1, "kind": "IntConstant", "value": 20}
                ]
            });
            crate::interchange::import_json(json.to_string().as_bytes(), &path).unwrap();
            // Interchange writes only zero-based IDs. Recreate a historical
            // physical owner range and its corresponding type postings.
            let index_path = path.join("graph.nodeindex");
            let mut index = std::fs::read(&index_path).unwrap();
            for (ordinal, row) in index[8..].as_chunks_mut::<13>().0.iter_mut().enumerate() {
                row[..4].copy_from_slice(&(2 + ordinal as u32).to_be_bytes());
            }
            std::fs::write(index_path, index).unwrap();
            let type_index_path = path.join("graph.typeindex");
            let mut type_index = std::fs::read(&type_index_path).unwrap();
            let postings = type_index.len() - 8;
            let first = if reordered { 3u32 } else { 2 };
            let last = if reordered { 2u32 } else { 3 };
            type_index[postings..postings + 4].copy_from_slice(&first.to_be_bytes());
            type_index[postings + 4..].copy_from_slice(&last.to_be_bytes());
            std::fs::write(type_index_path, type_index).unwrap();
            let offsets_path = path.join("graph.nodeoffsets");
            let mut offsets = std::fs::read(&offsets_path).unwrap();
            offsets[4..8].copy_from_slice(&4u32.to_be_bytes());
            offsets.splice(8..8, [0u8; 16]);
            if alias {
                offsets.copy_within(24..32, 8);
            }
            if invalid_suffix {
                offsets[4..8].copy_from_slice(&5u32.to_be_bytes());
                offsets.extend(2u64.to_be_bytes());
            }
            std::fs::write(offsets_path, offsets).unwrap();
            crate::manifest::GraphManifest::write_dir(&path).unwrap();
            let graph = Graph::load(&path).unwrap();
            let pass = || Ok::<_, ()>(());
            assert!(graph.proven_dense_posting_tags().is_none());
            if invalid_suffix {
                assert!(matches!(
                    graph.validate_occurrence_membership(None, pass),
                    Err(NodeReadError::Invalid { node: Some(4), .. })
                ));
                assert!(graph.proven_dense_posting_tags().is_none());
                continue;
            }
            graph.validate_occurrence_membership(None, pass).unwrap();
            assert_eq!(
                graph.proven_dense_posting_tags(),
                (!alias).then_some((2, &[TAG_INT_CONSTANT; 2][..]))
            );
            assert_eq!(
                graph.checked_candidate_kind(0, pass).unwrap(),
                alias.then_some(TAG_INT_CONSTANT)
            );
            assert_eq!(
                graph
                    .published_frames()
                    .unwrap()
                    .canonical
                    .load(Ordering::Acquire)
                    & inventory_domain_mask(None),
                if alias || reordered {
                    0
                } else {
                    inventory_domain_mask(None)
                }
            );
            if !alias && !reordered {
                let inventory = graph
                    .validate_traversal_inventory(None, || panic!("rechecked owner slot"), pass)
                    .unwrap();
                assert!(inventory.current_unique);
                assert_eq!(inventory.occurrences, 2);
                assert_eq!(graph.proven_node_domains(), 0);
            }
        }
    }

    #[test]
    fn dense_registration_resumes_after_an_excluded_frame() {
        use crate::node::TAG_STRING_CONSTANT;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("graph");
        let fixture = br#"{"version":1,"methods":[],"edges":[],"nodes":[
            {"id":0,"kind":"IntConstant","value":1},
            {"id":1,"kind":"StringConstant","value":"skip first"},
            {"id":2,"kind":"IntConstant","value":2}
        ]}"#;
        crate::interchange::import_json(fixture.as_slice(), &path).unwrap();
        let mut graph = Graph::load(&path).unwrap();
        let pass = || Ok::<_, ()>(());
        assert_eq!(
            graph
                .prepare_dense_registration_frames(1 << TAG_INT_CONSTANT, pass)
                .unwrap(),
            Some(0..3)
        );
        let frames = graph.published_frames().unwrap();
        assert!(frames.framing_proven(0));
        assert!(!frames.framing_proven(1));
        assert!(frames.framing_proven(2));
        assert_eq!(
            graph
                .prepare_dense_registration_frames(1 << TAG_STRING_CONSTANT, pass)
                .unwrap(),
            Some(0..3)
        );
        assert!(graph.published_frames().unwrap().framing_proven(1));
    }

    #[test]
    fn dense_registration_publishes_only_completed_frames_before_cancellation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("graph");
        let nodes: Vec<_> = (0..34)
            .map(|id| serde_json::json!({"id": id, "kind": "IntConstant", "value": id}))
            .collect();
        let fixture = serde_json::json!({"version":1,"methods":[],"edges":[],"nodes":nodes});
        crate::interchange::import_json(fixture.to_string().as_bytes(), &path).unwrap();
        let mut graph = Graph::load(&path).unwrap();
        let pass = || Ok::<(), &str>(());
        let tag_mask = 1 << TAG_INT_CONSTANT;
        graph.prepare_dense_registration_frames(0, pass).unwrap();
        graph.validate_node_record(33, pass).unwrap();
        let frames = graph.published_frames().unwrap();
        assert!(frames.semantic_proven(33));

        let mut without_frames = 0;
        graph
            .prepare_dense_registration_frames(0, || {
                without_frames += 1;
                Ok::<(), &str>(())
            })
            .unwrap();
        let mut calls = 0;
        let result = graph.prepare_dense_registration_frames(KNOWN_NODE_DOMAINS, || {
            calls += 1;
            // The empty pass has the same checks, plus its final checkpoint.
            // Stop on the third frame and on neither end of its proof word.
            if calls == without_frames + 2 {
                Err("stop at frame")
            } else {
                Ok(())
            }
        });
        assert!(matches!(
            result,
            Err(NodeReadError::Control("stop at frame"))
        ));
        let frames = graph.published_frames().unwrap();
        assert!(frames.framing_proven(0));
        assert!(frames.framing_proven(1));
        assert!((2..33).all(|ordinal| !frames.framing_proven(ordinal)));
        assert_eq!(graph.registered_framed_kind(0), None);

        assert_eq!(
            graph
                .prepare_dense_registration_frames(tag_mask, pass)
                .unwrap(),
            Some(0..34)
        );
        let frames = graph.published_frames().unwrap();
        assert!((0..34).all(|ordinal| frames.framing_proven(ordinal)));
        assert!(frames.semantic_proven(33));
        assert!((0..33).all(|ordinal| !frames.semantic_proven(ordinal)));
        assert_eq!(graph.registered_framed_kind(0), None);
        graph
            .prepare_dense_registration_frames(KNOWN_NODE_DOMAINS, pass)
            .unwrap();
        assert_eq!(graph.registered_framed_kind(0), Some(TAG_INT_CONSTANT));
    }

    #[test]
    fn dense_registration_requires_exact_ordered_postings_before_publication() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("graph");
        let nodes: Vec<_> = (0..1025)
            .map(|id| serde_json::json!({"id": id, "kind": "IntConstant", "value": id}))
            .collect();
        let fixture = serde_json::json!({"version":1,"methods":[],"edges":[],"nodes":nodes});
        crate::interchange::import_json(fixture.to_string().as_bytes(), &path).unwrap();
        let type_path = path.join("graph.typeindex");
        let original = std::fs::read(&type_path).unwrap();
        let count = u32::from_be_bytes(original[4..8].try_into().unwrap()) as usize;
        let record = (0..count)
            .map(|i| 8 + i * 13)
            .find(|&at| original[at] == TAG_INT_CONSTANT)
            .unwrap();
        let start =
            u64::from_be_bytes(original[record + 5..record + 13].try_into().unwrap()) as usize;
        let pass = || Ok::<(), &str>(());
        for cut in 3..=6 {
            let mut graph = Graph::load(&path).unwrap();
            let frames = graph.checked_frames(&mut { pass }).unwrap();
            assert!(frames.ordered_postings_match);
            assert!(graph.proven_dense_posting_tags().is_none());
            let mut polls = 0;
            let result = graph.prepare_dense_registration_frames(0, || {
                polls += 1;
                if polls == cut {
                    Err("stop before inventory")
                } else {
                    Ok(())
                }
            });
            assert!(matches!(
                result,
                Err(NodeReadError::Control("stop before inventory"))
            ));
            assert!(graph.proven_dense_posting_tags().is_none());
            assert_eq!(
                graph.prepare_dense_registration_frames(0, pass).unwrap(),
                Some(0..1025)
            );
            assert!(graph.proven_dense_posting_tags().is_some());
        }
        let mut missing = original.clone();
        missing[record + 1..record + 5].copy_from_slice(&1024u32.to_be_bytes());
        let mut duplicate = original.clone();
        duplicate[start + 4..start + 8].copy_from_slice(&0u32.to_be_bytes());
        let mut reordered = original.clone();
        reordered[start..start + 4].copy_from_slice(&1u32.to_be_bytes());
        reordered[start + 4..start + 8].copy_from_slice(&0u32.to_be_bytes());
        let mut excess = original;
        excess[record + 1..record + 5].copy_from_slice(&1026u32.to_be_bytes());
        excess.extend_from_slice(&0u32.to_be_bytes());
        for bytes in [missing, duplicate, reordered, excess] {
            std::fs::write(&type_path, bytes).unwrap();
            crate::manifest::GraphManifest::write_dir(&path).unwrap();
            let mut graph = Graph::load(&path).unwrap();
            let frames = graph.checked_frames(&mut { pass }).unwrap();
            assert!(!frames.ordered_postings_match);
            assert_eq!(
                graph.prepare_dense_registration_frames(0, pass).unwrap(),
                None
            );
            assert!(graph.proven_dense_posting_tags().is_none());
            assert!(graph.checked_node(0, pass).unwrap().is_some());
        }
    }

    #[test]
    fn lookup_scan_polls_inside_proven_owner_interval() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("graph");
        let nodes: Vec<_> = (0..2049)
            .map(|id| serde_json::json!({"id": id, "kind": "IntConstant", "value": id}))
            .collect();
        let input = serde_json::json!({"version": 1, "methods": [], "edges": [], "nodes": nodes});
        crate::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
        let graph = Graph::load(&path).unwrap();
        let frames = graph.checked_frames(&mut || Ok::<_, &str>(())).unwrap();
        let attempt = FrameAttempt {
            frames,
            disputed: Cell::new(None),
        };
        let mut polls = 0;
        let result = graph.visit_lookup_targets(
            &attempt,
            0..2049,
            &mut || {
                polls += 1;
                if polls == 2 {
                    Err("stop in proven interval")
                } else {
                    Ok(())
                }
            },
            |_, _| panic!("visited a proven owner"),
        );
        assert!(matches!(
            result,
            Err(NodeReadError::Control("stop in proven interval"))
        ));
    }

    #[test]
    fn occurrence_owners_preserve_directory_identity_and_multiplicity() {
        for (owners, reordered, dense) in [
            ([7, 8, 9], false, true),
            ([u32::MAX - 2, u32::MAX - 1, u32::MAX], false, true),
            ([u32::MAX - 1, u32::MAX, 0], false, false),
            ([7, 8, 10], false, false),
            ([7, 8, 7], false, false),
            ([7, 8, 9], true, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph");
            let json = serde_json::json!({"version":1,"methods":[],"nodes":[
                {"id":0,"kind":"IntConstant","value":10},
                {"id":1,"kind":"IntConstant","value":20},
                {"id":2,"kind":"IntConstant","value":30}],"edges":[]});
            crate::interchange::import_json(json.to_string().as_bytes(), &path).unwrap();
            let index = path.join("graph.nodeindex");
            let mut bytes = std::fs::read(&index).unwrap();
            let (entries, tail) = bytes[8..].as_chunks_mut::<13>();
            assert!(tail.is_empty());
            for (entry, owner) in entries.iter_mut().zip(owners) {
                entry[..4].copy_from_slice(&owner.to_be_bytes());
            }
            if reordered {
                entries.swap(0, 2);
            }
            std::fs::write(&index, bytes).unwrap();
            let graph = Graph::load(&path).unwrap();
            let ok = || Ok::<(), ()>(());
            let frames = graph.checked_frames(&mut { ok }).unwrap();
            assert_eq!(matches!(frames.ids, OwnerIds::Contiguous { .. }), dense);
            assert!(matches!(frames.starts, FrameStarts::Owned(_)));
            assert_eq!(
                [frames.ids.at(0), frames.ids.at(1), frames.ids.at(2)],
                owners
            );
            // Lookup 1 names the second frame, while the directory owns the
            // occurrence count. Its advisory payload header still contains 1.
            assert_eq!(graph.checked_node(1, ok).unwrap().unwrap().id, 1);
            assert_eq!(
                graph
                    .occurrence_support(TAG_INT_CONSTANT, owners[0], ok)
                    .unwrap(),
                owners.iter().filter(|&&id| id == owners[0]).count()
            );
        }
    }
}
