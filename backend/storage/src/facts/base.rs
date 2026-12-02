use super::{pinned::Pinned, FactControl, FactError};
use crate::io::{check_header, MAGIC_NODEDATA, MAGIC_NODEOFFSETS};
use crate::GraphSource;
use sha2::{Digest, Sha256};

// Versioned, lexical-order inventory. nodeoffsets binds the public local-ID
// domain. typeindex, backward adjacency, text indexes and summaries are caches.
const COMPONENTS: &[(&str, bool)] = &[
    ("forward.graph", true),
    ("forward.properties", true),
    ("graph.branchdefs", false),
    ("graph.callsite-ordinals", false),
    ("graph.comparisons", false),
    ("graph.completeness", false),
    ("graph.labels", true),
    ("graph.metadata", true),
    ("graph.nodedata", true),
    ("graph.nodeoffsets", false),
    ("graph.resources", false),
    ("graph.strings", true),
    ("graph.types", false),
];
pub(super) struct BoundBase {
    pub binding: String,
    domain: parking_lot::Mutex<Option<std::sync::Arc<LegacyDomain>>>,
    nodes: (Pinned, [u8; 32]),
    offsets: Option<(Pinned, [u8; 32])>,
    pub projection: ProjectionSources,
}
#[derive(Default)]
pub(super) struct ProjectionSources {
    pub completeness: Option<(Pinned, [u8; 32])>,
    pub types: Option<(Pinned, [u8; 32])>,
    pub resources: Option<(Pinned, [u8; 32])>,
    pub branchdefs: Option<(Pinned, [u8; 32])>,
    pub strings: Option<(Pinned, [u8; 32])>,
    pub ordinals: Option<(Pinned, [u8; 32])>,
    pub forward: Option<(Pinned, [u8; 32])>,
    pub properties: Option<(Pinned, [u8; 32])>,
    pub labels: Option<(Pinned, [u8; 32])>,
    pub comparisons: Option<(Pinned, [u8; 32])>,
    pub metadata: Option<(Pinned, [u8; 32])>,
}
impl BoundBase {
    pub fn open(src: &GraphSource) -> Result<Self, FactError> {
        Self::open_mode(src, false, &())
    }
    pub fn open_mode(
        src: &GraphSource,
        project: bool,
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        control.checkpoint(0, 0)?;
        // Select the digest domain from a single captured offset entry. Hash the
        // original bytes/presence; the private reconstructed index is never an input.
        let mut offset_entry = Pinned::open(src, "graph.nodeoffsets")?;
        let historical = offset_entry.is_none();
        let mut hash = Sha256::new();
        hash.update(if historical {
            b"graphite.fact-base.v2\0"
        } else {
            b"graphite.fact-base.v1\0"
        });
        let (mut nodes, mut offsets) = (None, None);
        let mut projection = ProjectionSources::default();
        let manifest = match src {
            GraphSource::Dir(_) | GraphSource::CapturedDirectory(_) => None,
            GraphSource::Container(c) => c.fact_manifest(control)?,
        };
        for &(name, required) in COMPONENTS {
            hash.update((name.len() as u32).to_be_bytes());
            hash.update(name.as_bytes());
            let entry = if name == "graph.nodeoffsets" {
                offset_entry.take()
            } else {
                Pinned::open(src, name)?
            };
            let Some(entry) = entry else {
                if required
                    || manifest
                        .as_ref()
                        .is_some_and(|m| m.entries.contains_key(name))
                {
                    return Err(FactError::Integrity(format!(
                        "missing base component {name}"
                    )));
                }
                hash.update([0]);
                continue;
            };
            let (len, digest) = entry.digest(control)?;
            if let Some(m) = &manifest {
                if !m
                    .entries
                    .get(name)
                    .is_some_and(|entry| entry.size == len && entry.sha256 == super::hex(&digest))
                {
                    return Err(FactError::Integrity(format!(
                        "physical manifest mismatch for {name}"
                    )));
                }
            }
            hash.update([1]);
            hash.update(len.to_be_bytes());
            hash.update(digest);
            match name {
                "graph.completeness" if project => projection.completeness = Some((entry, digest)),
                "graph.types" if project => projection.types = Some((entry, digest)),
                "graph.resources" if project => projection.resources = Some((entry, digest)),
                "graph.branchdefs" if project => projection.branchdefs = Some((entry, digest)),
                "graph.nodedata" => nodes = Some((entry, digest)),
                "graph.nodeoffsets" => offsets = Some((entry, digest)),
                "graph.metadata" if project => projection.metadata = Some((entry, digest)),
                "forward.graph" if project => projection.forward = Some((entry, digest)),
                "forward.properties" if project || historical => {
                    projection.properties = Some((entry, digest))
                }
                "graph.labels" if project => projection.labels = Some((entry, digest)),
                "graph.comparisons" if project => projection.comparisons = Some((entry, digest)),
                "graph.strings" if project => projection.strings = Some((entry, digest)),
                "graph.callsite-ordinals" if project => projection.ordinals = Some((entry, digest)),
                _ => {}
            }
        }
        let nodes = nodes.expect("required nodedata");
        let domain = if historical {
            let properties = projection
                .properties
                .as_ref()
                .expect("required forward.properties");
            if properties.0.len()? > graphite_schema::MAX_WIRE_BYTES as u64 {
                return Err(FactError::Integrity(
                    "forward.properties is too large".into(),
                ));
            }
            let bytes = properties.0.verified_copy(&properties.1, control)?;
            let capacity = historical_capacity(&bytes)?;
            Some(std::sync::Arc::new(LegacyDomain::reconstruct(
                nodes.0.verified_copy(&nodes.1, control)?,
                capacity,
                control,
            )?))
        } else {
            None
        };
        if !project {
            projection = ProjectionSources::default();
        }
        Ok(Self {
            binding: format!("sha256:{}", super::hex(&hash.finalize())),
            domain: parking_lot::Mutex::new(domain),
            projection,
            nodes,
            offsets,
        })
    }
    pub fn node_digest(&self) -> [u8; 32] {
        self.nodes.1
    }
    pub fn node_domain(
        &self,
        control: &dyn FactControl,
    ) -> Result<std::sync::Arc<LegacyDomain>, FactError> {
        let mut cache = super::lock_controlled(&self.domain, control)?;
        if let Some(ready) = cache.as_ref() {
            return Ok(ready.clone());
        }
        let data = self.nodes.0.verified_copy(&self.nodes.1, control)?;
        let physical = self
            .offsets
            .as_ref()
            .expect("historical domain already prepared");
        let offsets = physical.0.verified_copy(&physical.1, control)?;
        let domain = std::sync::Arc::new(LegacyDomain::new(data, offsets, control)?);
        *cache = Some(domain.clone());
        Ok(domain)
    }
}

fn historical_capacity(bytes: &[u8]) -> Result<usize, FactError> {
    let invalid = || FactError::Integrity("missing, duplicated or invalid nodes property".into());
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let mut capacity = None;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.starts_with(['#', '!']))
    {
        let Some((key, value)) = line.split_once('=').or_else(|| line.split_once(':')) else {
            continue;
        };
        if key.trim() != "nodes" {
            continue;
        }
        let value = value.trim();
        if capacity.is_some() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        capacity = Some(value.parse::<i32>().map_err(|_| invalid())? as usize);
    }
    capacity.ok_or_else(invalid)
}
fn private_map(length: usize) -> Result<memmap2::MmapMut, FactError> {
    let file = tempfile::tempfile()?;
    file.set_len(length as u64)?;
    // SAFETY: the anonymous file has no other writers. The mapping owns its lifetime.
    Ok(unsafe { memmap2::MmapMut::map_mut(&file)? })
}

fn header(bytes: &[u8], magic: i32) -> Result<(u8, usize), FactError> {
    let invalid = || FactError::Integrity("invalid legacy node domain header".into());
    let head = bytes.get(..8).ok_or_else(invalid)?;
    let version = check_header(i32::from_be_bytes(head[..4].try_into().unwrap()), magic)
        .filter(|v| {
            (crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION).contains(v)
        })
        .ok_or_else(invalid)?;
    let count = i32::from_be_bytes(head[4..].try_into().unwrap())
        .try_into()
        .map_err(|_| invalid())?;
    Ok((version, count))
}

pub(super) struct LegacyDomain {
    data: crate::Bytes,
    offsets: crate::Bytes,
    version: u8,
    starts: memmap2::Mmap,
    counts: [u64; crate::node::TAG_COUNT],
    unknown_tag: Option<u8>,
}

impl LegacyDomain {
    fn new(
        data: crate::Bytes,
        offsets: crate::Bytes,
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        let (version, count) = header(&data, MAGIC_NODEDATA)?;
        let (_, capacity) = header(&offsets, MAGIC_NODEOFFSETS)?;
        if capacity.checked_mul(8).and_then(|v| v.checked_add(8)) != Some(offsets.len()) {
            return Err(FactError::Integrity("node offset capacity mismatch".into()));
        }
        // One start bit per data byte, file-backed, shared only by explicit fact
        // operations. Physical record order is independent of sparse numeric IDs.
        let mut starts = private_map(data.len().div_ceil(8))?;
        let mut seen = 0;
        let mut counts = [0; crate::node::TAG_COUNT];
        let mut unknown_tag = None;
        for (id, raw) in offsets[8..].as_chunks::<8>().0.iter().enumerate() {
            if id % 1024 == 0 {
                let work = (capacity - id).min(1024) as u64;
                control.checkpoint(work, work * 8)?;
            }
            let stored = u64::from_be_bytes(*raw);
            if stored == 0 {
                continue;
            }
            let at = usize::try_from(stored - 1)
                .map_err(|_| FactError::Integrity("node offset out of range".into()))?;
            if at < 8
                || at > data.len().saturating_sub(5)
                || u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize != id
            {
                return Err(FactError::Integrity(format!(
                    "node offset does not identify node {id}"
                )));
            }
            starts[at / 8] |= 1 << (at % 8);
            let tag = data[at + 4];
            if let Some(n) = counts.get_mut(usize::from(tag)) {
                *n += 1;
            } else {
                unknown_tag = Some(tag);
            }
            seen += 1;
        }
        if count != seen || (seen == 0 && data.len() != 8) || (seen > 0 && starts[1] & 1 == 0) {
            return Err(FactError::Integrity(
                "node record count or initial offset disagrees with index".into(),
            ));
        }
        Ok(Self {
            data,
            offsets,
            version,
            starts: starts.make_read_only()?,
            counts,
            unknown_tag,
        })
    }
    fn reconstruct(
        data: crate::Bytes,
        capacity: usize,
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        let (version, _) = header(&data, MAGIC_NODEDATA)?;
        let mut starts = private_map(data.len().div_ceil(8))?;
        let mut counts = [0; crate::node::TAG_COUNT];
        let offsets =
            crate::node::offsets::recover(&data, version, capacity, control, |pos, tag| {
                starts[pos / 8] |= 1 << (pos % 8);
                counts[usize::from(tag)] += 1;
                Ok(())
            })?;
        Ok(Self {
            data,
            offsets,
            version,
            starts: starts.make_read_only()?,
            counts,
            unknown_tag: None,
        })
    }
    fn next_start(&self, pos: usize, control: &dyn FactControl) -> Result<usize, FactError> {
        let next = pos + 1;
        let byte = next / 8;
        let Some(&first) = self.starts.get(byte) else {
            return Ok(self.data.len());
        };
        let mask = first & (u8::MAX << (next % 8));
        if mask != 0 {
            return Ok(8 * byte + mask.trailing_zeros() as usize);
        }
        let mut offset = byte + 1;
        for block in self.starts[offset..].chunks(8192) {
            let n = block.iter().position(|&b| b != 0);
            control.checkpoint(1, n.map_or(block.len(), |i| i + 1) as u64)?;
            if let Some(i) = n {
                return Ok(8 * (offset + i) + block[i].trailing_zeros() as usize);
            }
            offset += block.len();
        }
        Ok(self.data.len())
    }
    pub fn capacity(&self) -> usize {
        (self.offsets.len() - 8) / 8
    }
    pub fn counts(&self) -> Result<&[u64; crate::node::TAG_COUNT], FactError> {
        if let Some(tag) = self.unknown_tag {
            return Err(FactError::Unsupported(format!(
                "unrecognized legacy node tag {tag}"
            )));
        }
        Ok(&self.counts)
    }
    pub fn version(&self) -> u8 {
        self.version
    }

    pub fn checked_frame(
        &self,
        id: u32,
        control: &dyn FactControl,
    ) -> Result<Option<&[u8]>, FactError> {
        control.checkpoint(1, 8)?;
        let Some(i) = (id as usize).checked_mul(8).and_then(|n| n.checked_add(8)) else {
            return Ok(None);
        };
        let Some(raw) = self.offsets.get(i..).and_then(|s| s.get(..8)) else {
            return Ok(None);
        };
        let Some(pos) = u64::from_be_bytes(raw.try_into().unwrap()).checked_sub(1) else {
            return Ok(None);
        };
        let pos = pos as usize;
        let frame = &self.data[pos..self.next_start(pos, control)?];
        control.checkpoint(1, frame.len() as u64)?;
        crate::Node::validate_controlled(frame, self.version, id, control)?;
        Ok(Some(frame))
    }
    pub fn contains(&self, id: u32, control: &dyn FactControl) -> Result<bool, FactError> {
        Ok(self.checked_frame(id, control)?.is_some())
    }

    /// Ascending physical position, independent of holes and ID ordering.
    pub fn visit_nodes(
        &self,
        tag: Option<u8>,
        control: &dyn FactControl,
        mut visit: impl FnMut(crate::Node) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        let mut pos = 8;
        let mut count = 0;
        while pos < self.data.len() {
            let end = self.next_start(pos, control)?;
            let frame = &self.data[pos..end];
            if frame.len() < 5 {
                return Err(FactError::Integrity(format!(
                    "overlapping legacy frames at offset {pos}"
                )));
            }
            let id = u32::from_be_bytes(frame[..4].try_into().unwrap());
            let actual = frame[4];
            if usize::from(actual) >= crate::node::TAG_COUNT {
                return Err(FactError::Unsupported(format!(
                    "unrecognized legacy node tag {actual} at ID {id}"
                )));
            }
            control.checkpoint(
                1,
                if tag.is_none_or(|t| t == actual) {
                    frame.len() as u64
                } else {
                    5
                },
            )?;
            if tag.is_none_or(|selected| selected == actual) {
                visit(crate::Node::read_for_projection(
                    frame,
                    self.version,
                    id,
                    control,
                )?)?;
                count += 1;
            }
            pos = end;
        }
        control.checkpoint(0, 0)?;
        Ok(count)
    }
}
