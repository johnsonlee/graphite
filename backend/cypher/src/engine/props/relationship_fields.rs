// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py.
use crate::value::Value;
use graphite_storage::graph::EdgeFamily;
use graphite_storage::Edge;

pub(in crate::engine) fn relationship_field(edge: &Edge, key: &str) -> Value {
    match (key, edge.family()) {
        (
            "kind",
            EdgeFamily::DataFlow
            | EdgeFamily::Type
            | EdgeFamily::ControlFlow
            | EdgeFamily::Resource,
        ) => edge.kind_name().map(Value::str).unwrap_or(Value::Null),
        ("virtual", EdgeFamily::Call) => Value::Bool(edge.is_virtual()),
        ("dynamic", EdgeFamily::Call) => Value::Bool(edge.is_dynamic()),
        _ => Value::Null,
    }
}
