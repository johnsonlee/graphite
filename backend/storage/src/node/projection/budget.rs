//! Lower bounds on a row's portable size, checked before materializing dictionary strings,
//! scoped references or repeated roles. The serializer checks the exact escaped wire size.

use super::*;
use graphite_schema::{SchemaError, MAX_ELEMENTS, MAX_WIRE_BYTES};
use std::cell::Cell;

pub(crate) struct BoundedProjection<'a, C> {
    inner: &'a C,
    remaining: Cell<(usize, usize)>,
}

impl<'a, C: ProjectionContext> BoundedProjection<'a, C> {
    pub(crate) fn new(inner: &'a C) -> Self {
        Self {
            inner,
            remaining: Cell::new((MAX_ELEMENTS, MAX_WIRE_BYTES)),
        }
    }

    pub(crate) fn reset(&self) {
        self.remaining.set((MAX_ELEMENTS, MAX_WIRE_BYTES));
    }
}

impl<C: ProjectionContext> ProjectionContext for BoundedProjection<'_, C> {
    fn scope(&self) -> &str {
        self.inner.scope()
    }
    fn base_binding(&self) -> &str {
        self.inner.base_binding()
    }
    fn node_version(&self) -> u8 {
        self.inner.node_version()
    }
    fn string(&self, id: StrId) -> Result<&str, FactError> {
        self.inner.string(id)
    }
    fn require_node(&self, id: NodeId) -> Result<(), FactError> {
        self.inner.require_node(id)
    }
    fn call_site_metadata(&self, id: NodeId) -> Result<(Option<i32>, Option<NodeId>), FactError> {
        self.inner.call_site_metadata(id)
    }
    fn reserve(&self, elements: usize, bytes: usize) -> Result<(), FactError> {
        self.inner.reserve(elements, bytes)?;
        let (available_elements, available_bytes) = self.remaining.get();
        let elements_left = available_elements
            .checked_sub(elements)
            .ok_or(SchemaError::Limit("fields and values per item"))?;
        let bytes_left = available_bytes
            .checked_sub(bytes)
            .ok_or(SchemaError::Limit("projected record bytes"))?;
        self.remaining.set((elements_left, bytes_left));
        Ok(())
    }
}
