//! Rust reader for Graphite's persisted WebGraph storage format.

pub mod bits;
pub mod bvgraph;
pub mod callsite_index;
pub mod columns;
pub mod completeness;
pub mod container;
pub mod facts;
#[rustfmt::skip]
pub mod field_ids;
pub mod fields;
pub mod graph;
pub mod interchange;
pub mod io;
pub mod javaser;
pub mod manifest;
pub mod metadata;
pub mod node;
// Generated from schema/node-records.txt and graph-files.txt by schema/generate.py.
#[rustfmt::skip]
mod schema_generated;
pub mod source;
pub mod strings;
pub mod types;

pub use container::{Bytes, Container, ContainerError};
pub use graph::{Edge, EdgeFamily, Graph, GraphError};
pub use node::{AnyValue, MethodDesc, Node, NodeId, NodeKind, StrId};
pub use source::{GraphSource, SourceError};
