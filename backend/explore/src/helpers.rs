//! REST-shaped node/edge maps, subgraph traversal and class overview.
//!
//! These shapes differ from the Cypher materialization: `/api/.../node/{id}` returns
//! `type`/`id`/`label` plus display-oriented fields, while Cypher returns raw properties.

use graphite_storage::graph::EdgeFamily;
use graphite_storage::node::*;
use graphite_storage::{AnyValue, Edge, Graph, Node, NodeId};
use serde_json::{json, Map, Number, Value as J};

pub const MAX_SUBGRAPH_NODES: usize = 2000;
pub const MAX_SUBGRAPH_EDGES: usize = 5000;
pub const MAX_SUBGRAPH_DEPTH: i64 = 4;
pub const DEFAULT_SUBGRAPH_DEPTH: i64 = 2;
pub const DEFAULT_EDGE_LIMIT: i64 = 200;
pub const MAX_EDGE_LIMIT: i64 = 2000;
pub const DEFAULT_OVERVIEW_LIMIT: i64 = 200;
pub const MAX_OVERVIEW_LIMIT: i64 = 1000;
/// `(labels)-[type]->(labels)` patterns a schema description lists, most frequent first.
pub const DEFAULT_SCHEMA_PATTERN_LIMIT: i64 = 50;
pub const MAX_SCHEMA_PATTERN_LIMIT: i64 = 1000;
pub const MAX_OVERVIEW_CALL_SITES: usize = 100_000;
pub const MAX_OVERVIEW_EDGES: usize = 50_000;
pub const MAX_OVERVIEW_CLASSES: usize = 20_000;

/// Kotlin `TypeDescriptor.simpleName` — everything after the last dot.
fn simple_name(fqcn: &str) -> &str {
    match fqcn.rfind('.') {
        Some(i) => &fqcn[i + 1..],
        None => fqcn,
    }
}

fn any_json(g: &Graph, v: &AnyValue) -> J {
    match v {
        AnyValue::Int(i) => J::Number(Number::from(*i as i64)),
        AnyValue::Long(l) => J::Number(Number::from(*l)),
        AnyValue::Str(s) => J::String(g.str(*s).to_string()),
        AnyValue::Float(f) => Number::from_f64(*f as f64)
            .map(J::Number)
            .unwrap_or(J::Null),
        AnyValue::Double(d) => Number::from_f64(*d).map(J::Number).unwrap_or(J::Null),
        AnyValue::Bool(b) => J::Bool(*b),
        AnyValue::Null => J::Null,
        AnyValue::EnumRef {
            enum_class,
            enum_name,
        } => J::String(format!("{}.{}", g.str(*enum_class), g.str(*enum_name))),
        AnyValue::List(items) => J::Array(items.iter().map(|i| any_json(g, i)).collect()),
    }
}

/// Gson drops null map values, so we mirror that by omitting them.
fn put(map: &mut Map<String, J>, key: &str, value: J) {
    if !value.is_null() {
        map.insert(key.to_string(), value);
    }
}

mod generated;
pub use generated::{edge_to_map, node_to_map};

fn declared_fields(g: &Graph, node: &Node, m: &mut Map<String, J>) {
    // Declared type projections contain only nulls, strings, lists and maps.
    fn declared_json(v: &graphite_cypher::Value) -> J {
        use graphite_cypher::Value;
        match v {
            Value::Str(s) => json!(s.as_ref()),
            Value::List(items) => J::Array(items.iter().map(declared_json).collect()),
            Value::Map(items) => J::Object(
                items
                    .iter()
                    .map(|(key, value)| (key.clone(), declared_json(value)))
                    .collect(),
            ),
            _ => J::Null,
        }
    }
    for &key in generated::DECLARATION_KEYS {
        put(
            m,
            key,
            declared_json(&graphite_cypher::engine::props::node_property(g, node, key)),
        );
    }
    // A table that failed to read is not a node without declarations: the detail says so
    // beside the nulls instead of passing damaged declaration data off as absent metadata.
    if let Some(error) = g.declared_types_error() {
        put(m, "declared_types_error", json!(error.to_string()));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Both,
    Outgoing,
    Incoming,
}

impl Direction {
    pub fn parse(raw: Option<&str>) -> Option<Direction> {
        match raw.map(|s| s.to_ascii_lowercase()).as_deref() {
            None | Some("both") => Some(Direction::Both),
            Some("outgoing") => Some(Direction::Outgoing),
            Some("incoming") => Some(Direction::Incoming),
            _ => None,
        }
    }
    fn outgoing(self) -> bool {
        self != Direction::Incoming
    }
    fn incoming(self) -> bool {
        self != Direction::Outgoing
    }
}

/// Depth-first subgraph expansion. Edges are recorded even when the target is already
/// visited or the node cap has been reached, matching the Kotlin traversal.
pub fn build_subgraph(
    g: &Graph,
    center: NodeId,
    depth: i64,
    direction: Direction,
) -> Result<J, NodeReadError<std::convert::Infallible>> {
    let mut nodes: Vec<J> = Vec::new();
    let mut edges: Vec<J> = Vec::new();
    let mut visited: std::collections::HashSet<NodeId> = std::collections::HashSet::new();
    visit(
        g,
        center,
        depth,
        direction,
        &mut nodes,
        &mut edges,
        &mut visited,
    )?;
    Ok(json!({ "nodes": nodes, "edges": edges }))
}

fn visit(
    g: &Graph,
    id: NodeId,
    remaining: i64,
    direction: Direction,
    nodes: &mut Vec<J>,
    edges: &mut Vec<J>,
    visited: &mut std::collections::HashSet<NodeId>,
) -> Result<(), NodeReadError<std::convert::Infallible>> {
    if nodes.len() >= MAX_SUBGRAPH_NODES || !visited.insert(id) || remaining < 0 {
        return Ok(());
    }
    let node = match g.checked_node(id, || Ok::<_, std::convert::Infallible>(()))? {
        Some(n) => n,
        None => return Ok(()),
    };
    nodes.push(node_to_map(g, &node));
    if remaining <= 0 {
        return Ok(());
    }
    if direction.outgoing() {
        for e in g.outgoing(id) {
            if edges.len() >= MAX_SUBGRAPH_EDGES {
                break;
            }
            edges.push(edge_to_map(&e));
            visit(g, e.to, remaining - 1, direction, nodes, edges, visited)?;
        }
    }
    if direction.incoming() {
        for e in g.incoming(id) {
            if edges.len() >= MAX_SUBGRAPH_EDGES {
                break;
            }
            edges.push(edge_to_map(&e));
            visit(g, e.from, remaining - 1, direction, nodes, edges, visited)?;
        }
    }
    Ok(())
}

/// `/api/overview` — class nodes sized by call-site count, edges by call weight.
pub fn build_class_overview(
    g: &Graph,
    limit: i64,
) -> Result<J, graphite_storage::metadata::MetadataReadError> {
    let limit = limit.max(0) as usize;
    match g.class_overview.as_ref() {
        Some(o) => {
            let classes: Vec<(String, i32)> = o
                .classes
                .iter()
                .take(limit)
                .map(|(s, c)| Ok((g.metadata_string(*s)?.to_string(), *c)))
                .collect::<Result<_, graphite_storage::metadata::MetadataReadError>>()?;
            let top: std::collections::HashSet<&str> =
                classes.iter().map(|(c, _)| c.as_str()).collect();
            let mut edges = Vec::new();
            for (from, to, count) in &o.edges {
                let f = g.metadata_string(*from)?;
                let t = g.metadata_string(*to)?;
                if top.contains(f) && top.contains(t) {
                    edges.push(json!({"from": f, "to": t, "type": "Call", "weight": count}));
                }
            }
            Ok(overview_json(classes, edges))
        }
        None => build_class_overview_from_call_sites(g, limit),
    }
}

fn overview_json(classes: Vec<(String, i32)>, edges: Vec<J>) -> J {
    let nodes: Vec<J> = classes
        .iter()
        .map(|(c, count)| {
            json!({
                "id": c,
                "type": "Class",
                "label": simple_name(c),
                "fullName": c,
                "callSites": count,
            })
        })
        .collect();
    json!({ "nodes": nodes, "edges": edges })
}

fn build_class_overview_from_call_sites(
    g: &Graph,
    limit: usize,
) -> Result<J, graphite_storage::metadata::MetadataReadError> {
    use std::collections::HashMap;
    let mut class_counts: HashMap<String, i32> = HashMap::new();
    let mut edge_counts: HashMap<(String, String), i32> = HashMap::new();
    for &id in g
        .ids_by_tag(TAG_CALL_SITE_NODE)
        .iter()
        .take(MAX_OVERVIEW_CALL_SITES)
    {
        let missing = || NodeReadError::Invalid {
            node: Some(id),
            reason: "overview posting references a missing node".into(),
        };
        let tag = g
            .checked_endpoint_kind(id, || Ok(()), || Ok(()))?
            .ok_or_else(missing)?;
        // A historical posting may refer to a replacement of another kind.
        if tag != TAG_CALL_SITE_NODE {
            continue;
        }
        if !g.validate_node_record(id, || Ok(()))? {
            return Err(missing());
        }
        let s = g.call_site_strings(id).ok_or_else(missing)?;
        let caller = g.str(s.caller_class).to_string();
        let callee = g.str(s.callee_class).to_string();
        increment_bounded(&mut class_counts, caller.clone(), MAX_OVERVIEW_CLASSES);
        increment_bounded(&mut class_counts, callee.clone(), MAX_OVERVIEW_CLASSES);
        if caller != callee {
            increment_bounded(&mut edge_counts, (caller, callee), MAX_OVERVIEW_EDGES);
        }
    }
    let mut classes: Vec<(String, i32)> = class_counts.into_iter().collect();
    classes.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    classes.truncate(limit);
    let top: std::collections::HashSet<String> = classes.iter().map(|(c, _)| c.clone()).collect();
    let mut edges: Vec<((String, String), i32)> = edge_counts
        .into_iter()
        .filter(|((f, t), _)| top.contains(f) && top.contains(t))
        .collect();
    edges.sort_by(|a, b| a.0 .0.cmp(&b.0 .0).then(a.0 .1.cmp(&b.0 .1)));
    let edges: Vec<J> = edges
        .into_iter()
        .map(|((f, t), c)| json!({"from": f, "to": t, "type": "Call", "weight": c}))
        .collect();
    Ok(overview_json(classes, edges))
}

/// Only add a new key while under the cap; existing keys always increment.
fn increment_bounded<K: std::hash::Hash + Eq>(
    counts: &mut std::collections::HashMap<K, i32>,
    key: K,
    max_keys: usize,
) {
    match counts.get_mut(&key) {
        Some(v) => *v += 1,
        None => {
            if counts.len() < max_keys {
                counts.insert(key, 1);
            }
        }
    }
}

/// Split a total limit across graphs: the first `total % n` graphs get one extra.
pub fn distributed_limits(graph_count: usize, total: i64) -> Vec<i64> {
    if graph_count == 0 {
        return Vec::new();
    }
    let base = total / graph_count as i64;
    let extra = total % graph_count as i64;
    (0..graph_count)
        .map(|i| base + if (i as i64) < extra { 1 } else { 0 })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_name_falls_back_to_whole_string() {
        assert_eq!(simple_name("com.example.Foo"), "Foo");
        assert_eq!(simple_name("Foo"), "Foo");
    }

    #[test]
    fn limits_are_distributed_with_remainder_first() {
        assert_eq!(distributed_limits(3, 10), vec![4, 3, 3]);
        assert_eq!(distributed_limits(2, 10), vec![5, 5]);
        assert_eq!(distributed_limits(0, 10), Vec::<i64>::new());
    }

    #[test]
    fn direction_parsing_is_case_insensitive() {
        assert!(Direction::parse(None).is_some());
        assert!(Direction::parse(Some("OUTGOING")).is_some());
        assert!(Direction::parse(Some("sideways")).is_none());
    }
}
