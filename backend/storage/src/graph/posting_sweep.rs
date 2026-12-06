use super::Graph;
use crate::node::{NodeId, NodeReadError, TAG_COUNT};
use std::sync::atomic::Ordering;

/// A single traversal of one immutable graph. This concrete capability owns its
/// progress: callers can neither supply a proof mask nor transfer it to another
/// graph. Dropping it (including on early return) publishes nothing.
pub struct CheckedPostingSweep<'g> {
    graph: &'g Graph,
    next: [usize; TAG_COUNT],
    failed: bool,
}

impl Graph {
    /// Prove the current forward CSR against this exclusively held graph's dense framed domain.
    /// The caller must bind any retained result to the exact CSR and graph.
    /// No topology or posting authority is published when this attempt declines.
    pub fn check_dense_outgoing_registration<E>(
        &mut self,
        mut fixed: impl FnMut() -> Result<(), E>,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, E> {
        let owners = match self.prepare_dense_registration_frames((1 << TAG_COUNT) - 1, &mut check)
        {
            Ok(Some(owners)) => owners,
            Err(NodeReadError::Control(error)) => return Err(error),
            Ok(None) | Err(_) => return Ok(false),
        };
        let csr = &self.forward;
        if csr.targets.len() != csr.labels.len()
            || csr.offsets.first() != Some(&0)
            || csr.offsets.last().map(|&offset| offset as usize) != Some(csr.targets.len())
        {
            return Ok(false);
        }
        for row in csr.offsets.windows(2) {
            fixed()?;
            if row[0] > row[1] {
                return Ok(false);
            }
        }
        for &target in &csr.targets {
            fixed()?;
            if !owners.contains(&(target as usize)) {
                return Ok(false);
            }
        }
        check()?;
        Ok(true)
    }

    /// Has every posting of this kind been read successfully and resolved to its
    /// indexed kind? This does not establish membership, uniqueness or order.
    pub fn postings_retain_kind(&self, tag: u8) -> bool {
        usize::from(tag) < TAG_COUNT
            && self.checked_posting_kinds.load(Ordering::Acquire) & (1 << tag) != 0
    }

    pub fn checked_posting_sweep(&self) -> CheckedPostingSweep<'_> {
        CheckedPostingSweep {
            graph: self,
            next: [0; TAG_COUNT],
            failed: false,
        }
    }
}

impl CheckedPostingSweep<'_> {
    /// Validate the actual popped lookup. Only the exact posting sequence from
    /// this graph can establish a proof; lookahead and filtered subsets cannot.
    pub fn check<E>(
        &mut self,
        tag: u8,
        id: NodeId,
        fixed: impl FnMut() -> Result<(), E>,
        exact: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<u8>, NodeReadError<E>> {
        let result = self
            .graph
            .validate_traversal_node(id, fixed, exact)
            .map(|present| {
                present.then(|| self.graph.node_tag(id).expect("validated immutable record"))
            });
        self.observe(tag, id, result)
    }

    /// Validate membership and complete framing without reading unrelated values.
    /// This proves only that consumed postings retain their kind; callers must
    /// validate any properties they actually read separately.
    pub fn check_framing<E>(
        &mut self,
        tag: u8,
        id: NodeId,
        fixed: impl FnMut() -> Result<(), E>,
        exact: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<u8>, NodeReadError<E>> {
        let result = self.graph.checked_endpoint_kind(id, fixed, exact);
        self.observe(tag, id, result)
    }

    fn observe<E>(
        &mut self,
        tag: u8,
        id: NodeId,
        result: Result<Option<u8>, NodeReadError<E>>,
    ) -> Result<Option<u8>, NodeReadError<E>> {
        match result {
            Ok(Some(kind)) => {
                if let Some(pos) = self.next.get_mut(usize::from(tag)) {
                    *pos = if kind == tag && self.graph.ids_by_tag(tag).get(*pos) == Some(&id) {
                        *pos + 1
                    } else {
                        usize::MAX
                    };
                }
                Ok(Some(kind))
            }
            other => {
                self.failed = true;
                other
            }
        }
    }

    /// Check the caller's final control boundary before publishing completed
    /// nonempty posting lists. Partial lists and kind replacements remain unproved.
    pub fn finish<E>(self, exact: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
        exact()?;
        if !self.failed {
            let mut completed = 0;
            for (tag, pos) in self.next.into_iter().enumerate() {
                if pos > 0 && pos == self.graph.ids_by_tag(tag as u8).len() {
                    completed |= 1 << tag;
                }
            }
            if completed != 0 {
                self.graph
                    .checked_posting_kinds
                    .fetch_or(completed, Ordering::Release);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::TAG_INT_CONSTANT;

    fn write_registration_graph(path: &std::path::Path) {
        let fixture = br#"{"version":1,"methods":[],"nodes":[
            {"id":0,"kind":"IntConstant","value":10},
            {"id":1,"kind":"IntConstant","value":20}
        ],"edges":[{"from":0,"to":1,"kind":"ASSIGN"}]}"#;
        crate::interchange::import_json(fixture.as_slice(), path).unwrap();
    }

    #[test]
    fn dense_registration_checks_controls_and_forward_row_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph");
        write_registration_graph(&path);
        let mut graph = Graph::load(&path).unwrap();
        let pass = || Ok::<(), &str>(());
        assert_eq!(graph.proven_dense_posting_tags(), None);
        assert_eq!(graph.registered_framed_kind(0), None);
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, || Err("stop")),
            Err("stop")
        );
        assert!(!graph.postings_retain_kind(TAG_INT_CONSTANT));
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(true)
        );
        assert_eq!(
            graph.proven_dense_posting_tags(),
            Some((0, [TAG_INT_CONSTANT, TAG_INT_CONSTANT].as_slice())),
        );
        assert_eq!(graph.registered_framed_kind(0), Some(TAG_INT_CONSTANT));
        assert_eq!(graph.registered_framed_kind(2), None);
        assert_eq!(
            graph.check_dense_outgoing_registration(|| Err("stop"), pass),
            Err("stop")
        );
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(true)
        );
        graph.forward.targets[0] = 2;
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(false)
        );
        graph.forward.targets[0] = 1;
        graph.forward.offsets[1] = 2;
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(false)
        );
        graph.forward.offsets[1] = 1;
        graph.forward.labels.clear();
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(false)
        );
    }

    #[test]
    fn dense_registration_declines_a_valid_sparse_lookup_layout() {
        for alias in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph");
            write_registration_graph(&path);
            let offsets_path = path.join("graph.nodeoffsets");
            let mut offsets = std::fs::read(&offsets_path).unwrap();
            offsets[4..8].copy_from_slice(&3u32.to_be_bytes());
            let extra_slot = if alias {
                <[u8; 8]>::try_from(&offsets[8..16]).unwrap()
            } else {
                [0; 8]
            };
            offsets.extend(extra_slot);
            std::fs::write(offsets_path, offsets).unwrap();
            crate::manifest::GraphManifest::write_dir(&path).unwrap();
            let mut graph = Graph::load(&path).unwrap();
            let pass = || Ok::<(), ()>(());
            assert_eq!(
                graph.check_dense_outgoing_registration(pass, pass),
                Ok(false)
            );
            assert_eq!(
                graph.checked_candidate_kind(2, pass).unwrap(),
                alias.then_some(TAG_INT_CONSTANT)
            );
            graph.validate_occurrence_membership(None, pass).unwrap();
            assert_eq!(graph.proven_dense_posting_tags(), None);
            let mut sweep = graph.checked_posting_sweep();
            for &id in graph.ids_by_tag(TAG_INT_CONSTANT) {
                assert_eq!(
                    sweep
                        .check_framing(TAG_INT_CONSTANT, id, pass, pass)
                        .unwrap(),
                    Some(TAG_INT_CONSTANT)
                );
            }
            sweep.finish(pass).unwrap();
            assert!(graph.postings_retain_kind(TAG_INT_CONSTANT));
        }
    }

    #[test]
    fn dense_registration_declines_truncated_framing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph");
        write_registration_graph(&path);
        let data_path = path.join("graph.nodedata");
        let mut data = std::fs::read(&data_path).unwrap();
        data.pop().unwrap();
        std::fs::write(data_path, data).unwrap();
        crate::manifest::GraphManifest::write_dir(&path).unwrap();
        let mut graph = Graph::load(&path).unwrap();
        let pass = || Ok::<(), ()>(());
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(false)
        );
        assert!(!graph.postings_retain_kind(TAG_INT_CONSTANT));
        assert_eq!(
            graph.check_dense_outgoing_registration(pass, pass),
            Ok(false)
        );
    }
}
