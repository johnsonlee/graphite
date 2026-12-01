//! A typed view of physical legacy node records, keyed by their immutable base.
use super::{
    base::{BoundBase, LegacyDomain},
    pinned::Pinned,
    DatasetSpec, FactControl, FactError, FactInventory, FamilySpec,
};
use crate::{
    metadata_projection,
    node::{projection, CallSiteOrdinals, NodeId, StrId, TAG_CALL_SITE_NODE},
    strings::StringTable,
    GraphSource,
};
use graphite_schema::{DefinitionId, FactRecord, Registry, SchemaRegistry};
use parking_lot::Mutex;
use std::sync::Arc;

mod body_coverage;
pub use body_coverage::{method_body_rule, BodyCoverage, MethodBodyRule};
mod lookup;
pub use lookup::{node_projection, NodeProjection};

pub struct LegacyFactStore {
    spec: DatasetSpec,
    registry: Registry,
    nodes: Arc<LegacyDomain>,
    edges: super::edges::Edges,
    strings: StringTable,
    ordinal_source: Option<(Pinned, [u8; 32])>,
    sidecars: super::sidecars::Sidecars,
    metadata: crate::Bytes,
    ordinal_binding: Option<[u8; 32]>,
    ordinals: Mutex<Option<Arc<CallSiteOrdinals>>>,
}

impl LegacyFactStore {
    pub fn open(src: &GraphSource) -> Result<Self, FactError> {
        Self::open_controlled(src, &())
    }
    pub fn open_controlled(
        src: &GraphSource,
        control: &dyn FactControl,
    ) -> Result<Self, FactError> {
        src.with_flat_source(|flat| Self::open_flat(flat, control))
    }
    fn open_flat(src: &GraphSource, control: &dyn FactControl) -> Result<Self, FactError> {
        let mut base = BoundBase::open_mode(src, true, control)?;
        let nodes = base.node_domain(control)?;
        let node_digest = base.node_digest();
        let edges = super::edges::Edges::open(
            &mut base.projection,
            nodes.version(),
            nodes.capacity(),
            control,
        )?;
        let (source, digest) = base.projection.strings.expect("graph.strings is required");
        let bytes = source.verified_copy(&digest, control)?;
        let strings = StringTable::from_verified_for_facts(&bytes, digest, control)?;
        let (source, digest) = base
            .projection
            .metadata
            .expect("graph.metadata is required");
        let metadata_digest = digest;
        let metadata = source.verified_copy(&digest, control)?;
        let cx = Context {
            scope: &base.binding,
            nodes: &nodes,
            strings: &strings,
            ordinals: None,
            control,
        };
        let mut ordinal_binding = None;
        let mut branch_binding = None;
        let metadata_counts = metadata_projection::scan(&metadata, &cx, None, &mut |row| {
            if row.reference.definition.name == "BranchDefinitionsBinding" {
                let graphite_schema::Value::Opaque(digest) = &row.roles["digest"] else {
                    unreachable!("generated digest field")
                };
                branch_binding = Some(digest.text.clone());
            }
            if row.reference.definition.name == "CallSiteOrdinalsBinding" {
                // The strict scanner accepts GRB only as the final, fixed-size trailer.
                ordinal_binding = Some(metadata[metadata.len() - 32..].try_into().unwrap());
            }
            Ok(())
        })?;
        let copy = |entry: Option<(Pinned, [u8; 32])>| {
            entry
                .map(|(file, digest)| file.verified_copy(&digest, control))
                .transpose()
        };
        let scope_index = metadata_projection::definitions()
            .iter()
            .position(|d| d.id.name == "BranchScope")
            .expect("branch scope definition");
        let types = super::sidecars::types::Types::open(
            base.projection.types.as_ref(),
            edges.bindings.types,
            metadata_digest,
            &strings,
            control,
        )?;
        let completeness = super::sidecars::completeness::Evidence::open(
            base.projection.completeness.as_ref(),
            &edges.bindings,
            node_digest,
            control,
        )?;
        let sidecars = super::sidecars::Sidecars::open(
            (base.projection.completeness.is_some(), completeness),
            (base.projection.types.is_some(), types),
            copy(base.projection.resources)?,
            copy(base.projection.branchdefs)?,
            branch_binding.as_deref(),
            metadata_counts[scope_index],
            &nodes,
            control,
        )?;
        let side_counts = sidecars.counts(&base.binding, &nodes, control)?;
        let families = projection::definitions()
            .iter()
            .cloned()
            .zip(nodes.counts()?)
            .chain(
                crate::edge_projection::definitions()
                    .iter()
                    .cloned()
                    .zip(edges.counts()),
            )
            .chain(
                metadata_projection::definitions()
                    .iter()
                    .cloned()
                    .zip(&metadata_counts),
            )
            .chain(
                super::sidecars::definitions()
                    .iter()
                    .cloned()
                    .zip(&side_counts),
            )
            .map(|(definition, &count)| FamilySpec { definition, count })
            .collect();
        let spec = DatasetSpec {
            qualification: None,
            projections: Vec::new(),
            projection_applicability: Vec::new(),
            dependencies: Vec::new(),
            scope: base.binding.clone(),
            base_binding: base.binding,
            families,
            runs: Vec::new(),
            coverage: Vec::new(),
        };
        let registry = spec.validate()?;
        control.checkpoint(0, 0)?;
        Ok(Self {
            spec,
            registry,
            nodes,
            edges,
            strings,
            ordinal_source: base.projection.ordinals,
            metadata,
            sidecars,
            ordinal_binding,
            ordinals: Default::default(),
        })
    }

    fn context<'a>(
        &'a self,
        ordinals: Option<&'a CallSiteOrdinals>,
        control: &'a dyn FactControl,
    ) -> Context<'a> {
        Context {
            scope: &self.spec.scope,
            nodes: &self.nodes,
            strings: &self.strings,
            ordinals,
            control,
        }
    }

    fn load_ordinals(&self, control: &dyn FactControl) -> Result<Arc<CallSiteOrdinals>, FactError> {
        let mut cache = super::lock_controlled(&self.ordinals, control)?;
        if let Some(ready) = cache.as_ref() {
            return Ok(ready.clone());
        }
        let ready = Arc::new(read_ordinals(
            &self.nodes,
            self.ordinal_source.as_ref(),
            self.ordinal_binding.as_ref(),
            control,
        )?);
        *cache = Some(ready.clone());
        Ok(ready)
    }
    fn walk(
        &self,
        tag: Option<u8>,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        let ordinals = if tag.is_none_or(|selected| selected == TAG_CALL_SITE_NODE) {
            Some(self.load_ordinals(control)?)
        } else {
            None
        };
        let context = self.context(ordinals.as_deref(), control);
        self.nodes.visit_nodes(tag, control, |node| {
            visit(&projection::project(&node, &context)?)
        })
    }
}

fn require_call_site(
    nodes: &LegacyDomain,
    id: NodeId,
    control: &dyn FactControl,
) -> Result<(), FactError> {
    if nodes
        .checked_frame(id, control)?
        .is_none_or(|frame| frame[4] != TAG_CALL_SITE_NODE)
    {
        return Err(FactError::Integrity(format!(
            "ordinal sidecar refers to absent or non-call-site node {id}"
        )));
    }
    Ok(())
}
fn read_ordinals(
    nodes: &LegacyDomain,
    source: Option<&(Pinned, [u8; 32])>,
    binding: Option<&[u8; 32]>,
    control: &dyn FactControl,
) -> Result<CallSiteOrdinals, FactError> {
    match (source, binding) {
        (None, None) => Ok(CallSiteOrdinals::empty()),
        (Some((source, digest)), Some(binding)) => {
            let bytes = source.verified_copy(digest, control)?;
            let index = CallSiteOrdinals::parse_for_facts(bytes, binding, control)?;
            let mut previous = None;
            for (id, _) in index.ordinal_pairs() {
                if previous.is_some_and(|p| p >= id) {
                    return Err(FactError::Integrity(
                        "unordered or duplicate ordinal IDs".into(),
                    ));
                }
                require_call_site(nodes, id, control)?;
                previous = Some(id);
            }
            previous = None;
            for (id, origin) in index.origin_pairs() {
                if previous.is_some_and(|p| p >= id) || index.get(id).is_none_or(|n| n >= 0) {
                    return Err(FactError::Integrity(format!(
                        "invalid call-site origin for {id}"
                    )));
                }
                require_call_site(nodes, origin, control)?;
                previous = Some(id);
            }
            Ok(index)
        }
        _ => Err(FactError::Integrity(
            "call-site ordinal sidecar disagrees with metadata binding".into(),
        )),
    }
}

struct Context<'a> {
    scope: &'a str,
    control: &'a dyn FactControl,
    nodes: &'a LegacyDomain,
    strings: &'a StringTable,
    ordinals: Option<&'a CallSiteOrdinals>,
}
impl projection::ProjectionContext for Context<'_> {
    fn scope(&self) -> &str {
        self.scope
    }
    fn base_binding(&self) -> &str {
        self.scope
    }
    fn node_version(&self) -> u8 {
        self.nodes.version()
    }
    fn string(&self, id: StrId) -> Result<&str, FactError> {
        self.strings
            .strict_get(id as usize)
            .map_err(|e| FactError::Integrity(format!("invalid string {id}: {e}")))
    }
    fn require_node(&self, id: NodeId) -> Result<(), FactError> {
        if !self.nodes.contains(id, self.control)? {
            return Err(FactError::Integrity(format!(
                "missing referenced node {id}"
            )));
        }
        Ok(())
    }
    fn reserve(&self, elements: usize, bytes: usize) -> Result<(), FactError> {
        self.control.checkpoint(elements as u64, bytes as u64)
    }
    fn call_site_metadata(&self, id: NodeId) -> Result<(Option<i32>, Option<NodeId>), FactError> {
        let index = self
            .ordinals
            .ok_or_else(|| FactError::Integrity("call-site index unavailable".into()))?;
        Ok((index.get(id), index.origin(id)))
    }
}
impl FactInventory for LegacyFactStore {
    fn spec(&self) -> &DatasetSpec {
        &self.spec
    }
    fn registry(&self) -> &dyn SchemaRegistry {
        &self.registry
    }
    fn scan_controlled(
        &self,
        family: &DefinitionId,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        control.checkpoint(0, 0)?;
        let tag = self
            .spec
            .families
            .iter()
            .position(|f| f.definition.id == *family)
            .ok_or_else(|| FactError::Invalid(format!("unknown legacy family {family:?}")))?;
        let edge_start = crate::node::TAG_COUNT;
        let metadata_start = edge_start + crate::edge_projection::definitions().len();
        if tag < edge_start {
            let count = self.walk(Some(tag as u8), control, visit)?;
            control.checkpoint(0, 0)?;
            return Ok(count);
        }
        if tag < metadata_start {
            let count = self.edges.walk(
                Some(tag - edge_start),
                &self.context(None, control),
                control,
                visit,
            )?;
            control.checkpoint(0, 0)?;
            return Ok(count);
        }
        let side_start = metadata_start + metadata_projection::definitions().len();
        if tag >= side_start {
            return Ok(self.sidecars.scan(
                &self.spec.scope,
                Some(&family.name),
                &self.nodes,
                control,
                visit,
            )?[tag - side_start]);
        }
        let counts = metadata_projection::scan(
            &self.metadata,
            &self.context(None, control),
            Some(family),
            visit,
        )?;
        control.checkpoint(0, 0)?;
        Ok(counts[tag - metadata_start])
    }
    fn validate_all_controlled(&self, control: &dyn FactControl) -> Result<(), FactError> {
        self.walk(None, control, &mut |_| Ok(()))?;
        self.edges
            .walk(None, &self.context(None, control), control, |_| Ok(()))?;
        metadata_projection::scan(
            &self.metadata,
            &self.context(None, control),
            None,
            &mut |_| Ok(()),
        )?;
        self.sidecars.scan(
            &self.spec.scope,
            None,
            &self.nodes,
            control,
            &mut |_| Ok(()),
        )?;
        control.checkpoint(0, 0)
    }
}
