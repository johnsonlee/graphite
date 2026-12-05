//! Semantic contracts for dataset definitions and individual fact records.
//!
//! The public data types are the wire contract shared by producers and consumers.
//! Registry access, storage reference lookup and record validation use traits.
//! A dataset writer checks all record references after reserving the inventory's
//! identities, allowing forward references without silently accepting missing ones.

mod model;
pub mod projection;
pub mod qualification;
mod registry;
mod selection;
pub mod system;
mod wire;

pub use model::*;
pub use registry::{RecordValidator, ReferenceResolver, Registry, SchemaRegistry, MAX_ELEMENTS};
pub use selection::{compile_selection, FactSelection, Predicate, Selection};
pub use wire::{decode_item, decode_record, encode_record, MAX_WIRE_BYTES};

#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    #[error("invalid schema: {0}")]
    Invalid(String),
    #[error("definition conflict for {0:?}")]
    Conflict(DefinitionId),
    #[error("missing definition {0:?}")]
    MissingDefinition(DefinitionId),
    #[error("unknown reference: {0}")]
    MissingReference(String),
    #[error("schema limit exceeded: {0}")]
    Limit(&'static str),
    #[error("invalid schema wire value: {0}")]
    Wire(#[from] serde_json::Error),
}

pub(crate) fn invalid(message: impl Into<String>) -> SchemaError {
    SchemaError::Invalid(message.into())
}
pub use wire::compact::{decode_stored_record, encode_stored_record, CompactFactRecord};
