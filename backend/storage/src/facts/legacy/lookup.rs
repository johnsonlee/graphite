//! Resolve a scoped legacy node reference without opening edge, declaration or resource projections.
use super::{
    read_ordinals, BoundBase, CallSiteOrdinals, Context, FactControl, FactError, FactRecord,
    GraphSource, LegacyDomain, Mutex, Pinned, StringTable, TAG_CALL_SITE_NODE,
};
use crate::{metadata_projection, node::projection};
use graphite_schema::NodeRef;
use std::sync::Arc;

/// A point lookup into one verified physical base. Returned identities remain scoped to that base.
pub trait NodeProjection {
    fn base_binding(&self) -> &str;
    fn lookup(
        &self,
        reference: &NodeRef,
        control: &dyn FactControl,
    ) -> Result<FactRecord, FactError>;
}

struct BoundNodes {
    scope: String,
    nodes: Arc<LegacyDomain>,
    strings: StringTable,
    metadata: (Pinned, [u8; 32]),
    ordinal_source: Option<(Pinned, [u8; 32])>,
    ordinals: Mutex<Option<Arc<CallSiteOrdinals>>>,
}

pub fn node_projection(
    source: &GraphSource,
    expected_base: &str,
    control: &dyn FactControl,
) -> Result<impl NodeProjection, FactError> {
    if matches!(source, GraphSource::Dir(_)) {
        return Err(FactError::Invalid(
            "node lookup needs a captured graph generation".into(),
        ));
    }
    let base = BoundBase::open_mode(source, true, control)?;
    if base.binding != expected_base {
        return Err(FactError::Integrity(
            "node projection base binding mismatch".into(),
        ));
    }
    let nodes = base.node_domain(control)?;
    let (source, digest) = base.projection.strings.expect("required graph.strings");
    let bytes = source.verified_copy(&digest, control)?;
    let strings = StringTable::from_verified_for_facts(&bytes, digest, control)?;
    control.checkpoint(0, 0)?;
    Ok(BoundNodes {
        scope: base.binding,
        nodes,
        strings,
        metadata: base.projection.metadata.expect("required graph.metadata"),
        ordinal_source: base.projection.ordinals,
        ordinals: Mutex::default(),
    })
}

impl BoundNodes {
    fn context<'a>(
        &'a self,
        ordinals: Option<&'a CallSiteOrdinals>,
        control: &'a dyn FactControl,
    ) -> Context<'a> {
        Context {
            scope: &self.scope,
            nodes: &self.nodes,
            strings: &self.strings,
            ordinals,
            control,
        }
    }

    fn ordinals(&self, control: &dyn FactControl) -> Result<Arc<CallSiteOrdinals>, FactError> {
        let mut cache = super::super::lock_controlled(&self.ordinals, control)?;
        if let Some(index) = &*cache {
            return Ok(index.clone());
        }
        // Verify the full framing before accepting a final GRB as the authoritative binding.
        // Arbitrary bytes at the end of a truncated fixed section cannot establish a binding.
        let (source, digest) = &self.metadata;
        let bytes = source.verified_copy(digest, control)?;
        let mut binding = None;
        let definition = metadata_projection::definitions()
            .iter()
            .find(|d| d.id.name == "CallSiteOrdinalsBinding")
            .expect("generated ordinal binding");
        metadata_projection::scan(
            &bytes,
            &self.context(None, control),
            Some(&definition.id),
            &mut |_| {
                binding = Some(bytes[bytes.len() - 32..].try_into().unwrap());
                Ok(())
            },
        )?;
        let index = Arc::new(read_ordinals(
            &self.nodes,
            self.ordinal_source.as_ref(),
            binding.as_ref(),
            control,
        )?);
        *cache = Some(index.clone());
        Ok(index)
    }
}

impl NodeProjection for BoundNodes {
    fn base_binding(&self) -> &str {
        &self.scope
    }

    fn lookup(
        &self,
        reference: &NodeRef,
        control: &dyn FactControl,
    ) -> Result<FactRecord, FactError> {
        control.checkpoint(1, 0)?;
        if reference.scope != self.scope {
            return Err(FactError::Invalid(
                "node reference is outside the selected base".into(),
            ));
        }
        let frame = self
            .nodes
            .checked_frame(reference.id, control)?
            .ok_or_else(|| {
                FactError::Integrity(format!("missing referenced node {}", reference.id))
            })?;
        let node =
            crate::Node::read_for_projection(frame, self.nodes.version(), reference.id, control)?;
        let ordinals = if node.tag() == TAG_CALL_SITE_NODE {
            Some(self.ordinals(control)?)
        } else {
            None
        };
        let row = projection::project(&node, &self.context(ordinals.as_deref(), control))?;
        control.checkpoint(0, 0)?;
        Ok(row)
    }
}
