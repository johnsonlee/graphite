//! Checked lookup domains for ordinary legacy metadata.
use super::MemberAnnotation;
use crate::node::{AnyValue, NodeReadError, StrId};
use crate::Graph;
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, OnceLock};

pub type MetadataReadError = NodeReadError<Infallible>;

impl Graph {
    /// Resolve an actually consumed metadata string with ordinary legacy semantics.
    pub fn metadata_string(&self, id: StrId) -> Result<&str, MetadataReadError> {
        if id as usize >= self.strings().len() {
            return Err(NodeReadError::Invalid {
                node: None,
                reason: format!("invalid metadata string ID {id}"),
            });
        }
        Ok(self.str(id))
    }

    /// Validate all string leaves of a value that will be completely materialized.
    pub fn validate_metadata_value(&self, value: &AnyValue) -> Result<(), MetadataReadError> {
        value.visit_string_ids(&mut |id| self.metadata_string(id).map(|_| ()))
    }

    pub fn checked_annotations(&self) -> Result<CheckedAnnotations<'_>, MetadataReadError> {
        let mut rows = HashMap::new();
        self.metadata.visit_member_annotations_keys(|index, key| {
            rows.insert(self.metadata_string(key)?, index);
            Ok(())
        })?;
        Ok(CheckedAnnotations { graph: self, rows })
    }

    /// The domain is established lazily, only when a class-origin lookup occurs.
    pub fn checked_origins(&self) -> CheckedOrigins<'_> {
        CheckedOrigins {
            graph: self,
            rows: None,
        }
    }
}

/// A borrowed lookup domain whose validated textual keys are tied to one graph.
/// Last stored textual key wins, without assuming dictionary ordering.
/// The concrete view carries this lifetime and validation invariant.
pub struct CheckedAnnotations<'a> {
    graph: &'a Graph,
    rows: HashMap<&'a str, usize>,
}

impl<'a> CheckedAnnotations<'a> {
    pub fn get(&self, class: &str, member: &str) -> &'a [MemberAnnotation] {
        self.get_key(&format!("{class}#{member}"))
    }

    pub fn get_key(&self, key: &str) -> &'a [MemberAnnotation] {
        self.rows
            .get(key)
            .map(|&index| self.graph.metadata.member_annotations[index].1.as_slice())
            .unwrap_or(&[])
    }

    /// Raw groups in stored order, for consumers whose admission examines every row.
    pub fn raw_groups(&self) -> impl Iterator<Item = (&'a str, &'a [MemberAnnotation])> + '_ {
        self.graph
            .metadata
            .member_annotations
            .iter()
            .map(|(key, values)| (self.graph.str(*key), values.as_slice()))
    }
}

/// An operation-local borrowed lookup domain, initialized on its first lookup.
/// Its graph lifetime and established key domain are the view contract.
pub struct CheckedOrigins<'a> {
    graph: &'a Graph,
    rows: Option<HashMap<&'a str, usize>>,
}

impl<'a> CheckedOrigins<'a> {
    pub fn get(&mut self, class: &str) -> Result<Option<&'a str>, MetadataReadError> {
        if self.rows.is_none() {
            let mut rows = HashMap::new();
            self.graph.metadata.visit_class_origins_keys(|index, key| {
                rows.insert(self.graph.metadata_string(key)?, index);
                Ok(())
            })?;
            self.rows = Some(rows);
        }
        self.rows
            .as_ref()
            .and_then(|rows| rows.get(class))
            .map(|&index| {
                self.graph
                    .metadata_string(self.graph.metadata.class_origins[index].1)
            })
            .transpose()
    }
}

/// A validated lookup domain tied to a pinned, immutable graph generation.
///
/// `Graph::metadata` remains publicly mutable, so a proof cannot safely live on
/// `Graph` itself. This owner keeps an Arc alive for every access to the proof;
/// callers cannot obtain mutable access to that graph while the owner exists.
/// Only successful key validation is published. Payloads remain checked by the
/// consumer that selects them, and no error or query answer is cached.
/// The concrete owner represents this lifetime and validation invariant.
pub struct CheckedMetadata {
    graph: Arc<Graph>,
    annotations: OnceLock<HashMap<Box<str>, usize>>,
    #[cfg(test)]
    annotation_builds: std::sync::atomic::AtomicUsize,
}

impl CheckedMetadata {
    pub fn new(graph: Arc<Graph>) -> Self {
        Self {
            graph,
            annotations: OnceLock::new(),
            #[cfg(test)]
            annotation_builds: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn annotations(
        &self,
        class: &str,
        member: &str,
    ) -> Result<&[MemberAnnotation], MetadataReadError> {
        if self.annotations.get().is_none() {
            #[cfg(test)]
            self.annotation_builds
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut rows = HashMap::new();
            self.graph
                .metadata
                .visit_member_annotations_keys(|index, key| {
                    rows.insert(Box::<str>::from(self.graph.metadata_string(key)?), index);
                    Ok(())
                })?;
            // Concurrent first readers may finish the same immutable domain.
            // Only a complete successful index can win publication.
            let _ = self.annotations.set(rows);
        }
        let key = format!("{class}#{member}");
        Ok(self
            .annotations
            .get()
            .expect("a successful domain was published")
            .get(key.as_str())
            .map(|&index| self.graph.metadata.member_annotations[index].1.as_slice())
            .unwrap_or(&[]))
    }

    #[cfg(test)]
    pub(crate) fn annotation_builds(&self) -> usize {
        self.annotation_builds
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}
