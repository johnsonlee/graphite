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
