//! Node/relationship/method property access — `NodePropertyAccessor` parity.

use crate::value::{EdgeRef, MethodRef, NodeRef, Value};
use graphite_storage::graph::EdgeFamily;
use graphite_storage::node::*;
use graphite_storage::{AnyValue, Graph, MethodDesc};
use indexmap::IndexMap;
use std::sync::Arc;

pub fn any_to_value(g: &Graph, v: &AnyValue) -> Value {
    match v {
        AnyValue::Int(i) => Value::Int(*i as i64),
        AnyValue::Long(l) => Value::Int(*l),
        AnyValue::Str(s) => Value::str(g.str(*s)),
        AnyValue::Float(f) => Value::Float32(*f),
        AnyValue::Double(d) => Value::Float(*d),
        AnyValue::Bool(b) => Value::Bool(*b),
        AnyValue::Null => Value::Null,
        AnyValue::EnumRef {
            enum_class,
            enum_name,
        } => Value::str(format!("{}.{}", g.str(*enum_class), g.str(*enum_name))),
        AnyValue::List(items) => Value::list(items.iter().map(|i| any_to_value(g, i)).collect()),
    }
}

/// Kotlin `EnumValueReference.toString()` — a data class: `EnumValueReference(enumClass=..., enumName=...)`.
pub fn any_to_kotlin_string(g: &Graph, v: &AnyValue) -> String {
    match v {
        AnyValue::Int(i) => i.to_string(),
        AnyValue::Long(l) => l.to_string(),
        AnyValue::Str(s) => g.str(*s).to_string(),
        AnyValue::Float(f) => crate::semantics::java_double_to_string(*f as f64),
        AnyValue::Double(d) => crate::semantics::java_double_to_string(*d),
        AnyValue::Bool(b) => b.to_string(),
        AnyValue::Null => "null".to_string(),
        AnyValue::EnumRef {
            enum_class,
            enum_name,
        } => format!(
            "EnumValueReference(enumClass={}, enumName={})",
            g.str(*enum_class),
            g.str(*enum_name)
        ),
        AnyValue::List(items) => {
            let parts: Vec<String> = items.iter().map(|i| any_to_kotlin_string(g, i)).collect();
            format!("[{}]", parts.join(", "))
        }
    }
}

fn sig(g: &Graph, m: &MethodDesc) -> Value {
    Value::str(m.signature(g.strings()))
}

fn s(g: &Graph, id: StrId) -> Value {
    Value::str(g.str(id))
}

fn type_info(table: &graphite_storage::types::DeclaredTypes, id: usize) -> Value {
    let t = table.type_expr(id);
    let mut map = IndexMap::new();
    map.insert("kind".into(), Value::str(t.kind));
    if !t.name.is_empty() {
        map.insert("name".into(), Value::str(t.name));
    }
    if !t.scope.is_empty() {
        map.insert("scope".into(), Value::str(t.scope));
    }
    if let Some(owner) = t.owner {
        map.insert("owner".into(), type_info(table, owner));
    }
    if let Some(component) = t.component {
        map.insert("component".into(), type_info(table, component));
    }
    if !t.variance.is_empty() {
        map.insert("variance".into(), Value::str(t.variance));
    }
    map.insert(
        "arguments".into(),
        Value::list(t.arguments.iter().map(|id| type_info(table, *id)).collect()),
    );
    Value::map(map)
}

fn declared_method<'a>(
    g: &'a Graph,
    m: &MethodDesc,
) -> Option<(
    &'a graphite_storage::types::DeclaredTypes,
    graphite_storage::types::MethodView<'a>,
)> {
    let table = g.declared_types()?;
    Some((table, table.method(m, g.strings())?))
}

/// Only fields, parameters and returns carry declarations, so the tag decides before the table is
/// touched: a CallSite aggregation or a constant scan never pays the table's first read.
pub fn has_declared_types_for_tag(g: &Graph, tag: u8) -> bool {
    g.declared_members_present(tag)
}

pub(super) fn declaration_bearing(node: &Node) -> bool {
    matches!(
        node.kind,
        NodeKind::Field { .. } | NodeKind::Parameter { .. } | NodeKind::Return { .. }
    )
}

fn declared_node_type(g: &Graph, node: &Node) -> Option<usize> {
    if !declaration_bearing(node) {
        return None;
    }
    g.declared_types()?.node_type_id(node, g.strings())
}

pub(super) fn has_declared_node_type(g: &Graph, node: &Node) -> bool {
    declared_node_type(g, node).is_some()
}

/// Declaration-bearing nodes have two possible key sets. Reading those sets
/// requires member binding, never rendering or expanding the bound type tree.
pub fn node_keys(g: &Graph, node: &Node) -> Vec<String> {
    let fixed: &[&str] = match &node.kind {
        NodeKind::Field {
            declaring_class,
            name,
            field_type,
            ..
        } => {
            for id in [name, field_type, declaring_class] {
                let _ = g.str(*id);
            }
            listed_keys(TAG_FIELD_NODE)
        }
        NodeKind::Parameter {
            method, param_type, ..
        } => {
            let _ = g.str(*param_type);
            check_method_signature_strings(g, method);
            listed_keys(TAG_PARAMETER_NODE)
        }
        NodeKind::Return {
            method,
            actual_type,
        } => {
            check_method_signature_strings(g, method);
            if let Some(id) = actual_type {
                let _ = g.str(*id);
            }
            listed_keys(TAG_RETURN_NODE)
        }
        _ => return node_properties(g, node).into_keys().collect(),
    };
    let mut keys: Vec<String> = fixed.iter().map(|key| (*key).to_owned()).collect();
    if has_declared_node_type(g, node) {
        keys.extend(["generic_type", "type_info"].map(str::to_owned));
    }
    keys
}

fn check_method_signature_strings(g: &Graph, method: &MethodDesc) {
    let _ = g.str(method.declaring_class);
    let _ = g.str(method.name);
    for parameter in &method.parameter_types {
        let _ = g.str(*parameter);
    }
}

fn declared_node_property(g: &Graph, node: &Node, key: &str) -> Value {
    declared_node_type(g, node)
        .map(|id| {
            let table = g.declared_types().unwrap();
            if key == "generic_type" {
                Value::str(table.render(id))
            } else {
                type_info(table, id)
            }
        })
        .unwrap_or(Value::Null)
}

fn generic_method_property(g: &Graph, m: &MethodDesc, key: &str) -> Value {
    let Some((table, types)) = declared_method(g, m) else {
        return Value::Null;
    };
    project_generic_method_property(table, &types, key)
}

/// A full Method map shares one exact declaration binding across its properties.
/// No projected values or descriptor strings survive beyond the returned map.
fn project_generic_method_property(
    table: &graphite_storage::types::DeclaredTypes,
    types: &graphite_storage::types::MethodView<'_>,
    key: &str,
) -> Value {
    match key {
        "generic_return_type" => Value::str(table.render(types.returns)),
        "generic_parameter_types" => Value::list(
            types
                .parameters
                .iter()
                .map(|id| Value::str(table.render(id)))
                .collect(),
        ),
        "return_type_info" => type_info(table, types.returns),
        "parameter_type_info" => Value::list(
            types
                .parameters
                .iter()
                .map(|id| type_info(table, id))
                .collect(),
        ),
        "type_parameters" => Value::list(
            types
                .type_parameters
                .iter()
                .map(|p| {
                    Value::map(IndexMap::from([
                        ("name".into(), Value::str(p.name)),
                        ("scope".into(), Value::str(p.scope)),
                        (
                            "bounds".into(),
                            Value::list(
                                p.bounds
                                    .iter()
                                    .map(|id| Value::str(table.render(*id)))
                                    .collect(),
                            ),
                        ),
                        (
                            "bound_info".into(),
                            Value::list(p.bounds.iter().map(|id| type_info(table, *id)).collect()),
                        ),
                    ]))
                })
                .collect(),
        ),
        _ => Value::Null,
    }
}

pub const GENERIC_METHOD_KEYS: [&str; 5] = [
    "generic_return_type",
    "generic_parameter_types",
    "return_type_info",
    "parameter_type_info",
    "type_parameters",
];

pub(super) fn node_property_is_null(g: &Graph, node: &Node, key: &str) -> bool {
    if matches!(key, "generic_type" | "type_info")
        && matches!(
            node.kind,
            NodeKind::Field { .. } | NodeKind::Parameter { .. } | NodeKind::Return { .. }
        )
    {
        return !has_declared_node_type(g, node);
    }
    // Annotation properties are dynamic and can use a generic property's name.
    node_property(g, node, key).is_null()
}

pub(super) fn method_property_is_null(
    g: &Graph,
    method: &MethodDesc,
    key: &str,
    graph_id: Option<&str>,
) -> bool {
    if GENERIC_METHOD_KEYS.contains(&key) {
        return declared_method(g, method).is_none();
    }
    method_property(g, method, key, graph_id).is_null()
}

/// `getProperty(node, key)`.
pub fn node_property(g: &Graph, node: &Node, key: &str) -> Value {
    if key == "id" {
        return Value::Int(node.id as i64);
    }
    let v = kind_property(g, node, key);
    if !v.is_null() {
        return v;
    }
    if key == "type" {
        return Value::str(node.type_name());
    }
    Value::Null
}

/// Kotlin `Map.toString()` of the annotation values: `{k=v, k2=v2}`.
pub fn annotation_values_to_string(g: &Graph, values: &[(StrId, AnyValue)]) -> String {
    let mut out = String::from("{");
    for (i, (k, v)) in values.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(g.str(*k));
        out.push('=');
        out.push_str(&any_to_kotlin_string(g, v));
    }
    out.push('}');
    out
}

/// `getAllProperties(node)` — fixed map including `id`, excluding `type`.
pub fn node_properties(g: &Graph, node: &Node) -> IndexMap<String, Value> {
    node_properties_impl(g, node, true)
}

fn check_method_detail_strings(g: &Graph, method: &MethodDesc) {
    // Formatting the discarded signature/descriptor used to read these IDs.
    // Preserve their bounds failures, in the same order, without building strings.
    for &parameter in &method.parameter_types {
        let _ = g.str(parameter);
    }
    let _ = g.str(method.return_type);
}

fn node_properties_impl(
    g: &Graph,
    node: &Node,
    include_call_site_method_details: bool,
) -> IndexMap<String, Value> {
    let mut m = IndexMap::new();
    m.insert("id".to_string(), Value::Int(node.id as i64));
    put_kind_properties(g, node, include_call_site_method_details, &mut m);
    if let Some(id) = declared_node_type(g, node) {
        let table = g.declared_types().unwrap();
        m.insert("generic_type".into(), Value::str(table.render(id)));
        m.insert("type_info".into(), type_info(table, id));
    }
    m
}

/// `CypherExecutor.nodeToMap` — the shape a node takes in a query result.
/// Signature and descriptor fields are excluded and null values are dropped, as Gson does.
pub fn node_result_properties(g: &Graph, node: &Node) -> IndexMap<String, Value> {
    let mut m = node_display_properties(g, node);
    m.retain(|_, v| !v.is_null());
    m
}

/// The same map before null-valued keys are dropped.
///
/// JSON output never shows those keys, because Gson omits nulls — but `toString()` does,
/// so `graphite query` prints `line=null` in its text and CSV output. The two views come
/// apart only here.
pub fn node_display_properties(g: &Graph, node: &Node) -> IndexMap<String, Value> {
    let mut m = node_properties_impl(g, node, false);
    // The projection's `detail` properties: a method's signature and descriptor, under any
    // kind (annotation values can use these names too), and a local variable's method.
    remove_details(node, &mut m);
    m
}

// What a query sees of each kind (its property reads, its property map, its labels and the names
// a pattern may use for it), generated from `backend/storage/schema/projection.txt`:
// `kind_property`, `put_kind_properties`, `remove_details`, `listed_keys`, `node_labels`, `label_tags`.
include!("props_generated.rs");

pub fn is_method_label(label: &str) -> bool {
    label.eq_ignore_ascii_case("method")
}

pub fn rel_property(g: &Graph, rel: EdgeRef, key: &str, graph_id: Option<&str>) -> Value {
    let e = &rel.edge;
    match key {
        "type" => Value::str(e.rel_type()),
        "kind" => match e.family() {
            EdgeFamily::Call => Value::Null,
            _ => e.kind_name().map(Value::str).unwrap_or(Value::Null),
        },
        "virtual" if e.family() == EdgeFamily::Call => Value::Bool(e.is_virtual()),
        "dynamic" if e.family() == EdgeFamily::Call => Value::Bool(e.is_dynamic()),
        "graphId" => graph_id.map(Value::str).unwrap_or(Value::Null),
        _ => {
            let _ = g;
            Value::Null
        }
    }
}

pub fn method_properties(
    g: &Graph,
    m: &MethodDesc,
    graph_id: Option<&str>,
) -> IndexMap<String, Value> {
    let mut map = IndexMap::new();
    map.insert("signature".to_string(), sig(g, m));
    map.insert("class".to_string(), s(g, m.declaring_class));
    map.insert("name".to_string(), s(g, m.name));
    map.insert(
        "parameter_types".to_string(),
        Value::list(m.parameter_types.iter().map(|p| s(g, *p)).collect()),
    );
    map.insert("return_type".to_string(), s(g, m.return_type));
    if let Some((table, types)) = declared_method(g, m) {
        for key in GENERIC_METHOD_KEYS {
            map.insert(
                key.into(),
                project_generic_method_property(table, &types, key),
            );
        }
    }
    if let Some(gid) = graph_id {
        map.insert("graphId".to_string(), Value::str(gid));
    }
    map
}

pub fn method_property(g: &Graph, m: &MethodDesc, key: &str, graph_id: Option<&str>) -> Value {
    match key {
        "signature" => sig(g, m),
        "class" => s(g, m.declaring_class),
        "name" => s(g, m.name),
        "parameter_types" => Value::list(m.parameter_types.iter().map(|p| s(g, *p)).collect()),
        "return_type" => s(g, m.return_type),
        "generic_return_type"
        | "generic_parameter_types"
        | "return_type_info"
        | "parameter_type_info"
        | "type_parameters" => generic_method_property(g, m, key),
        "graphId" => graph_id.map(Value::str).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

#[allow(dead_code)]
fn _unused(_: NodeRef, _: MethodRef, _: Arc<str>) {}

#[cfg(test)]
#[path = "props_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "projection_contract_tests.rs"]
mod projection_contract_tests;

#[cfg(test)]
#[path = "method_map_tests.rs"]
mod method_map_tests;
