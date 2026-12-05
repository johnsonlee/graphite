//! Opt-in portable projection of the 17 historical node-record kinds.
//! A caller provides a verified frame and the dictionary, references and sidecars of its pinned base.

use super::{AnyValue, MethodDesc, Node, NodeId, NodeKind, StrId};
use crate::facts::FactError;
use graphite_schema::{Definition, FactRecord, NodeRef, RecordRef, Registry, TreeToken, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

mod budget;
pub(crate) use budget::BoundedProjection;
mod generated;
mod literal;
#[cfg(test)]
pub(super) mod tests;

pub trait ProjectionContext {
    /// Attribution of the output record, independent of a mutable graph registry name.
    fn scope(&self) -> &str;
    /// Immutable binding of the local IDs in the historical graph.
    fn base_binding(&self) -> &str;
    fn node_version(&self) -> u8;
    fn string(&self, id: StrId) -> Result<&str, FactError>;
    fn require_node(&self, id: NodeId) -> Result<(), FactError>;
    /// Account for values about to be allocated and bytes about to be copied into a single output row.
    fn reserve(&self, _elements: usize, _bytes: usize) -> Result<(), FactError> {
        Ok(())
    }
    /// Read the pinned, validated sidecar. If it is absent, both answers are unknown.
    fn call_site_metadata(&self, id: NodeId) -> Result<(Option<i32>, Option<NodeId>), FactError>;
}

/// Stable definition identities and complete role contracts, indexed by the historical tag.
pub fn definitions() -> &'static [Definition] {
    static DEFINITIONS: OnceLock<Vec<Definition>> = OnceLock::new();
    DEFINITIONS.get_or_init(|| {
        serde_json::from_str(include_str!("legacy_definitions.json"))
            .expect("generated legacy node definitions must match the portable schema")
    })
}

/// Project a record already validated against the enclosing inventory. Missing strings, dangling
/// references, invalid sidecars and values outside the portable limits are explicit failures.
pub fn project(node: &Node, cx: &impl ProjectionContext) -> Result<FactRecord, FactError> {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    let budget = BoundedProjection::new(cx);
    let cx = &budget;
    cx.reserve(0, cx.scope().len())?;
    let definition = &definitions()[usize::from(node.tag())];
    let mut roles = BTreeMap::from([("source_node".to_owned(), bound_node(cx, node.id)?)]);
    generated::project_kind(cx, node, |key, value| {
        roles.insert(key.to_owned(), value);
    })?;
    let record = FactRecord {
        reference: RecordRef {
            scope: cx.scope().to_owned(),
            definition: definition.id.clone(),
            id: node.id.to_string(),
        },
        roles,
    };
    REGISTRY
        .get_or_init(|| {
            Registry::new(definitions().iter().cloned())
                .expect("invalid generated role definitions")
        })
        .validate_structure(&record)?;
    // Escaping, keys and tagged wrappers contribute to the exact wire size.
    // This final check runs only on an explicitly projected fact.
    graphite_schema::encode_record(&record)?;
    Ok(record)
}

pub(crate) fn text(cx: &impl ProjectionContext, id: StrId) -> Result<Value, FactError> {
    let string = cx.string(id)?;
    cx.reserve(0, string.len())?;
    Ok(Value::String(string.to_owned()))
}

fn bound_node(cx: &impl ProjectionContext, id: NodeId) -> Result<Value, FactError> {
    cx.reserve(0, cx.base_binding().len())?;
    Ok(Value::NodeRef(NodeRef {
        scope: cx.base_binding().to_owned(),
        id,
    }))
}

pub(crate) fn checked_node(cx: &impl ProjectionContext, id: NodeId) -> Result<Value, FactError> {
    cx.require_node(id)?;
    bound_node(cx, id)
}

fn named<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Record(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn field_value(
    cx: &impl ProjectionContext,
    declaring: StrId,
    name: StrId,
    ty: StrId,
) -> Result<Value, FactError> {
    Ok(named([
        ("declaring_class", text(cx, declaring)?),
        ("name", text(cx, name)?),
        ("type", text(cx, ty)?),
    ]))
}

pub(crate) fn method_value(
    cx: &impl ProjectionContext,
    method: &MethodDesc,
) -> Result<Value, FactError> {
    cx.reserve(method.parameter_types.len(), 0)?;
    let parameters = method
        .parameter_types
        .iter()
        .map(|id| text(cx, *id))
        .collect::<Result<_, _>>()?;
    Ok(named([
        ("declaring_class", text(cx, method.declaring_class)?),
        ("name", text(cx, method.name)?),
        ("parameter_types", Value::List(parameters)),
        ("return_type", text(cx, method.return_type)?),
    ]))
}

fn node_list(cx: &impl ProjectionContext, values: &[NodeId]) -> Result<Value, FactError> {
    cx.reserve(values.len(), 0)?;
    Ok(Value::List(
        values
            .iter()
            .map(|id| checked_node(cx, *id))
            .collect::<Result<_, _>>()?,
    ))
}

fn verify_origin(ordinal: Option<i32>, origin: Option<NodeId>) -> Result<(), FactError> {
    if origin.is_some() && ordinal.is_none_or(|v| v >= 0) {
        return Err(FactError::Integrity(
            "a derived call-site origin requires a negative ordinal".into(),
        ));
    }
    Ok(())
}

pub(crate) fn literal(cx: &impl ProjectionContext, value: &AnyValue) -> Result<Value, FactError> {
    let mut tokens = Vec::new();
    literal::append_literal(cx, value, 0, &mut tokens)?;
    Ok(Value::ListTree(tokens))
}

fn literal_list(cx: &impl ProjectionContext, values: &[AnyValue]) -> Result<Value, FactError> {
    cx.reserve(values.len(), 0)?;
    Ok(Value::List(
        values
            .iter()
            .map(|v| literal(cx, v))
            .collect::<Result<_, _>>()?,
    ))
}

fn attributes(
    cx: &impl ProjectionContext,
    values: &[(StrId, AnyValue)],
) -> Result<Value, FactError> {
    cx.reserve(values.len(), 0)?;
    let mut entries = Vec::with_capacity(values.len());
    for (key, v) in values {
        // v1's empty dictionary string is the JVM annotation-null sentinel. Other v1 strings
        // and every explicitly tagged v2/v3 string (including "") retain their exact spelling.
        let value = if cx.node_version() == 1
            && matches!(v, AnyValue::Str(id) if cx.string(*id)?.is_empty())
        {
            literal(cx, &AnyValue::Null)?
        } else {
            literal(cx, v)?
        };
        entries.push(named([("key", text(cx, *key)?), ("value", value)]));
    }
    Ok(Value::List(entries))
}
