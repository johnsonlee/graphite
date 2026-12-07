//! Checked reads of required legacy node records and adjacency rows.
use super::Executor;
use crate::value::{NodeRef, SourceIdx, Value};
use crate::{CypherError, CypherResult};
use graphite_storage::node::NodeReadError;

/// Completed endpoint headers and frames for decoded CSR rows of one registered
/// generation. Completion requires a wildcard partition sweep or its preparation. The owner
/// pins the graph allocation, including its public forward and reverse buffers.
/// Callers may construct and share this opaque generation token. They cannot
/// supply their own validation behavior, set completion or bind it to another graph.
pub struct CheckedAdjacency {
    graph: std::sync::Arc<graphite_storage::Graph>,
    dense_outgoing: bool,
    complete: std::sync::atomic::AtomicU64,
    full_outgoing_slots: std::sync::OnceLock<Box<[super::partition::EdgeSlot]>>,
    call_site_class_pairs: std::sync::OnceLock<Box<[super::partition::CallSiteClassPair]>>,
}

const _: () = assert!(graphite_storage::node::TAG_COUNT * 2 <= u64::BITS as usize);

impl CheckedAdjacency {
    /// Prepare and rebind only an exclusively owned graph, before its registration is published.
    /// Callers cannot provide a mask or attach these proofs to a different graph allocation.
    pub fn prepare_registration(
        id: &str,
        mut graph: graphite_storage::Graph,
        cancel: Option<&std::sync::Arc<super::CancelToken>>,
    ) -> CypherResult<(std::sync::Arc<graphite_storage::Graph>, Self)> {
        let prepare = !super::optimizations_disabled() && !graph.forward.targets.is_empty();
        let dense = match cancel {
            // Synchronous startup has no caller token to poll.
            None if prepare => graph.check_dense_outgoing_registration(|| Ok(()), || Ok(()))?,
            // The alternate order has no evaluator work accounting. A token
            // with a local budget or any ancestor stays on the metered sweep.
            Some(cancel) if prepare && cancel.work.is_none() && cancel.parent.is_none() => {
                let mut poll = TraversalPoll::default();
                graph.check_dense_outgoing_registration(
                    || poll.fixed(cancel),
                    || cancel.integrity_checkpoint(),
                )?
            }
            _ => false,
        };
        let checkpoint = || cancel.map_or(Ok(()), |token| token.integrity_checkpoint());
        let mut graph = std::sync::Arc::new(graph);
        let mask = if dense {
            (0..graphite_storage::node::TAG_COUNT).fold(0, |mask, tag| mask | (1 << (tag * 2)))
        } else if prepare {
            let executor = Executor::single(id, graph.clone())
                .with_cancel(cancel.cloned().unwrap_or_default());
            match super::partition::prepare_outgoing_mask(&executor, 0) {
                Ok(mask) => mask,
                // Preserve registration of malformed graphs so checked queries report data errors.
                Err(CypherError::Integrity { .. } | CypherError::UnsupportedData { .. }) => 0,
                Err(error) => return Err(error),
            }
        } else {
            0
        };
        checkpoint()?;
        if !super::optimizations_disabled() {
            // The only temporary clone belonged to the executor scoped above.
            // Refuse rather than silently retaining authority if that lifecycle changes.
            std::sync::Arc::get_mut(&mut graph)
                .ok_or_else(|| {
                    CypherError::Runtime(
                        "prepared registration graph unexpectedly shared".to_owned(),
                    )
                })?
                .remap_prepared_backing()
                .map_err(|error| CypherError::Integrity {
                    graph: id.to_owned(),
                    node: None,
                    reason: error.to_string(),
                })?;
        }
        checkpoint()?;
        let owner = Self {
            dense_outgoing: dense,
            ..Self::new(graph.clone())
        };
        owner.publish(mask);
        Ok((graph, owner))
    }

    pub fn new(graph: std::sync::Arc<graphite_storage::Graph>) -> Self {
        Self {
            graph,
            dense_outgoing: false,
            complete: std::sync::atomic::AtomicU64::new(0),
            full_outgoing_slots: std::sync::OnceLock::new(),
            call_site_class_pairs: std::sync::OnceLock::new(),
        }
    }

    pub(super) fn full_outgoing_slots(&self) -> Option<&[super::partition::EdgeSlot]> {
        self.full_outgoing_slots.get().map(Box::as_ref)
    }

    pub(super) fn remember_full_outgoing_slots(
        &self,
        slots: Vec<super::partition::EdgeSlot>,
    ) -> &[super::partition::EdgeSlot] {
        self.full_outgoing_slots
            .get_or_init(|| slots.into_boxed_slice())
    }

    pub(super) fn call_site_class_pairs(&self) -> Option<&[super::partition::CallSiteClassPair]> {
        self.call_site_class_pairs.get().map(Box::as_ref)
    }

    pub(super) fn remember_call_site_class_pairs(
        &self,
        pairs: Box<[super::partition::CallSiteClassPair]>,
    ) -> &[super::partition::CallSiteClassPair] {
        // Concurrent cold requests can build independently. Only a complete
        // checked result is offered to this generation's single cache slot.
        self.call_site_class_pairs.get_or_init(|| pairs)
    }

    pub(super) fn observed(&self) -> u64 {
        self.complete.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn publish(&self, mask: u64) {
        self.complete
            .fetch_or(mask, std::sync::atomic::Ordering::Release);
    }
}

/// One clock cadence per source worker. These checkpoints never charge query work.
#[derive(Default)]
pub(super) struct TraversalPoll {
    steps: u32,
}

impl TraversalPoll {
    pub(super) fn fixed(&mut self, token: &super::CancelToken) -> CypherResult<()> {
        self.fixed_with_signal(token, || token.cancellation_signalled())
    }

    pub(super) fn fixed_without_parent(&mut self, token: &super::CancelToken) -> CypherResult<()> {
        debug_assert!(token.parent.is_none());
        self.fixed_with_signal(token, || token.is_cancelled())
    }

    #[inline]
    fn fixed_with_signal(
        &mut self,
        token: &super::CancelToken,
        signalled: impl FnOnce() -> bool,
    ) -> CypherResult<()> {
        let due = self.steps & 1023 == 0;
        self.steps = self.steps.wrapping_add(1);
        if due || signalled() {
            token.integrity_checkpoint()?;
        }
        Ok(())
    }
}

pub(super) fn read_error(graph: &str, error: NodeReadError<CypherError>) -> CypherError {
    match error {
        NodeReadError::Control(error) => error,
        NodeReadError::Invalid { node, reason } => CypherError::Integrity {
            graph: graph.into(),
            node,
            reason,
        },
        NodeReadError::Unsupported { node, reason } => CypherError::UnsupportedData {
            graph: graph.into(),
            node,
            reason,
        },
    }
}

impl super::Source {
    /// A missing CSR row is empty in the legacy reader. For a present row both
    /// parallel slices must cover the complete declared range before iteration.
    pub(super) fn checked_neighbors(
        &self,
        ex: &Executor,
        id: u32,
        incoming: bool,
    ) -> CypherResult<(&[u32], &[u8])> {
        ex.poll_fixed_read()?;
        let slices = self.neighbor_slices(id, incoming);
        if slices.is_err() {
            ex.cancel.integrity_checkpoint()?;
        }
        slices
    }

    #[inline(always)]
    pub(super) fn neighbor_slices(&self, id: u32, incoming: bool) -> CypherResult<(&[u32], &[u8])> {
        let csr = if incoming {
            &self.graph.backward
        } else {
            &self.graph.forward
        };
        let Some(pair) = csr
            .offsets
            .get(id as usize..)
            .and_then(|tail| tail.get(..2))
        else {
            return Ok((&[], &[]));
        };
        let range = pair[0] as usize..pair[1] as usize;
        csr.targets
            .get(range.clone())
            .zip(csr.labels.get(range))
            .ok_or_else(|| CypherError::Integrity {
                graph: self.id.to_string(),
                node: Some(id),
                reason: "invalid adjacency range".into(),
            })
    }

    pub(super) fn adjacent_edges(
        &self,
        ex: &Executor,
        id: u32,
        incoming: bool,
    ) -> CypherResult<impl Iterator<Item = graphite_storage::Edge> + '_> {
        let (targets, labels) = self.checked_neighbors(ex, id, incoming)?;
        let v2 = self.graph.node_version() < 3;
        Ok(targets
            .iter()
            .zip(labels)
            .map(move |(&other, &label)| graphite_storage::Edge {
                from: if incoming { other } else { id },
                to: if incoming { id } else { other },
                label,
                v2,
            }))
    }

    /// Check the actual bound record before a specialized reader interprets its fields.
    pub(super) fn checked_offset(&self, ex: &Executor, id: u32) -> CypherResult<usize> {
        let present =
            if ex.can_poll_fixed_reads() && self.graph.registered_framed_kind(id).is_some() {
                ex.poll_fixed_read()?;
                true
            } else {
                self.graph
                    .checked_endpoint_kind(
                        id,
                        || ex.poll_fixed_read(),
                        || ex.cancel.integrity_checkpoint(),
                    )
                    .map_err(|error| read_error(&self.id, error))?
                    .is_some()
            };
        if present {
            if let Some(offset) = self.graph.node_offset(id) {
                return Ok(offset);
            }
        }
        ex.cancel.integrity_checkpoint()?;
        Err(CypherError::Integrity {
            graph: self.id.to_string(),
            node: Some(id),
            reason: "type index names an absent node".into(),
        })
    }

    /// Callers scan the original posting list and check the deadline at bounded
    /// iteration intervals. On a fully framed source, read each exact registered
    /// slot directly while still observing signalled cancellation on every read.
    pub(super) fn column_scan_offsets<'a>(
        &'a self,
        ex: &'a Executor,
    ) -> impl FnMut(u32) -> CypherResult<usize> + 'a {
        let proved = ex.can_poll_fixed_reads() && self.graph.registered_postings_are_framed();
        let mut first = true;
        move |id| {
            if proved {
                if first || ex.cancel.is_cancelled() {
                    ex.cancel.integrity_checkpoint()?;
                    first = false;
                }
                if let Some(offset) = self.graph.node_offset(id) {
                    return Ok(offset);
                }
            }
            self.checked_offset(ex, id)
        }
    }

    pub(super) fn check_string(&self, ex: &Executor, node: u32, sid: u32) -> CypherResult<()> {
        if sid as usize >= self.graph.strings().len() {
            ex.cancel.integrity_checkpoint()?;
            return Err(CypherError::Integrity {
                graph: self.id.to_string(),
                node: Some(node),
                reason: format!("invalid string ID {sid}"),
            });
        }
        Ok(())
    }

    /// Prove the enumeration has neither lost nor invented occurrences. This
    /// does not read targets of ordinary direct postings; the consumer checks them.
    pub(super) fn membership(&self, ex: &Executor, tags: Option<&[u8]>) -> CypherResult<()> {
        self.graph
            .validate_occurrence_membership(tags, || ex.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&self.id, error))
    }

    /// Occurrence membership for a plan that needs a complete answer on this source.
    pub(super) fn inventory(
        &self,
        ex: &Executor,
        tags: Option<&[u8]>,
    ) -> CypherResult<graphite_storage::node::OccurrenceInventory> {
        let mut poll = TraversalPoll::default();
        self.graph
            .validate_traversal_inventory(
                tags,
                || poll.fixed(&ex.cancel),
                || ex.cancel.integrity_checkpoint(),
            )
            .map_err(|error| read_error(&self.id, error))
    }
}

impl Executor {
    pub(super) fn adjacency_owner(&self, source: SourceIdx) -> Option<&CheckedAdjacency> {
        self.adjacency
            .get(source as usize)
            .filter(|owner| {
                std::sync::Arc::ptr_eq(&owner.graph, &self.sources[source as usize].graph)
            })
            .map(AsRef::as_ref)
    }

    pub(super) fn proven_outgoing_origin(&self, node: NodeRef) -> bool {
        self.can_poll_fixed_reads()
            && self.adjacency_owner(node.source).is_some_and(|owner| {
                // Dense registration proves every forward target and the frame
                // of every present owner. An absent slot cannot serve as origin.
                owner.dense_outgoing && owner.graph.has_node(node.id)
            })
    }

    pub(super) fn proven_outgoing_source(&self, source: SourceIdx) -> bool {
        self.can_poll_fixed_reads()
            && self
                .adjacency_owner(source)
                .is_some_and(|owner| owner.dense_outgoing)
    }

    fn source_for_node(&self, node: NodeRef) -> CypherResult<&super::Source> {
        self.sources
            .get(node.source as usize)
            .ok_or_else(|| CypherError::Integrity {
                graph: format!("source:{}", node.source),
                node: Some(node.id),
                reason: "node source is outside this executor".into(),
            })
    }

    pub(super) fn checked_legacy_node(
        &self,
        node: NodeRef,
    ) -> CypherResult<Option<graphite_storage::Node>> {
        let source = self.source_for_node(node)?;
        source
            .graph
            .checked_node(node.id, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&source.id, error))
    }

    pub(super) fn check_selected_string(&self, node: NodeRef, sid: u32) -> CypherResult<()> {
        let source = self.source_for_node(node)?;
        if sid as usize >= source.graph.strings().len() {
            self.cancel.integrity_checkpoint()?;
            return Err(CypherError::Integrity {
                graph: source.id.to_string(),
                node: Some(node.id),
                reason: format!("invalid string ID {sid}"),
            });
        }
        Ok(())
    }

    pub(super) fn framed_for_access(&self, node: NodeRef) -> CypherResult<graphite_storage::Node> {
        let source = self.source_for_node(node)?;
        source
            .graph
            .framed_node(node.id, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&source.id, error))?
            .ok_or_else(|| self.missing_node_reference(node.source, node.id))
    }

    pub(super) fn selected_node(&self, node: NodeRef, key: &str) -> Option<graphite_storage::Node> {
        let result = (|| {
            let source = self.source_for_node(node)?;
            let record = source
                .graph
                .framed_node(node.id, || self.cancel.integrity_checkpoint())
                .map_err(|error| read_error(&source.id, error))?
                .ok_or_else(|| self.missing_node_reference(node.source, node.id))?;
            super::props::check_property(self, node, &record, key)?;
            Ok::<_, CypherError>(record)
        })();
        result.map_err(|error| self.note_access_failure(error)).ok()
    }

    /// Validate an explicit reference without materializing its node or properties.
    pub(super) fn validate_node_reference(&self, node: NodeRef) -> CypherResult<()> {
        let source = self.source_for_node(node)?;
        if source
            .graph
            .validate_node_record(node.id, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&source.id, error))?
        {
            Ok(())
        } else {
            Err(self.missing_node_reference(node.source, node.id))
        }
    }

    pub(super) fn candidate_kind(&self, node: NodeRef) -> CypherResult<u8> {
        if self.can_poll_fixed_reads() {
            if let Some(kind) = self.registered_framed_kind(node)? {
                return Ok(kind);
            }
            return self.traversal_candidate_kind(node, || self.poll_fixed_read());
        }
        let src = self.source_for_node(node)?;
        src.graph
            .checked_candidate_kind(node.id, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&src.id, error))?
            .ok_or_else(|| self.missing_node_reference(node.source, node.id))
    }

    pub(super) fn traversal_candidate_kind(
        &self,
        node: NodeRef,
        fixed: impl FnMut() -> CypherResult<()>,
    ) -> CypherResult<u8> {
        let src = self.source_for_node(node)?;
        src.graph
            .traversal_candidate_kind(node.id, fixed, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&src.id, error))?
            .ok_or_else(|| self.missing_node_reference(node.source, node.id))
    }

    pub(super) fn endpoint_kind(
        &self,
        node: NodeRef,
        fixed: impl FnMut() -> CypherResult<()>,
    ) -> CypherResult<u8> {
        let src = self.source_for_node(node)?;
        src.graph
            .checked_endpoint_kind(node.id, fixed, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&src.id, error))?
            .ok_or_else(|| self.missing_node_reference(node.source, node.id))
    }

    pub(super) fn reference_kind(&self, node: NodeRef) -> CypherResult<u8> {
        if self.can_poll_fixed_reads() {
            if let Some(kind) = self.registered_framed_kind(node)? {
                return Ok(kind);
            }
        }
        self.endpoint_kind(node, || self.poll_fixed_read())
    }

    fn registered_framed_kind(&self, node: NodeRef) -> CypherResult<Option<u8>> {
        let kind = self
            .source_for_node(node)?
            .graph
            .registered_framed_kind(node.id);
        if kind.is_some() {
            self.poll_fixed_read()?;
        }
        Ok(kind)
    }

    pub(super) fn can_poll_fixed_reads(&self) -> bool {
        let token = &self.cancel;
        token.deadline.is_some() && token.parent.is_none() && token.work.is_none()
    }

    fn poll_fixed_read(&self) -> CypherResult<()> {
        let token = &self.cancel;
        if !self.can_poll_fixed_reads() {
            return token.integrity_checkpoint();
        }
        // Fixed-size reads share one cadence for the request. This counter
        // controls deadline sampling and never charges evaluation work.
        let step = token
            .fixed_reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if step & 1023 == 0 || token.is_cancelled() {
            token.integrity_checkpoint()?;
        }
        Ok(())
    }

    pub(super) fn kind_for_access(&self, node: NodeRef) -> Option<u8> {
        self.reference_kind(node)
            .map_err(|error| self.note_access_failure(error))
            .ok()
    }

    pub(super) fn missing_node_reference(&self, source: u32, id: u32) -> CypherError {
        CypherError::Integrity {
            graph: self.sources[source as usize].id.to_string(),
            node: Some(id),
            reason: "explicit node reference has no record".into(),
        }
    }

    /// Called before publishing values that serialization may dereference, including
    /// values supplied by procedures rather than a MATCH scan.
    pub(super) fn validate_result_nodes(&self, value: &Value) -> CypherResult<()> {
        self.check_value_nodes(value, true)
    }

    pub(super) fn check_value_nodes(&self, value: &Value, materialize: bool) -> CypherResult<()> {
        if self.property_graph.is_some() {
            return Ok(());
        }
        match value {
            Value::Method(method) if materialize => {
                self.validate_method_read(*method, super::method_integrity::MethodRead::All)?;
            }
            Value::Node(node) => {
                if materialize {
                    self.validate_node_reference(*node)?;
                } else {
                    self.reference_kind(*node)?;
                }
            }
            Value::Rel(rel) if rel.property_id.is_none() => {
                for id in [rel.edge.from, rel.edge.to] {
                    self.reference_kind(NodeRef {
                        source: rel.source,
                        id,
                    })?;
                }
            }
            Value::Path(path) if path.property_path.is_none() => {
                for &id in &path.nodes {
                    self.check_value_nodes(
                        &Value::Node(NodeRef {
                            source: path.source,
                            id,
                        }),
                        materialize,
                    )?;
                }
            }
            Value::List(values) => {
                for value in values.iter() {
                    self.check_value_nodes(value, materialize)?;
                }
            }
            Value::Map(values) => {
                for value in values.values() {
                    self.check_value_nodes(value, materialize)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn note_access_failure(&self, error: CypherError) {
        let mut slot = self
            .access_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_none() {
            *slot = Some(error);
        }
    }

    /// Rendering can perform additional checked accesses. Call before publishing its body.
    pub fn check_access_failure(&self) -> CypherResult<()> {
        match self
            .access_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::NodeRef;
    use graphite_storage::{node::NodeKind, Graph};
    use std::sync::Arc;

    struct Saved(std::path::PathBuf);
    impl Drop for Saved {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn temporary_graph_path() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "graphite-integrity-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
        ))
    }

    fn empty() -> (Saved, Executor) {
        let path = temporary_graph_path();
        graphite_storage::interchange::import_json(
            &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
            &path,
        )
        .unwrap();
        let graph = Arc::new(graphite_storage::Graph::load(&path).unwrap());
        (Saved(path), Executor::single("empty", graph))
    }

    fn property_dependency_fixture(
        edit: impl FnOnce(&mut Vec<u8>, &mut Vec<u8>, &mut Vec<u8>),
    ) -> (Saved, Executor) {
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        graphite_storage::interchange::import_json(
            &br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"StringConstant","value":"retained"}],"edges":[]}"#[..],
            &saved.0,
        ).unwrap();
        let data_path = saved.0.join("graph.nodedata");
        let offsets_path = saved.0.join("graph.nodeoffsets");
        let index_path = saved.0.join("graph.nodeindex");
        let mut data = std::fs::read(&data_path).unwrap();
        let mut offsets = std::fs::read(&offsets_path).unwrap();
        let mut index = std::fs::read(&index_path).unwrap();
        edit(&mut data, &mut offsets, &mut index);
        std::fs::write(data_path, data).unwrap();
        std::fs::write(offsets_path, offsets).unwrap();
        std::fs::write(index_path, index).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&saved.0).unwrap();
        let graph = Arc::new(graphite_storage::Graph::load(&saved.0).unwrap());
        let mut ex = Executor::single("properties", graph);
        ex.params
            .insert("node".into(), Value::Node(NodeRef { source: 0, id: 0 }));
        (saved, ex)
    }

    #[test]
    fn fixed_property_applicability_keeps_common_declared_and_dynamic_keys() {
        use graphite_storage::node::{
            TAG_ANNOTATION_NODE, TAG_PARAMETER_NODE, TAG_STRING_CONSTANT,
        };
        for key in ["id", "type"] {
            assert!(super::super::props::property_may_exist(
                TAG_STRING_CONSTANT,
                key,
                false
            ));
        }
        for key in ["graphId", "elementId", "qualifiedId"] {
            assert!(!super::super::props::property_may_exist(
                TAG_STRING_CONSTANT,
                key,
                false
            ));
            assert!(super::super::props::property_may_exist(
                TAG_STRING_CONSTANT,
                key,
                true
            ));
        }
        for key in ["generic_type", "type_info"] {
            assert!(!super::super::props::property_may_exist(
                TAG_STRING_CONSTANT,
                key,
                false
            ));
            assert!(super::super::props::property_may_exist(
                TAG_PARAMETER_NODE,
                key,
                false
            ));
            assert!(super::super::props::property_may_exist(
                TAG_ANNOTATION_NODE,
                key,
                false
            ));
        }
        assert!(super::super::props::property_may_exist(
            TAG_ANNOTATION_NODE,
            "arbitrary-key",
            false
        ));
        assert!(super::super::props::property_may_exist(
            255,
            "arbitrary-key",
            false
        ));
    }

    #[test]
    fn fixed_absent_property_does_not_read_unused_values_in_any_scan_shape() {
        let (_saved, ex) = property_dependency_fixture(|data, _, _| {
            data[13..17].copy_from_slice(&i32::MAX.to_be_bytes());
        });
        let ex = ex.with_cancel(crate::engine::CancelToken::with_timeout(10_000));
        for query in [
            "RETURN $node.caller_class AS absent",
            "RETURN $node.generic_type AS absent",
            "RETURN $node.type_info AS absent",
            "MATCH(n) WHERE n.generic_type IS NULL RETURN n.generic_type AS absent",
            "MATCH(n:StringConstant) WHERE n.type_info IS NULL RETURN n.type_info AS absent",
            "MATCH(n) WHERE n['generic_type'] IS NULL RETURN n['type_info'] AS absent",
            "MATCH(n) WHERE id(n)=0 RETURN n.caller_class AS absent",
            "MATCH(n:StringConstant) RETURN n.caller_class AS absent",
            "MATCH(n) RETURN n.caller_class AS absent",
            "MATCH(n:StringConstant) WHERE n.caller_class IS NULL RETURN n.caller_class AS absent",
            "MATCH(n) WHERE n.caller_class IS NULL RETURN n.caller_class AS absent",
        ] {
            let result = ex
                .execute(query, None)
                .unwrap_or_else(|e| panic!("{query}: {e}"));
            assert_eq!(result.rows.len(), 1, "{query}");
            assert!(matches!(result.rows[0]["absent"], Value::Null), "{query}");
        }
        for query in [
            "MATCH(n) WHERE n.caller_class CONTAINS 'absent' RETURN n",
            "MATCH(n:StringConstant) WHERE n.caller_class CONTAINS 'absent' RETURN n",
        ] {
            assert!(ex.execute(query, None).unwrap().rows.is_empty(), "{query}");
        }
        for query in [
            "RETURN $node.value",
            "RETURN $node",
            "RETURN properties($node)",
            "MATCH(n:StringConstant) RETURN n.value",
            "MATCH(n) RETURN n",
        ] {
            assert!(
                matches!(ex.execute(query, None), Err(CypherError::Integrity { .. })),
                "{query}"
            );
        }
        for query in [
            "MATCH(n) RETURN count(*) AS c",
            "MATCH(n:StringConstant) RETURN count(n) AS c",
        ] {
            assert!(
                matches!(ex.execute(query, None).unwrap().rows[0]["c"], Value::Int(1)),
                "{query}"
            );
        }
        let compact = Executor::single("properties", ex.sources[0].graph.clone()).with_compact();
        for query in [
            "MATCH(n) RETURN n.caller_class AS absent",
            "MATCH(n:StringConstant) RETURN n.caller_class AS absent",
        ] {
            let result = compact.execute(query, None).unwrap();
            if let Some(compact) = result.compact {
                assert_eq!(compact.values.len(), 1, "{query}");
                assert!(
                    matches!(compact.values[0].as_slice(), [Value::Null]),
                    "{query}"
                );
            } else {
                assert_eq!(result.rows.len(), 1, "{query}");
                assert!(matches!(result.rows[0]["absent"], Value::Null), "{query}");
            }
        }
        assert!(matches!(
            compact.execute("MATCH(n) RETURN n.value", None),
            Err(CypherError::Integrity { .. })
        ));
    }

    #[test]
    fn absent_property_still_rejects_malformed_missing_and_unknown_records() {
        for damage in 0..3 {
            let (_saved, ex) = property_dependency_fixture(|data, offsets, index| match damage {
                0 => {
                    data.pop();
                }
                1 => offsets[8..16].fill(0),
                _ => {
                    data[12] = 255;
                    index[12] = 255;
                }
            });
            for query in [
                "RETURN $node.caller_class",
                "MATCH(n) WHERE id(n)=0 RETURN n.caller_class",
            ] {
                let result = ex.execute(query, None);
                if damage == 2 && query.starts_with("RETURN") {
                    assert!(
                        matches!(result, Err(CypherError::UnsupportedData { .. })),
                        "{query}: {result:?}"
                    );
                } else {
                    assert!(
                        matches!(result, Err(CypherError::Integrity { .. })),
                        "{query}: {result:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn dynamic_annotation_property_checks_corrupt_attribute_keys() {
        let (_saved, ex) = property_dependency_fixture(|data, _, index| {
            data.truncate(12);
            data.push(graphite_storage::node::TAG_ANNOTATION_NODE);
            for word in [0i32, 0, 0, 1, i32::MAX] {
                data.extend(word.to_be_bytes());
            }
            data.push(6); // Null attribute value in the legacy value vocabulary.
            index[12] = graphite_storage::node::TAG_ANNOTATION_NODE;
        });
        for query in [
            "RETURN $node.caller_class",
            "RETURN $node.generic_type",
            "RETURN $node.type_info",
        ] {
            let result = ex.execute(query, None).unwrap();
            assert!(result.rows[0].values().all(Value::is_null), "{query}");
        }
        for query in ["RETURN $node.retained", "RETURN properties($node)"] {
            assert!(
                matches!(ex.execute(query, None), Err(CypherError::Integrity { reason, .. }) if reason.contains("invalid string ID")),
                "{query}"
            );
        }
    }

    #[test]
    fn absent_storage_lookup_differs_from_explicit_missing_and_invalid_source_references() {
        let (_saved, mut ex) = empty();
        assert!(ex.sources[0]
            .graph
            .checked_node(7, || Ok::<_, CypherError>(()))
            .unwrap()
            .is_none());
        for source in [0, 19] {
            ex.params
                .insert("node".into(), Value::Node(NodeRef { source, id: 7 }));
            for query in [
                "RETURN $node",
                "RETURN $node.id",
                "RETURN id($node)",
                "RETURN labels($node)",
                "RETURN $node.caller_name",
                "RETURN properties($node)",
                "RETURN {nested: [$node]}",
            ] {
                assert!(
                    matches!(ex.execute(query, None), Err(CypherError::Integrity { .. })),
                    "{query}"
                );
                assert!(matches!(
                    ex.execute("RETURN 7 AS answer", None).unwrap().rows[0]["answer"],
                    Value::Int(7)
                ));
            }
            ex.params.insert(
                "nested".into(),
                Value::map(indexmap::IndexMap::from([(
                    "nodes".into(),
                    Value::list(vec![Value::Node(NodeRef { source, id: 7 })]),
                )])),
            );
            assert!(matches!(
                ex.execute("RETURN $nested", None),
                Err(CypherError::Integrity { .. })
            ));
        }
    }
    #[test]
    fn paths_validate_corrupt_intermediates_and_claimed_endpoints_but_zero_hops_read_no_edges() {
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        let method = serde_json::json!({"declaringClass":"Small","name":"small","parameterTypes":[],"returnType":"void"});
        let input = serde_json::json!({"version":1,"methods":[method],"nodes":[
            {"id":0,"kind":"IntConstant","value":0},
            {"id":1,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]},
            {"id":2,"kind":"IntConstant","value":2}
        ],"edges":[{"from":0,"to":1,"kind":"ASSIGN"},{"from":1,"to":2,"kind":"ASSIGN"}]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &saved.0).unwrap();
        let graph = graphite_storage::Graph::load(&saved.0).unwrap();
        let offset = graph.node_offset(1).unwrap() + 45;
        drop(graph);
        let file = saved.0.join("graph.nodedata");
        let mut bytes = std::fs::read(&file).unwrap();
        assert_eq!(&bytes[offset..offset + 4], &0i32.to_be_bytes());
        bytes[offset..offset + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        std::fs::write(file, bytes).unwrap();
        let ex = Executor::single(
            "path",
            Arc::new(graphite_storage::Graph::load(&saved.0).unwrap()),
        );
        for length in ["*2", "*1..3", "*"] {
            let query = format!(
                "MATCH (a:IntConstant)-[{length}]->(b:IntConstant) WHERE id(a) = 0 RETURN b.value LIMIT 1"
            );
            assert!(
                matches!(ex.execute(&query, None), Err(CypherError::Integrity { .. })),
                "{query}"
            );
        }
        for length in ["", "*1"] {
            let query = format!(
                "MATCH (a:IntConstant)-[{length}]->(b:IntConstant) RETURN a.value AS value"
            );
            // Although the explicit node domain stays narrow, the edge itself
            // claims an existing valid endpoint before endpoint label filtering.
            assert!(matches!(
                ex.execute(&query, None),
                Err(CypherError::Integrity { .. })
            ));
        }
        let zero = ex
            .execute(
                "MATCH (a:IntConstant)-[*0]->(b:IntConstant) RETURN a.value AS value",
                None,
            )
            .unwrap();
        assert_eq!(
            zero.rows
                .iter()
                .map(|row| match row["value"] {
                    Value::Int(n) => n,
                    _ => panic!("expected integer"),
                })
                .collect::<Vec<_>>(),
            vec![0, 2]
        );
    }

    #[test]
    fn traversal_checks_the_consumed_arcs_in_the_requested_direction() {
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        let input=br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":0},{"id":1,"kind":"IntConstant","value":1},{"id":2,"kind":"IntConstant","value":2}],"edges":[{"from":0,"to":1,"kind":"ASSIGN"},{"from":0,"to":2,"kind":"ASSIGN"}]}"#;
        graphite_storage::interchange::import_json(&input[..], &saved.0).unwrap();
        let mut graph = graphite_storage::Graph::load(&saved.0).unwrap();
        graph.forward.targets[1] = 7;
        // This changes the value, not the length, of the opposite CSR.
        graph.backward.targets[0] = 9;
        let graph = Arc::new(graph);
        let ex = Executor::single("arcs", graph.clone());
        let probe = Executor::single("arcs", graph.clone()).with_probe();
        let query = "MATCH(a:IntConstant)-[:DATA_FLOW]->(b) RETURN b.value AS value";
        let prefix = ex.execute(&format!("{query} LIMIT 1"), None).unwrap();
        assert_eq!(prefix.rows.len(), 1);
        assert!(matches!(prefix.rows[0]["value"], Value::Int(1)));
        let zero = ex.execute(&format!("{query} LIMIT 0"), None).unwrap();
        assert!(zero.rows.is_empty() && !zero.more);
        let zero = probe.execute(&format!("{query} LIMIT 0"), None).unwrap();
        assert!(zero.rows.is_empty() && zero.more);
        assert!(matches!(
            probe.execute(&format!("{query} LIMIT 1"), None),
            Err(CypherError::Integrity { node: Some(7), .. })
        ));
        for required in [
            query,
            "MATCH(a)-->(b) RETURN count(*) AS n",
            "MATCH(a)-->(b:StringConstant) RETURN count(*) AS n",
        ] {
            assert!(
                matches!(
                    ex.execute(required, None),
                    Err(CypherError::Integrity { node: Some(7), .. })
                ),
                "{required}"
            );
        }
        for incoming in [
            "MATCH(a)<--(b) RETURN id(b)",
            "MATCH(a:IntConstant)<--(b:IntConstant) RETURN count(*)",
        ] {
            assert!(
                matches!(
                    ex.execute(incoming, None),
                    Err(CypherError::Integrity { node: Some(9), .. })
                ),
                "{incoming}"
            );
        }
        for excluded in [
            "MATCH(a)-[:UNKNOWN]->(b) RETURN count(*) AS n",
            "MATCH(a)-[:CONTROL_FLOW]->(b) RETURN count(*) AS n",
        ] {
            let result = ex.execute(excluded, None).unwrap();
            assert!(matches!(result.rows[0]["n"], Value::Int(0)), "{excluded}");
        }
        let zero_hops = ex
            .execute(
                "MATCH(a:IntConstant)-[*0]->(b:IntConstant) RETURN a.value AS value ORDER BY value",
                None,
            )
            .unwrap();
        assert_eq!(zero_hops.rows.len(), 3);
        for (i, row) in zero_hops.rows.iter().enumerate() {
            assert!(matches!(row["value"],Value::Int(n) if n==i as i64));
        }
    }

    #[test]
    fn correct_forward_answers_do_not_depend_on_an_unread_inverse_row() {
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        let input=br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":0},{"id":1,"kind":"IntConstant","value":1}],"edges":[{"from":0,"to":1,"kind":"ASSIGN"}]}"#;
        graphite_storage::interchange::import_json(&input[..], &saved.0).unwrap();
        let mut graph = graphite_storage::Graph::load(&saved.0).unwrap();
        graph.backward.targets[0] = 9;
        let (graph, owner) =
            CheckedAdjacency::prepare_registration("inverse", graph, None).unwrap();
        let ex = Executor::single("inverse", graph)
            .with_checked_adjacency(vec![Arc::new(owner)])
            .with_cancel(crate::engine::CancelToken::with_timeout(10_000));
        assert!(ex.proven_outgoing_origin(NodeRef { source: 0, id: 0 }));
        assert!(!ex.proven_outgoing_origin(NodeRef { source: 0, id: 9 }));
        let count = ex
            .execute("MATCH(a)-->(b) RETURN count(*) AS n", None)
            .unwrap();
        assert!(matches!(count.rows[0]["n"], Value::Int(1)));
        assert!(matches!(
            ex.execute("MATCH(a)<--(b) RETURN count(*)", None),
            Err(CypherError::Integrity { node: Some(9), .. })
        ));
    }

    fn write_registration_fixture(path: &std::path::Path, value: i32) {
        let input = serde_json::json!({"version":1,"methods":[],"nodes":[
            {"id":0,"kind":"IntConstant","value":value},
            {"id":1,"kind":"IntConstant","value":value + 1}],
            "edges":[{"from":0,"to":1,"kind":"ASSIGN"}]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn registered_offset_damage_is_a_typed_integrity_error() {
        use std::os::unix::fs::FileExt;

        let saved = Saved(temporary_graph_path());
        write_registration_fixture(&saved.0, 10);
        let (graph, owner) =
            CheckedAdjacency::prepare_registration("damaged", Graph::load(&saved.0).unwrap(), None)
                .unwrap();
        let ex = Executor::single("damaged", graph.clone())
            .with_checked_adjacency(vec![Arc::new(owner)])
            .with_cancel(crate::engine::CancelToken::with_timeout(10_000));
        assert!(ex.can_poll_fixed_reads());
        assert!(graph.registered_framed_kind(0).is_some());
        let source = &ex.sources[0];
        assert!(source.checked_offset(&ex, 0).is_ok());

        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(saved.0.join("graph.nodeoffsets"))
            .unwrap();
        for stored in [0u64, u64::MAX] {
            file.write_all_at(&stored.to_be_bytes(), 8).unwrap();
            assert!(matches!(
                source.checked_offset(&ex, 0),
                Err(CypherError::Integrity { graph, node: Some(0), .. }) if graph == "damaged"
            ));
        }
    }

    #[test]
    fn remapped_registration_keeps_retired_generation_and_exact_proof_owner() {
        let tmp = Saved(temporary_graph_path());
        std::fs::create_dir(&tmp.0).unwrap();
        let path = tmp.0.join("graph");
        write_registration_fixture(&path, 10);
        let original = Graph::load(&path).unwrap();
        // A publisher changes the public name before preparation/remapping finishes.
        std::fs::rename(&path, tmp.0.join("retired")).unwrap();
        write_registration_fixture(&path, 20);
        let (old, old_owner) =
            CheckedAdjacency::prepare_registration("same", original, None).unwrap();
        let (new, new_owner) = CheckedAdjacency::prepare_registration(
            "same",
            Graph::load(&path).unwrap(),
            Some(&super::super::CancelToken::new()),
        )
        .unwrap();
        for (graph, value) in [(&old, 10), (&new, 20)] {
            assert_eq!(
                graph.registered_framed_kind(0),
                Some(graphite_storage::node::TAG_INT_CONSTANT)
            );
            assert!(
                matches!(graph.checked_node(0, || Ok::<(), ()>(())).unwrap().unwrap().kind,
                NodeKind::IntConstant(actual) if actual == value)
            );
        }
        let outgoing =
            (0..graphite_storage::node::TAG_COUNT).fold(0u64, |mask, tag| mask | (1 << (tag * 2)));
        assert_eq!(old_owner.observed(), outgoing);
        assert_eq!(new_owner.observed(), outgoing);
        let old_owner = Arc::new(old_owner);
        let held = Executor::single("same", old.clone())
            .with_checked_adjacency(vec![old_owner.clone()])
            .with_cancel(crate::engine::CancelToken::with_timeout(10_000));
        assert!(held.adjacency_owner(0).is_some());
        assert!(held.proven_outgoing_origin(NodeRef { source: 0, id: 0 }));
        let rebound = Executor::single("same", new)
            .with_checked_adjacency(vec![old_owner])
            .with_cancel(crate::engine::CancelToken::with_timeout(10_000));
        assert!(rebound.adjacency_owner(0).is_none());
        assert!(!rebound.proven_outgoing_origin(NodeRef { source: 0, id: 0 }));
        assert!(matches!(
            held.sources[0]
                .graph
                .checked_node(1, || Ok::<(), ()>(()))
                .unwrap()
                .unwrap()
                .kind,
            NodeKind::IntConstant(11)
        ));
    }

    #[test]
    fn cancelled_preparation_returns_no_registration() {
        let tmp = Saved(temporary_graph_path());
        std::fs::create_dir(&tmp.0).unwrap();
        let path = tmp.0.join("graph");
        write_registration_fixture(&path, 10);
        let cancel = super::super::CancelToken::new();
        cancel.cancel();
        assert!(matches!(
            CheckedAdjacency::prepare_registration(
                "same",
                Graph::load(&path).unwrap(),
                Some(&cancel)
            ),
            Err(CypherError::Cancelled)
        ));
    }

    #[test]
    fn dense_registration_decline_preserves_an_unread_bad_isolated_frame() {
        let tmp = Saved(temporary_graph_path());
        std::fs::create_dir(&tmp.0).unwrap();
        let path = tmp.0.join("graph");
        let input = br#"{"version":1,"methods":[],"nodes":[
            {"id":0,"kind":"IntConstant","value":10},
            {"id":1,"kind":"IntConstant","value":11},
            {"id":2,"kind":"IntConstant","value":12}],
            "edges":[{"from":0,"to":1,"kind":"ASSIGN"}]}"#;
        graphite_storage::interchange::import_json(input.as_slice(), &path).unwrap();
        let data_path = path.join("graph.nodedata");
        let mut data = std::fs::read(&data_path).unwrap();
        data.pop().unwrap();
        std::fs::write(data_path, data).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&path).unwrap();
        let mut graph = Graph::load(&path).unwrap();
        let pass = || Ok::<(), ()>(());
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(false)
        );
        let (_, owner) = CheckedAdjacency::prepare_registration("isolated", graph, None).unwrap();
        let outgoing =
            (0..graphite_storage::node::TAG_COUNT).fold(0u64, |mask, tag| mask | (1 << (tag * 2)));
        assert_eq!(owner.observed(), outgoing);
    }
}

#[cfg(test)]
mod integrity_control_tests {
    use super::*;
    use crate::engine::CancelToken;
    use std::sync::atomic::Ordering;

    fn work_used(token: &CancelToken) -> u64 {
        token
            .work
            .as_ref()
            .unwrap()
            .consumed
            .load(Ordering::Relaxed)
    }

    #[test]
    fn integrity_checks_do_not_charge_parent_or_child_work() {
        let parent = CancelToken::child_with_limits(CancelToken::new(), 60_000, 1);
        let child = CancelToken::child_with_limits(parent.clone(), 60_000, 1);
        for _ in 0..3 {
            child.integrity_checkpoint().unwrap();
        }
        assert_eq!(work_used(&parent), 0);
        assert_eq!(work_used(&child), 0);
        child.check().unwrap();
        assert_eq!(work_used(&parent), 1);
        assert_eq!(work_used(&child), 1);
        assert!(matches!(child.check(), Err(CypherError::BudgetExceeded(1))));
    }

    #[test]
    fn cancellation_and_deadlines_propagate_without_charging_work() {
        let parent = CancelToken::new();
        let child = CancelToken::child_with_limits(parent.clone(), 60_000, 1);
        let nested = CancelToken::child_with_limits(child.clone(), 60_000, 1);
        parent.cancel();
        assert!(matches!(
            nested.integrity_checkpoint(),
            Err(CypherError::Cancelled)
        ));
        assert_eq!(work_used(&child), 0);
        assert_eq!(work_used(&nested), 0);
        let expired = CancelToken::child_with_limits(CancelToken::with_timeout(0), 60_000, 1);
        assert!(matches!(
            expired.integrity_checkpoint(),
            Err(CypherError::Timeout(0))
        ));
        assert_eq!(work_used(&expired), 0);
        let local = CancelToken::child_with_limits(CancelToken::new(), 0, 1);
        assert!(matches!(
            local.integrity_checkpoint(),
            Err(CypherError::Timeout(0))
        ));
        assert_eq!(work_used(&local), 0);
    }

    #[test]
    fn scalar_query_keeps_its_result_without_an_integrity_budget() {
        let executor = Executor::new(vec![], false);
        let result = executor.execute("RETURN 7 AS value", None).unwrap();
        assert_eq!(result.rows.len(), 1);
        assert!(matches!(result.rows[0]["value"], Value::Int(7)));
    }
}

#[cfg(test)]
mod occurrence_tests {
    use super::*;
    use crate::ast::Clause;
    use graphite_storage::node::{TAG_CALL_SITE_NODE, TAG_COUNT, TAG_STRING_CONSTANT};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    struct Saved(std::path::PathBuf);
    impl Drop for Saved {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn executor(cross_kind: bool) -> (Saved, Executor) {
        occurrence_fixture(cross_kind, |_, _| {})
    }

    #[test]
    fn warm_reference_keeps_cancellation_and_observes_a_replaced_deadline() {
        let (_saved, mut ex) = executor(false);
        let node = NodeRef { source: 0, id: 1 };
        ex.cancel = super::super::CancelToken::with_timeout(60_000);
        assert_eq!(ex.reference_kind(node).unwrap(), TAG_CALL_SITE_NODE);
        assert_eq!(ex.reference_kind(node).unwrap(), TAG_CALL_SITE_NODE);
        assert_eq!(ex.candidate_kind(node).unwrap(), TAG_CALL_SITE_NODE);
        assert!(ex.sources[0].checked_neighbors(&ex, node.id, false).is_ok());
        ex.cancel.cancel();
        assert!(matches!(
            ex.reference_kind(node),
            Err(CypherError::Cancelled)
        ));
        assert!(matches!(
            ex.candidate_kind(node),
            Err(CypherError::Cancelled)
        ));
        assert!(matches!(
            ex.sources[0].checked_neighbors(&ex, node.id, false),
            Err(CypherError::Cancelled)
        ));
        ex.cancel = super::super::CancelToken::with_timeout(0);
        assert!(matches!(
            ex.reference_kind(node),
            Err(CypherError::Timeout(0))
        ));
    }
    #[test]
    fn compact_value_projection_validates_call_site_values_after_framing_admission() {
        let (_saved, ex) = occurrence_fixture(false, |path, _| {
            let offsets = std::fs::read(path.join("graph.nodeoffsets")).unwrap();
            let at = u64::from_be_bytes(offsets[8..16].try_into().unwrap()) as usize - 1;
            let file = path.join("graph.nodedata");
            let mut data = std::fs::read(&file).unwrap();
            data[at + 5..at + 9].copy_from_slice(&i32::MAX.to_be_bytes());
            std::fs::write(file, data).unwrap();
        });
        let mut ex = ex.with_cancel(crate::engine::CancelToken::with_timeout(10_000));
        ex.params
            .insert("node".into(), Value::Node(NodeRef { source: 0, id: 0 }));
        for query in [
            "RETURN $node.caller_class",
            "MATCH(n:CallSiteNode) RETURN n.caller_class",
            "MATCH(n) RETURN n.caller_class",
        ] {
            assert!(
                matches!(ex.execute(query, None), Err(CypherError::Integrity { .. })),
                "{query}"
            );
        }
        assert_eq!(
            values(&ex, "MATCH(n:CallSiteNode) RETURN n.id"),
            vec![vec!["0"], vec!["1"], vec!["0"]]
        );
    }
    fn occurrence_fixture(
        cross_kind: bool,
        edit: impl FnOnce(&std::path::Path, &mut [Vec<u32>]),
    ) -> (Saved, Executor) {
        occurrence_fixture_with_edges(cross_kind, serde_json::json!([]), edit)
    }
    fn occurrence_fixture_with_edges(
        cross_kind: bool,
        edges: serde_json::Value,
        edit: impl FnOnce(&std::path::Path, &mut [Vec<u32>]),
    ) -> (Saved, Executor) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "graphite-occurrences-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let method = serde_json::json!({"declaringClass":"Caller","name":"live","parameterTypes":[],"returnType":"void"});
        let input = serde_json::json!({"version":1,"methods":[method],"nodes":[
            {"id":0,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]},
            {"id":1,"kind":"CallSite","caller":method,"callee":method,"line":2,"receiver":null,"arguments":[]},
            {"id":2,"kind":"StringConstant","value":"replacement"}],"edges":edges});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
        let graph = graphite_storage::Graph::load(&path).unwrap();
        let positions: Vec<_> = (0..3).map(|id| graph.node_offset(id).unwrap()).collect();
        drop(graph);
        let mut data = std::fs::read(path.join("graph.nodedata")).unwrap();
        let last = data.len();
        let (id, mut replacement) = if cross_kind {
            (1u32, data[positions[2]..].to_vec())
        } else {
            (0u32, data[positions[0]..positions[1]].to_vec())
        };
        replacement[..4].copy_from_slice(&id.to_be_bytes());
        data.extend(replacement);
        data[4..8].copy_from_slice(&4i32.to_be_bytes());
        std::fs::write(path.join("graph.nodedata"), data).unwrap();
        let mut offsets = std::fs::read(path.join("graph.nodeoffsets")).unwrap();
        offsets[8 + id as usize * 8..16 + id as usize * 8]
            .copy_from_slice(&(last as u64 + 1).to_be_bytes());
        std::fs::write(path.join("graph.nodeoffsets"), offsets).unwrap();
        // Reproduce the writer's occurrence lists, including the obsolete kind.
        let mut lists = vec![Vec::<u32>::new(); TAG_COUNT];
        lists[TAG_CALL_SITE_NODE as usize] = if cross_kind {
            vec![0, 1]
        } else {
            vec![0, 1, 0]
        };
        lists[TAG_STRING_CONSTANT as usize] = if cross_kind { vec![2, 1] } else { vec![2] };
        edit(&path, &mut lists);
        let mut index = (graphite_storage::io::MAGIC_TYPEINDEX | 3)
            .to_be_bytes()
            .to_vec();
        index.extend((TAG_COUNT as i32).to_be_bytes());
        let mut cursor = 8 + TAG_COUNT * 13;
        for (tag, ids) in lists.iter().enumerate() {
            index.push(tag as u8);
            index.extend((ids.len() as i32).to_be_bytes());
            index.extend((cursor as i64).to_be_bytes());
            cursor += ids.len() * 4;
        }
        for ids in lists {
            for id in ids {
                index.extend(id.to_be_bytes());
            }
        }
        std::fs::write(path.join("graph.typeindex"), index).unwrap();
        // The missing optional index exercises legacy record recovery.
        std::fs::remove_file(path.join("graph.nodeindex")).unwrap();
        assert!(graphite_storage::Graph::load(&path).is_err());
        std::fs::remove_file(path.join("graph.manifest")).unwrap();
        let graph = Arc::new(graphite_storage::Graph::load(&path).unwrap());
        (
            Saved(path),
            Executor::single("occurrences", graph).with_compact(),
        )
    }
    // Exercise the count consumer directly, independently of the current pipeline's
    // pre-admission validation of all selected node properties.
    fn direct_count(
        ex: &Executor,
        query: &str,
    ) -> CypherResult<Option<crate::engine::pipeline::QueryResult>> {
        crate::engine::fastpath::count_star(ex, &crate::parser::parse(query).unwrap())
    }

    #[test]
    fn inventory_count_preserves_duplicate_and_alias_multiplicity_and_source_provenance() {
        use crate::engine::{pipeline::INTERNAL_PROVENANCE_KEY, Source};
        let (saved, repeated) = executor(false);
        let (_aliases, aliases) = occurrence_fixture(false, |path, lists| {
            // Alias 3 shares id 0's current frame. Its posting accounts for one of
            // the two physical id 0 occurrences, alongside the original id 0 posting.
            let file = path.join("graph.nodeoffsets");
            let mut bytes = std::fs::read(&file).unwrap();
            bytes[4..8].copy_from_slice(&4u32.to_be_bytes());
            bytes.extend_from_within(8..16);
            std::fs::write(file, bytes).unwrap();
            lists[TAG_CALL_SITE_NODE as usize] = vec![0, 1, 3];
        });
        let empty = saved.0.join("empty");
        graphite_storage::interchange::import_json(
            &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
            &empty,
        )
        .unwrap();
        let ex = Executor::new(
            vec![
                Source {
                    id: "z".into(),
                    graph: repeated.sources[0].graph.clone(),
                },
                Source {
                    id: "empty".into(),
                    graph: Arc::new(graphite_storage::Graph::load(&empty).unwrap()),
                },
                Source {
                    id: "a".into(),
                    graph: aliases.sources[0].graph.clone(),
                },
            ],
            true,
        );
        for (query, expected, contributors) in [
            ("MATCH(n:CallSite) RETURN count(n) AS c", 6, vec!["a", "z"]),
            ("MATCH(n) RETURN count(*) AS c LIMIT 1", 8, vec!["a", "z"]),
            ("MATCH(:CallSite) RETURN count(*) AS c", 6, vec![]),
            ("MATCH(n:Method) RETURN count(*) AS c", 2, vec!["a", "z"]),
            ("MATCH(n:Unknown) RETURN count(*) AS c", 0, vec![]),
        ] {
            let result = direct_count(&ex, query).unwrap().unwrap();
            assert_eq!(result.columns, ["c"]);
            assert!(!result.more && result.compact.is_none());
            let [row] = result.rows.as_slice() else {
                panic!("{query}")
            };
            assert!(
                matches!(row["c"], Value::Int(n) if n == expected),
                "{query}"
            );
            let Value::List(ids) = &row[INTERNAL_PROVENANCE_KEY] else {
                panic!("{query}")
            };
            assert_eq!(
                ids.iter()
                    .map(|id| id.as_str().unwrap())
                    .collect::<Vec<_>>(),
                contributors,
                "{query}"
            );
        }
        for query in [
            "MATCH(n) RETURN count(DISTINCT n)",
            "MATCH(n) RETURN count(*) LIMIT 0",
            "MATCH(n) RETURN count(*) SKIP 1",
        ] {
            assert!(direct_count(&ex, query).unwrap().is_none(), "{query}");
        }
    }

    #[test]
    fn inventory_count_does_not_validate_unused_string_values() {
        let (_saved, ex) = occurrence_fixture(false, |path, _| {
            let file = path.join("graph.nodedata");
            let mut bytes = std::fs::read(&file).unwrap();
            let offsets = std::fs::read(path.join("graph.nodeoffsets")).unwrap();
            let at = u64::from_be_bytes(offsets[24..32].try_into().unwrap()) as usize - 1;
            assert_eq!(bytes[at + 4], TAG_STRING_CONSTANT);
            bytes[at + 5..at + 9].copy_from_slice(&i32::MAX.to_be_bytes());
            std::fs::write(file, bytes).unwrap();
        });
        let result = direct_count(&ex, "MATCH(n:StringConstant) RETURN count(*) AS c")
            .unwrap()
            .unwrap();
        assert!(matches!(result.rows[0]["c"], Value::Int(1)));
        assert!(matches!(
            ex.graph(0).checked_node(2, || Ok::<_, CypherError>(())),
            Err(NodeReadError::Invalid { node: Some(2), reason }) if reason == "invalid string ID 2147483647"
        ));
    }

    #[test]
    fn inventory_count_reports_missing_and_phantom_occurrences_and_cancellation() {
        for (postings, expected) in [
            (vec![0, 1], "physical occurrence missing from type index"),
            (
                vec![0, 1, 0, 0],
                "type-index occurrence missing from physical history",
            ),
        ] {
            let (_saved, ex) = occurrence_fixture(false, |_, lists| {
                lists[TAG_CALL_SITE_NODE as usize] = postings;
            });
            let query = "MATCH(n:CallSite) RETURN count(*)";
            assert!(matches!(
                direct_count(&ex, query), Err(CypherError::Integrity { graph, reason, .. })
                    if graph == "occurrences" && reason == expected
            ));
            ex.cancel.cancel();
            assert!(matches!(
                direct_count(&ex, query),
                Err(CypherError::Cancelled)
            ));
        }
    }

    fn values(ex: &Executor, query: &str) -> Vec<Vec<String>> {
        let result = ex.execute(query, None).unwrap();
        let render = |value: &Value| match value {
            Value::Str(value) => value.to_string(),
            Value::Int(value) => value.to_string(),
            Value::Null => "null".to_string(),
            other => panic!("unexpected {other:?}"),
        };
        if let Some(compact) = result.compact {
            return compact
                .values
                .iter()
                .map(|values| values.iter().map(render).collect())
                .collect();
        }
        result
            .rows
            .iter()
            .map(|row| result.columns.iter().map(|key| render(&row[key])).collect())
            .collect()
    }
    #[test]
    fn malformed_current_record_without_optional_csr_loads_but_required_queries_fail() {
        let (saved, original) = executor(false);
        assert!(!saved.0.join("graph.callsite-string-index").exists());
        let offset = original.graph(0).node_offset(0).unwrap() + 45;
        drop(original);
        let path = saved.0.join("graph.nodedata");
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[offset..offset + 4], &0i32.to_be_bytes());
        bytes[offset..offset + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        std::fs::write(path, bytes).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&saved.0).unwrap();
        let graph = Arc::new(graphite_storage::Graph::load(&saved.0).unwrap());
        // Only the intact id1 occurrence enters the optional rebuilt accelerator.
        assert_eq!(graph.call_site_index().unwrap().call_site_count(), 1);
        let ex = Executor::single("malformed-no-csr", graph).with_compact();
        for query in [
            "MATCH (n:CallSite) RETURN count(*)",
            "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN n.caller_name LIMIT 1",
            "MATCH (n:CallSite) WHERE id(n) = 1 RETURN n.caller_name LIMIT 1",
            "MATCH (n:CallSite) RETURN DISTINCT n.caller_name LIMIT 1",
        ] {
            assert!(
                matches!(ex.execute(query, None), Err(CypherError::Integrity { .. })),
                "{query}"
            );
        }
    }

    #[test]
    fn raw_scan_evaluates_current_properties_for_each_historical_occurrence() {
        use crate::engine::scan::ScanPlan;
        use crate::eval::Evaluator;
        let (_saved, ex) = executor(true);
        let query = "MATCH (n) WHERE n.value STARTS WITH 'replace' OR n.caller_name STARTS WITH 'live' RETURN n";
        assert_eq!(ex.graph(0).ids_by_tag(TAG_STRING_CONSTANT), &[2, 1]);
        let ordinary_order: Vec<_> = crate::engine::matching::MergedWalk::new(
            [TAG_CALL_SITE_NODE, TAG_STRING_CONSTANT]
                .into_iter()
                .map(|tag| (tag, ex.graph(0).ids_by_tag(tag))),
        )
        .map(|(_, id)| id)
        .collect();
        assert_eq!(ordinary_order, vec![0, 1, 2, 1]);
        let clauses = crate::parser::parse(query).unwrap();
        let [Clause::Match { patterns, .. }, Clause::Where(predicate), Clause::Return { .. }] =
            clauses.as_slice()
        else {
            panic!("unexpected scan shape")
        };
        let plan = ScanPlan::build(patterns, Some(predicate)).unwrap();
        let mut ids = Vec::new();
        let (result, checked) = crate::engine::scan::dense_prefix_tests::observed_raw_ids(|| {
            plan.run_ids(
                &ex,
                &Evaluator::new(&ex, &ex.params),
                Some(predicate),
                &mut |node| {
                    ids.push(node.id);
                    Ok(true)
                },
            )
        });
        result.unwrap();
        assert_eq!(checked, vec![0, 1]);
        // The CallSite posting for id1 resolves to StringConstant("replacement").
        // The later StringConstant posting for id1 is a second occurrence.
        assert_eq!(ids, ordinary_order);
    }

    #[test]
    fn exact_match_requires_support_for_each_consumed_posting_of_the_selected_tag() {
        let (_saved, wrong_kind) = occurrence_fixture(false, |_, lists| {
            lists[TAG_CALL_SITE_NODE as usize] = vec![0, 0, 2];
        });
        assert!(matches!(
            wrong_kind.execute(
                "MATCH (n:CallSite) WHERE id(n) = 2 RETURN id(n) LIMIT 1",
                None
            ),
            Err(CypherError::Integrity { node: Some(2), .. })
        ));

        let (_saved, duplicate) = occurrence_fixture(false, |_, lists| {
            lists[TAG_CALL_SITE_NODE as usize] = vec![0, 1, 1];
        });
        assert_eq!(
            values(
                &duplicate,
                "MATCH (n:CallSite) WHERE id(n) = 1 RETURN id(n) LIMIT 1"
            ),
            vec![vec!["1".to_string()]]
        );
        assert!(matches!(
            duplicate.execute(
                "MATCH (n:CallSite) WHERE id(n) = 1 RETURN id(n) LIMIT 2",
                None
            ),
            Err(CypherError::Integrity { node: Some(1), .. })
        ));
    }

    #[test]
    fn cold_hop_eligibility_declines_corrupt_membership_but_propagates_control() {
        use crate::engine::{hop::HopPlan, CancelToken};
        let (_saved, ex) = occurrence_fixture(false, |_, lists| {
            lists[TAG_CALL_SITE_NODE as usize].pop();
        });
        let query = "MATCH(a:CallSite)-[r]->(b) WHERE a.caller_name STARTS WITH 'li' RETURN a,b";
        let clauses = crate::parser::parse(query).unwrap();
        let [Clause::Match { patterns, .. }, Clause::Where(predicate), Clause::Return { .. }] =
            clauses.as_slice()
        else {
            panic!("expected stand-alone predicate");
        };
        assert!(HopPlan::build(patterns, Some(predicate)).is_some());
        assert!(HopPlan::for_executor(&ex, patterns, Some(predicate))
            .unwrap()
            .is_none());
        assert!(!ex
            .graph(0)
            .type_index_layout_is_current_unique(Some(&[TAG_CALL_SITE_NODE])));
        assert!(matches!(
            ex.execute(query, None),
            Err(CypherError::Integrity { .. })
        ));
        let token = CancelToken::new();
        token.cancel();
        assert!(matches!(
            HopPlan::for_executor(&ex.with_cancel(token), patterns, Some(predicate)),
            Err(CypherError::Cancelled)
        ));
    }

    #[test]
    fn hop_plans_preserve_source_occurrences_and_filter_on_the_current_target_kind() {
        let edge = serde_json::json!([{"from":0,"to":1,"kind":"ASSIGN"}]);
        let (_saved, repeated) = occurrence_fixture_with_edges(false, edge.clone(), |_, _| {});
        assert_eq!(
            values(
                &repeated,
                "MATCH (a:CallSite)-[r]->(b) WHERE a.caller_name STARTS WITH 'li' RETURN id(a),id(b)"
            ),
            vec![vec!["0".to_string(), "1".to_string()]; 2]
        );
        let (_saved, replacement) = occurrence_fixture_with_edges(true, edge, |_, _| {});
        assert!(values(
            &replacement,
            "MATCH (a)-[r]->(b:CallSite) RETURN type(r),count(*)"
        )
        .is_empty());
        assert_eq!(
            values(
                &replacement,
                "MATCH (a)-[r]->(b:StringConstant) RETURN count(*)"
            ),
            vec![vec!["1".to_string()]]
        );
    }

    #[test]
    fn repeated_and_cross_kind_occurrences_preserve_scalar_scan_group_and_count_answers() {
        for cross_kind in [false, true] {
            let (_saved, ex) = executor(cross_kind);
            let expected: Vec<Vec<String>> = if cross_kind {
                vec![vec!["live".to_string()], vec!["null".to_string()]]
            } else {
                vec![vec!["live".to_string()]; 3]
            };
            assert_eq!(
                values(&ex, "MATCH (n:CallSite) RETURN n.caller_name AS value"),
                expected
            );
            assert!(
                !ex.sources[0]
                    .inventory(&ex, Some(&[TAG_CALL_SITE_NODE]))
                    .unwrap()
                    .current_unique
            );
            assert_eq!(
                values(&ex, "MATCH (n:CallSite) RETURN count(*) AS count"),
                vec![vec![if cross_kind { "2" } else { "3" }.to_string()]]
            );
            for predicate in [
                "n.caller_name STARTS WITH ''",
                "n.caller_name STARTS WITH '' AND n.callee_name CONTAINS 'live'",
            ] {
                let query = format!(
                    "MATCH (n:CallSite) WHERE {predicate} RETURN n.caller_name AS value LIMIT 20"
                );
                assert_eq!(
                    values(&ex, &query),
                    vec![vec!["live".to_string()]; if cross_kind { 1 } else { 3 }]
                );
            }
            let groups = values(
                &ex,
                "MATCH (n:CallSite) RETURN n.caller_name AS value, count(*) AS count",
            );
            assert_eq!(
                groups,
                if cross_kind {
                    vec![
                        vec!["live".to_string(), "1".to_string()],
                        vec!["null".to_string(), "1".to_string()],
                    ]
                } else {
                    vec![vec!["live".to_string(), "3".to_string()]]
                }
            );
            assert_eq!(
                values(
                    &ex,
                    "MATCH (n:CallSite) RETURN DISTINCT n.caller_name AS value"
                ),
                if cross_kind {
                    vec![vec!["live".to_string()], vec!["null".to_string()]]
                } else {
                    vec![vec!["live".to_string()]]
                }
            );
            assert_eq!(
                values(
                    &ex,
                    "MATCH (n:CallSite) WHERE id(n) = 0 RETURN n.caller_name AS value"
                ),
                vec![vec!["live".to_string()]; if cross_kind { 1 } else { 2 }]
            );
        }
    }
}
