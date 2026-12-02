//! Family counts come from the authoritative labels. Scanning proves their alignment
//! with the forward bitstream and the ownership of every comparison sidecar entry.
mod bv;
use super::{base::ProjectionSources, pinned::Pinned, FactControl, FactError};
use crate::{
    bvgraph::BvProperties,
    edge_projection,
    graph::{Edge, EdgeFamily},
    io::{check_header, MAGIC_COMPARISONS},
    metadata::{BranchComparison, ComparisonOp},
    node::projection::ProjectionContext,
    Bytes,
};
use graphite_schema::FactRecord;
use parking_lot::Mutex;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

fn invalid(message: impl Into<String>) -> FactError {
    FactError::Integrity(message.into())
}

type ComparisonIndex = HashMap<(u32, u32), BranchComparison>;
type Bound = (Pinned, [u8; 32]);
fn verified(source: &Bound, control: &dyn FactControl) -> Result<Bytes, FactError> {
    source.0.verified_copy(&source.1, control)
}

struct LazyBytes {
    source: Bound,
    cache: Mutex<Option<Bytes>>,
}
impl LazyBytes {
    fn get(&self, control: &dyn FactControl) -> Result<Bytes, FactError> {
        let mut cache = super::lock_controlled(&self.cache, control)?;
        if let Some(bytes) = cache.as_ref() {
            return Ok(bytes.clone());
        }
        let bytes = verified(&self.source, control)?;
        *cache = Some(bytes.clone());
        Ok(bytes)
    }
}

pub(super) struct Edges {
    pub bindings: SideBindings,
    props: BvProperties,
    counts: [u64; 5],
    graph: LazyBytes,
    labels: Bytes,
    version: u8,
    comparisons: Option<Bound>,
    comparison_cache: Mutex<Option<Arc<ComparisonIndex>>>,
}
impl Edges {
    pub fn open(
        source: &mut ProjectionSources,
        version: u8,
        capacity: usize,
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        let properties = source
            .properties
            .take()
            .expect("required forward.properties");
        if properties.0.len()? > graphite_schema::MAX_WIRE_BYTES as u64 {
            return Err(invalid("forward.properties is too large"));
        }
        let prop_bytes = verified(&properties, control)?;
        let (props, bindings) = properties_strict(&prop_bytes)?;
        if props.nodes != capacity {
            return Err(invalid(
                "forward graph node domain differs from node offset capacity",
            ));
        }
        let labels = verified(
            &source.labels.take().expect("required graph.labels"),
            control,
        )?;
        let mut counts = [0; 5];
        // The Rust interchange writer emits a single zero mmap placeholder for zero arcs.
        if labels.len() as u64 != props.arcs && !(props.arcs == 0 && *labels == [0]) {
            return Err(invalid("label count differs from declared arc count"));
        }
        for (i, &label) in labels.iter().take(props.arcs as usize).enumerate() {
            if i % 1024 == 0 {
                let n = (props.arcs - i as u64).min(1024);
                control.checkpoint(n, n)?;
            }
            counts[edge_projection::family_index(&Edge {
                from: 0,
                to: 0,
                label,
                v2: version <= 2,
            })?] += 1;
        }
        Ok(Self {
            bindings,
            props,
            counts,
            graph: LazyBytes {
                source: source.forward.take().expect("required forward.graph"),
                cache: Default::default(),
            },
            labels,
            version,
            comparisons: source.comparisons.take(),
            comparison_cache: Default::default(),
        })
    }
    pub fn counts(&self) -> &[u64; 5] {
        &self.counts
    }

    fn comparisons(&self, control: &dyn FactControl) -> Result<Arc<ComparisonIndex>, FactError> {
        let mut cache = super::lock_controlled(&self.comparison_cache, control)?;
        if let Some(index) = cache.as_ref() {
            return Ok(index.clone());
        }
        let mut map = HashMap::new();
        if let Some(source) = &self.comparisons {
            let raw = verified(source, control)?;
            let head = raw
                .get(..8)
                .ok_or_else(|| invalid("truncated graph.comparisons"))?;
            let version = check_header(
                i32::from_be_bytes(head[..4].try_into().unwrap()),
                MAGIC_COMPARISONS,
            )
            .ok_or_else(|| invalid("bad graph.comparisons magic"))?;
            if !(crate::io::MIN_READABLE_VERSION..=crate::io::CURRENT_FORMAT_VERSION)
                .contains(&version)
            {
                return Err(FactError::Unsupported(format!(
                    "graph.comparisons version {version}"
                )));
            }
            let count = usize::try_from(i32::from_be_bytes(head[4..].try_into().unwrap()))
                .map_err(|_| invalid("negative graph.comparisons count"))?;
            if count.checked_mul(16).and_then(|s| s.checked_add(8)) != Some(raw.len()) {
                return Err(invalid("bad graph.comparisons length"));
            }
            for chunk in raw[8..].as_chunks::<16>().0 {
                control.checkpoint(1, 16)?;
                let word = |at| u32::from_be_bytes(chunk[at..at + 4].try_into().unwrap());
                let pair = (word(0), word(4));
                let op = ComparisonOp::checked_from_ordinal(word(8) as i32)
                    .ok_or_else(|| invalid("unknown comparison operator"))?;
                if map
                    .insert(
                        pair,
                        BranchComparison {
                            op,
                            comparand: word(12),
                        },
                    )
                    .is_some()
                {
                    return Err(invalid("duplicate graph.comparisons key"));
                }
            }
        }
        let map = Arc::new(map);
        *cache = Some(map.clone());
        Ok(map)
    }

    pub fn walk(
        &self,
        select: Option<usize>,
        cx: &impl ProjectionContext,
        control: &dyn FactControl,
        mut visit: impl FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        let data = self.graph.get(control)?;
        let comparisons = self.comparisons(control)?;
        let mut seen = HashSet::new();
        let mut count = 0;
        bv::walk(&data, &self.props, control, |from, to, index| {
            control.checkpoint(1, 1)?;
            let edge = Edge {
                from,
                to,
                label: self.labels[index as usize],
                v2: self.version <= 2,
            };
            let family = edge_projection::family_index(&edge)?;
            let comparison = comparisons
                .get(&(from, to))
                .filter(|_| family == EdgeFamily::ControlFlow as usize)
                .copied();
            if comparison.is_some() && !seen.insert((from, to)) {
                return Err(invalid(
                    "comparison cannot identify a unique control-flow arc",
                ));
            }
            if select.is_none_or(|i| i == family) {
                visit(&edge_projection::project(&edge, index, comparison, cx)?)?;
                count += 1;
            } else {
                cx.require_node(from)?;
                cx.require_node(to)?;
                if let Some(comp) = comparison {
                    cx.require_node(comp.comparand)?;
                }
            }
            Ok(())
        })?;
        if seen.len() != comparisons.len() {
            return Err(invalid("orphan comparison without a control-flow arc"));
        }
        Ok(count)
    }
}

pub(super) struct SideBindings {
    pub layout: Option<[u8; 32]>,
    pub completeness: Option<[u8; 32]>,
    pub types: Option<[u8; 32]>,
}
fn properties_strict(data: &[u8]) -> Result<(BvProperties, SideBindings), FactError> {
    let text =
        std::str::from_utf8(data).map_err(|_| invalid("invalid forward.properties UTF-8"))?;
    let mut props = HashMap::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with(['#', '!']))
    {
        let (key, value) = line
            .split_once('=')
            .or_else(|| line.split_once(':'))
            .ok_or_else(|| invalid("malformed forward.properties"))?;
        if props.insert(key.trim(), value.trim()).is_some() {
            return Err(invalid("duplicate forward.properties key"));
        }
    }
    if props.get("graphclass") != Some(&"it.unimi.dsi.webgraph.BVGraph")
        || props.get("version") != Some(&"0")
    {
        return Err(FactError::Unsupported(
            "unknown forward graph codec/version".into(),
        ));
    }
    if props
        .get("nodes")
        .and_then(|s| s.parse::<u32>().ok())
        .is_none()
        || props
            .get("arcs")
            .and_then(|s| s.parse::<usize>().ok())
            .is_none()
    {
        return Err(invalid("invalid nodes/arcs in forward.properties"));
    }
    if let Some(k) = props.get("zetak") {
        if !k.parse::<u32>().is_ok_and(|v| (1..=63).contains(&v)) {
            return Err(invalid("invalid zetak"));
        }
    }
    if let Some(flags) = props.get("compressionflags") {
        let mut fields = HashSet::new();
        for flag in flags.split('|').map(str::trim).filter(|s| !s.is_empty()) {
            let (field, _) = flag
                .rsplit_once('_')
                .ok_or_else(|| invalid("invalid BV compression flag"))?;
            if !matches!(
                field,
                "OUTDEGREES"
                    | "REFERENCES"
                    | "BLOCKS"
                    | "BLOCK_COUNT"
                    | "INTERVALS"
                    | "RESIDUALS"
                    | "OFFSETS"
            ) || !fields.insert(field)
            {
                return Err(FactError::Unsupported(format!(
                    "invalid or repeated compression flag {flag}"
                )));
            }
        }
    }
    let digest = |key: &str| -> Result<Option<[u8; 32]>, FactError> {
        let Some(s) = props.get(key) else {
            return Ok(None);
        };
        if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid(format!("invalid {key} digest")));
        }
        let mut out = [0; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
        }
        Ok(Some(out))
    };
    let bindings = SideBindings {
        types: digest("graphite.declaredTypes.sha256")?,
        layout: digest("graphite.nodeLayout.sha256")?,
        completeness: digest("graphite.completeness.sha256")?,
    };
    Ok((
        BvProperties::parse(text).map_err(|e| invalid(e.to_string()))?,
        bindings,
    ))
}
#[cfg(test)]
mod tests;
