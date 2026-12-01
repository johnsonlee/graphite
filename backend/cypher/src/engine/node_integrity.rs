//! Query-declared legacy node domains, independent of WHERE, LIMIT and physical plans.
use super::{
    matching::{rel_type_matches, rel_types_resolvable, resolve_node_class, NodeClass},
    Executor,
};
use crate::ast::{Clause, Direction, Expr, Pattern, SetItem};
use crate::value::{NodeRef, Value};
use crate::{CypherError, CypherResult};
use graphite_storage::node::{NodeEndpointLookup, NodeReadError};
use std::collections::BTreeSet;

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

/// Positive proofs of all physical relationship labels for one loaded graph.
/// Holding this owner pins the exact graph allocation, including its CSR buffers.
/// This concrete generation capability can only be constructed empty. Callers can
/// share it but cannot implement an alternative positive proof or publish bits;
/// only the engine's successfully completed validation can do that.
pub struct CheckedAdjacency {
    graph: Arc<graphite_storage::Graph>,
    complete: AtomicU64,
}

impl CheckedAdjacency {
    pub fn new(graph: Arc<graphite_storage::Graph>) -> Self {
        Self {
            graph,
            complete: AtomicU64::new(0),
        }
    }
}

const _: () = assert!(graphite_storage::node::TAG_COUNT * 2 <= 64);

#[derive(Default)]
struct Domain {
    all: bool,
    tags: BTreeSet<u8>,
    edges: Vec<EdgeDomain>,
}
struct EdgeDomain {
    tags: Vec<u8>,
    direction: Direction,
    types: Vec<String>,
}
impl Domain {
    fn pattern(&mut self, pattern: &Pattern) {
        for node in &pattern.nodes {
            if node.labels.is_empty() {
                self.all = true;
            } else if let NodeClass::Tags(tags) = resolve_node_class(&node.labels) {
                self.tags.extend(tags);
            }
            for (_, value) in &node.properties {
                self.expr(value);
            }
        }
        for (index, rel) in pattern.rels.iter().enumerate() {
            // A multi-hop path declares unlabeled intermediate nodes even when
            // both explicit endpoint patterns name a particular kind.
            if rel.variable_length && rel.max_hops.is_none_or(|max| max > 1) {
                self.all = true;
            }
            for (_, value) in &rel.properties {
                self.expr(value);
            }
            if (rel.variable_length && rel.max_hops == Some(0)) || !rel_types_resolvable(&rel.types)
            {
                continue;
            }
            let Some(right) = pattern.nodes.get(index + 1) else {
                continue;
            };
            let (NodeClass::Tags(left_tags), NodeClass::Tags(right_tags)) = (
                resolve_node_class(&pattern.nodes[index].labels),
                resolve_node_class(&right.labels),
            ) else {
                continue;
            };
            if rel.variable_length && rel.max_hops.is_none_or(|max| max > 1) {
                self.edges.push(EdgeDomain {
                    tags: (0..graphite_storage::node::TAG_COUNT as u8).collect(),
                    direction: Direction::Both,
                    types: rel.types.clone(),
                });
            } else {
                self.edges.push(EdgeDomain {
                    tags: left_tags,
                    direction: rel.direction,
                    types: rel.types.clone(),
                });
                let reverse = match rel.direction {
                    Direction::Outgoing => Direction::Incoming,
                    Direction::Incoming => Direction::Outgoing,
                    Direction::Both => Direction::Both,
                };
                self.edges.push(EdgeDomain {
                    tags: right_tags,
                    direction: reverse,
                    types: rel.types.clone(),
                });
            }
        }
    }
    fn set(&mut self, items: &[SetItem]) {
        for item in items {
            match item {
                SetItem::Property { value, .. } | SetItem::Map { value, .. } => self.expr(value),
                SetItem::Labels { .. } => {}
            }
        }
    }
    fn clauses(&mut self, clauses: &[Clause]) {
        for clause in clauses {
            match clause {
                Clause::Match {
                    patterns,
                    where_clause,
                    ..
                } => {
                    for pattern in patterns {
                        self.pattern(pattern);
                    }
                    if let Some(expr) = where_clause {
                        self.expr(expr);
                    }
                }
                Clause::Where(expr)
                | Clause::Skip(expr)
                | Clause::Limit(expr)
                | Clause::Unwind { expr, .. } => self.expr(expr),
                Clause::With {
                    items,
                    where_clause,
                    ..
                } => {
                    if let Some(items) = items {
                        for item in items {
                            self.expr(&item.expr);
                        }
                    }
                    if let Some(expr) = where_clause {
                        self.expr(expr);
                    }
                }
                Clause::Return { items, .. } => {
                    if let Some(items) = items {
                        for item in items {
                            self.expr(&item.expr);
                        }
                    }
                }
                Clause::OrderBy(items) => {
                    for item in items {
                        self.expr(&item.expr);
                    }
                }
                Clause::Call(call) => {
                    if let Some(args) = &call.arguments {
                        for expr in args {
                            self.expr(expr);
                        }
                    }
                }
                Clause::Create(patterns) => {
                    for pattern in patterns {
                        self.pattern(pattern);
                    }
                }
                Clause::Merge {
                    pattern,
                    on_create,
                    on_match,
                } => {
                    self.pattern(pattern);
                    self.set(on_create);
                    self.set(on_match);
                }
                Clause::Set(items) => self.set(items),
                Clause::Delete { exprs, .. } => {
                    for expr in exprs {
                        self.expr(expr);
                    }
                }
                Clause::Remove(_) | Clause::Union { .. } => {}
            }
        }
    }
    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Literal(_) | Expr::Variable(_) | Expr::Parameter(_) | Expr::CountStar => {}
            Expr::Property { expr, .. }
            | Expr::LabelPredicate { expr, .. }
            | Expr::Distinct(expr)
            | Expr::Unary { expr, .. }
            | Expr::IsNull(expr)
            | Expr::IsNotNull(expr)
            | Expr::Not(expr) => self.expr(expr),
            Expr::FunctionCall { args, .. } | Expr::ListLiteral(args) => {
                for arg in args {
                    self.expr(arg);
                }
            }
            Expr::MapLiteral(items) => {
                for (_, value) in items {
                    self.expr(value);
                }
            }
            Expr::PatternPredicate(pattern) => self.pattern(pattern),
            Expr::PatternComprehension {
                pattern,
                filter,
                map,
            } => {
                self.pattern(pattern);
                if let Some(filter) = filter {
                    self.expr(filter);
                }
                self.expr(map);
            }
            Expr::ExistsSubquery(clauses) => self.clauses(clauses),
            Expr::Binary { left, right, .. }
            | Expr::Comparison { left, right, .. }
            | Expr::StringOp { left, right, .. }
            | Expr::In { left, right }
            | Expr::And(left, right)
            | Expr::Or(left, right)
            | Expr::Xor(left, right) => {
                self.expr(left);
                self.expr(right);
            }
            Expr::Case {
                test,
                whens,
                else_expr,
            } => {
                if let Some(test) = test {
                    self.expr(test);
                }
                for (condition, value) in whens {
                    self.expr(condition);
                    self.expr(value);
                }
                if let Some(value) = else_expr {
                    self.expr(value);
                }
            }
            Expr::ListComprehension {
                list, filter, map, ..
            } => {
                self.expr(list);
                if let Some(filter) = filter {
                    self.expr(filter);
                }
                if let Some(map) = map {
                    self.expr(map);
                }
            }
            Expr::PredicateFunction {
                list, predicate, ..
            } => {
                self.expr(list);
                if let Some(predicate) = predicate {
                    self.expr(predicate);
                }
            }
            Expr::Subscript { expr, index } => {
                self.expr(expr);
                self.expr(index);
            }
            Expr::Slice { expr, from, to } => {
                self.expr(expr);
                if let Some(from) = from {
                    self.expr(from);
                }
                if let Some(to) = to {
                    self.expr(to);
                }
            }
        }
    }
}

pub(super) fn read_error(graph: &str, error: NodeReadError<CypherError>) -> CypherError {
    map_read_error(graph, error, |error| error)
}

fn map_read_error<E>(
    graph: &str,
    error: NodeReadError<E>,
    control_error: impl FnOnce(E) -> CypherError,
) -> CypherError {
    match error {
        NodeReadError::Control(error) => control_error(error),
        NodeReadError::Invalid { node, reason } => CypherError::Integrity {
            graph: graph.into(),
            node,
            reason,
        },
        NodeReadError::Unsupported { node, reason } => CypherError::UnsupportedData {
            graph: graph.into(),
            node,
            reason,
        },
    }
}

impl super::Source {
    /// Check the actual bound record before a specialized reader interprets its fields.
    pub(super) fn checked_offset(&self, ex: &Executor, id: u32) -> CypherResult<usize> {
        if self
            .graph
            .validate_node_record(id, || ex.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&self.id, error))?
        {
            return Ok(self.graph.node_offset(id).expect("present immutable slot"));
        }
        Err(CypherError::Integrity {
            graph: self.id.to_string(),
            node: Some(id),
            reason: "type index names an absent node".into(),
        })
    }

    /// Prove the enumeration has neither lost nor invented occurrences. This
    /// does not read targets of ordinary direct postings; the consumer checks them.
    pub(super) fn membership(&self, ex: &Executor, tags: Option<&[u8]>) -> CypherResult<()> {
        self.graph
            .validate_occurrence_membership(tags, || ex.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&self.id, error))
    }

    /// Occurrence membership for a plan that needs a complete answer on this source.
    pub(super) fn inventory(
        &self,
        ex: &Executor,
        tags: Option<&[u8]>,
    ) -> CypherResult<graphite_storage::node::OccurrenceInventory> {
        self.graph
            .validate_occurrence_inventory(tags, || ex.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&self.id, error))
    }
}

impl Executor {
    pub(super) fn validate_relationship_domains(&self, clauses: &[Clause]) -> CypherResult<()> {
        if self.property_graph.is_some() {
            return Ok(());
        }
        let mut domain = Domain::default();
        domain.clauses(clauses);
        if domain.edges.is_empty() {
            return Ok(());
        }
        let tags: Vec<_> = domain.tags.into_iter().collect();
        for (source_index, source) in self.sources.iter().enumerate() {
            source
                .graph
                .validate_node_records(if domain.all { None } else { Some(&tags) }, || {
                    self.cancel.integrity_checkpoint()
                })
                .map_err(|error| read_error(&source.id, error))?;
            for edge_domain in &domain.edges {
                self.validate_edge_domain(source_index as u32, edge_domain)?;
            }
        }
        Ok(())
    }

    fn validate_edge_domain(&self, source: u32, domain: &EdgeDomain) -> CypherResult<()> {
        self.validate_edge_domain_with_control(source, domain, || {
            self.cancel.integrity_checkpoint()
        })
    }

    fn validate_edge_domain_with_control(
        &self,
        source: u32,
        domain: &EdgeDomain,
        mut check: impl FnMut() -> CypherResult<()>,
    ) -> CypherResult<()> {
        let graph = self.graph(source);
        let owner = self
            .adjacency
            .get(source as usize)
            .filter(|owner| Arc::ptr_eq(&owner.graph, &self.sources[source as usize].graph));
        let complete = owner.map_or(0, |owner| owner.complete.load(Ordering::Acquire));
        let mut requested = 0;
        let directions: u64 = match domain.direction {
            Direction::Outgoing => 1,
            Direction::Incoming => 2,
            Direction::Both => 3,
        };
        let proven = graph.proven_node_endpoints();
        // Count empty rows and filtered arcs as well as matching arcs. The index lookup on
        // an all-node proof is constant-size; uncovered endpoint checks keep their own control.
        let mut remaining = 0;
        let mut step = || {
            if proven.is_none() || remaining == 0 {
                check()?;
                remaining = 1024;
            }
            remaining -= 1;
            Ok::<(), CypherError>(())
        };
        for &tag in &domain.tags {
            let shift = 2 * tag;
            requested |= directions << shift;
            let missing = directions & !(complete >> shift);
            if missing == 0 {
                continue;
            }
            for &id in graph.ids_by_tag(tag) {
                for incoming in [false, true] {
                    if missing & (1 << u8::from(incoming)) == 0 {
                        continue;
                    }
                    step()?;
                    let csr = if incoming {
                        &graph.backward
                    } else {
                        &graph.forward
                    };
                    let Some(pair) = csr
                        .offsets
                        .get(id as usize..)
                        .and_then(|offsets| offsets.get(..2))
                    else {
                        continue;
                    };
                    let range = pair[0] as usize..pair[1] as usize;
                    let invalid = || CypherError::Integrity {
                        graph: self.sources[source as usize].id.to_string(),
                        node: Some(id),
                        reason: "invalid adjacency range".into(),
                    };
                    let targets = csr.targets.get(range.clone()).ok_or_else(invalid)?;
                    let labels = csr.labels.get(range).ok_or_else(invalid)?;
                    for (&other, &label) in targets.iter().zip(labels) {
                        step()?;
                        let edge = graphite_storage::Edge {
                            from: if incoming { other } else { id },
                            to: if incoming { id } else { other },
                            label,
                            v2: graph.node_version() < 3,
                        };
                        if !rel_type_matches(&domain.types, &edge) {
                            continue;
                        }
                        // Both CSR directions assert that the opposite endpoint exists,
                        // even when its kind/properties would later exclude the match.
                        if let Some(endpoints) = &proven {
                            if !endpoints.contains(other).map_err(|error| {
                                map_read_error(&self.sources[source as usize].id, error, |never| {
                                    match never {}
                                })
                            })? {
                                return Err(self.missing_node_reference(source, other));
                            }
                        } else {
                            self.validate_node_reference(NodeRef { source, id: other })?;
                        }
                    }
                }
            }
        }
        let publish = owner.filter(|_| domain.types.is_empty() && requested & !complete != 0);
        if proven.is_some() || complete & requested != 0 || publish.is_some() {
            check()?;
        }
        if let Some(owner) = publish {
            owner.complete.fetch_or(requested, Ordering::Release);
        }
        Ok(())
    }

    pub(super) fn checked_legacy_node(
        &self,
        node: NodeRef,
    ) -> CypherResult<Option<graphite_storage::Node>> {
        let source =
            self.sources
                .get(node.source as usize)
                .ok_or_else(|| CypherError::Integrity {
                    graph: format!("source:{}", node.source),
                    node: Some(node.id),
                    reason: "node source is outside this executor".into(),
                })?;
        source
            .graph
            .checked_node(node.id, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&source.id, error))
    }

    /// Validate an explicit reference without materializing its node or properties.
    pub(super) fn validate_node_reference(&self, node: NodeRef) -> CypherResult<()> {
        let source =
            self.sources
                .get(node.source as usize)
                .ok_or_else(|| CypherError::Integrity {
                    graph: format!("source:{}", node.source),
                    node: Some(node.id),
                    reason: "node source is outside this executor".into(),
                })?;
        if source
            .graph
            .validate_node_record(node.id, || self.cancel.integrity_checkpoint())
            .map_err(|error| read_error(&source.id, error))?
        {
            Ok(())
        } else {
            Err(self.missing_node_reference(node.source, node.id))
        }
    }

    fn missing_node_reference(&self, source: u32, id: u32) -> CypherError {
        CypherError::Integrity {
            graph: self.sources[source as usize].id.to_string(),
            node: Some(id),
            reason: "explicit node reference has no record".into(),
        }
    }

    /// Bridge infallible getter APIs to the checked publication boundary.
    pub(super) fn node_reference_valid(&self, node: NodeRef) -> bool {
        match self.validate_node_reference(node) {
            Ok(()) => true,
            Err(error) => {
                self.note_access_failure(error);
                false
            }
        }
    }

    /// Called before publishing values that serialization may dereference, including
    /// values supplied by procedures rather than a MATCH scan.
    pub(super) fn validate_result_nodes(&self, value: &Value) -> CypherResult<()> {
        if self.property_graph.is_some() {
            return Ok(());
        }
        match value {
            Value::Node(node) => {
                self.validate_node_reference(*node)?;
            }
            Value::Rel(rel) if rel.property_id.is_none() => {
                for id in [rel.edge.from, rel.edge.to] {
                    self.validate_result_nodes(&Value::Node(NodeRef {
                        source: rel.source,
                        id,
                    }))?;
                }
            }
            Value::Path(path) if path.property_path.is_none() => {
                for &id in &path.nodes {
                    self.validate_result_nodes(&Value::Node(NodeRef {
                        source: path.source,
                        id,
                    }))?;
                }
            }
            Value::List(values) => {
                for value in values.iter() {
                    self.validate_result_nodes(value)?;
                }
            }
            Value::Map(values) => {
                for value in values.values() {
                    self.validate_result_nodes(value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn note_access_failure(&self, error: CypherError) {
        let mut slot = self
            .access_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_none() {
            *slot = Some(error);
        }
    }

    /// Rendering can perform additional checked accesses. Call before publishing its body.
    pub fn check_access_failure(&self) -> CypherResult<()> {
        match self
            .access_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::NodeRef;
    use std::sync::Arc;

    struct Saved(std::path::PathBuf);
    impl Drop for Saved {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn empty() -> (Saved, Executor) {
        let path = std::env::temp_dir().join(format!(
            "graphite-integrity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        graphite_storage::interchange::import_json(
            &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
            &path,
        )
        .unwrap();
        let graph = Arc::new(graphite_storage::Graph::load(&path).unwrap());
        (Saved(path), Executor::single("empty", graph))
    }
    #[test]
    fn absent_storage_lookup_differs_from_explicit_missing_and_invalid_source_references() {
        let (_saved, mut ex) = empty();
        assert!(ex.sources[0]
            .graph
            .checked_node(7, || Ok::<_, CypherError>(()))
            .unwrap()
            .is_none());
        for source in [0, 19] {
            ex.params
                .insert("node".into(), Value::Node(NodeRef { source, id: 7 }));
            for query in [
                "RETURN $node",
                "RETURN $node.id",
                "RETURN id($node)",
                "RETURN labels($node)",
                "RETURN $node.caller_name",
                "RETURN properties($node)",
                "RETURN {nested: [$node]}",
            ] {
                assert!(
                    matches!(ex.execute(query, None), Err(CypherError::Integrity { .. })),
                    "{query}"
                );
                assert!(matches!(
                    ex.execute("RETURN 7 AS answer", None).unwrap().rows[0]["answer"],
                    Value::Int(7)
                ));
            }
            ex.params.insert(
                "nested".into(),
                Value::map(indexmap::IndexMap::from([(
                    "nodes".into(),
                    Value::list(vec![Value::Node(NodeRef { source, id: 7 })]),
                )])),
            );
            assert!(matches!(
                ex.execute("RETURN $nested", None),
                Err(CypherError::Integrity { .. })
            ));
        }
    }
    #[test]
    fn paths_validate_corrupt_intermediates_and_claimed_endpoints_but_zero_hops_read_no_edges() {
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        let method = serde_json::json!({"declaringClass":"Small","name":"small","parameterTypes":[],"returnType":"void"});
        let input = serde_json::json!({"version":1,"methods":[method],"nodes":[
            {"id":0,"kind":"IntConstant","value":0},
            {"id":1,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]},
            {"id":2,"kind":"IntConstant","value":2}
        ],"edges":[{"from":0,"to":1,"kind":"ASSIGN"},{"from":1,"to":2,"kind":"ASSIGN"}]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &saved.0).unwrap();
        let graph = graphite_storage::Graph::load(&saved.0).unwrap();
        let offset = graph.node_offset(1).unwrap() + 45;
        drop(graph);
        let file = saved.0.join("graph.nodedata");
        let mut bytes = std::fs::read(&file).unwrap();
        assert_eq!(&bytes[offset..offset + 4], &0i32.to_be_bytes());
        bytes[offset..offset + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        std::fs::write(file, bytes).unwrap();
        let ex = Executor::single(
            "path",
            Arc::new(graphite_storage::Graph::load(&saved.0).unwrap()),
        );
        for length in ["*2", "*1..3", "*"] {
            let query = format!("MATCH (a:IntConstant)-[{length}]->(b:IntConstant) WHERE id(a) = 0 RETURN b.value LIMIT 1");
            assert!(
                matches!(ex.execute(&query, None), Err(CypherError::Integrity { .. })),
                "{query}"
            );
        }
        for length in ["", "*1"] {
            let query = format!(
                "MATCH (a:IntConstant)-[{length}]->(b:IntConstant) RETURN a.value AS value"
            );
            // Although the explicit node domain stays narrow, the edge itself
            // claims an existing valid endpoint before endpoint label filtering.
            assert!(matches!(
                ex.execute(&query, None),
                Err(CypherError::Integrity { .. })
            ));
            let mut domain = Domain::default();
            domain.clauses(&crate::parser::parse(&query).unwrap());
            assert!(!domain.all);
            assert_eq!(
                domain.tags,
                BTreeSet::from([graphite_storage::node::TAG_INT_CONSTANT])
            );
        }
        let zero = ex
            .execute(
                "MATCH (a:IntConstant)-[*0]->(b:IntConstant) RETURN a.value AS value",
                None,
            )
            .unwrap();
        assert_eq!(
            zero.rows
                .iter()
                .map(|row| match row["value"] {
                    Value::Int(n) => n,
                    _ => panic!("expected integer"),
                })
                .collect::<Vec<_>>(),
            vec![0, 2]
        );
    }

    #[test]
    fn dangling_edge_endpoints_fail_before_direction_filter_count_and_limit_plans() {
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        let input = br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":0},{"id":1,"kind":"IntConstant","value":1}],"edges":[{"from":0,"to":1,"kind":"ASSIGN"}]}"#;
        graphite_storage::interchange::import_json(&input[..], &saved.0).unwrap();
        let mut graph = graphite_storage::Graph::load(&saved.0).unwrap();
        graph.forward.targets[0] = 2;
        graph.backward.targets[0] = 2;
        let ex = Executor::single("edges", Arc::new(graph));
        for arrow in ["-->", "<--", "--"] {
            for tail in [
                "RETURN count(*)",
                "WHERE false RETURN b LIMIT 0",
                "RETURN b.value LIMIT 1",
            ] {
                let query = format!("MATCH (a:IntConstant){arrow}(b:IntConstant) {tail}");
                assert!(
                    matches!(ex.execute(&query, None), Err(CypherError::Integrity { .. })),
                    "{query}"
                );
            }
        }
        let unknown = ex
            .execute(
                "MATCH (a:IntConstant)-[:UNKNOWN]->(b:IntConstant) RETURN count(*) AS count",
                None,
            )
            .unwrap();
        assert_eq!(unknown.rows.len(), 1);
        assert!(matches!(unknown.rows[0]["count"], Value::Int(0)));
        let zero = ex.execute(
            "MATCH (a:IntConstant)-[*0]->(b:IntConstant) RETURN a.value AS value ORDER BY value", None
        ).unwrap();
        assert_eq!(zero.rows.len(), 2);
        assert!(matches!(zero.rows[0]["value"], Value::Int(0)));
        assert!(matches!(zero.rows[1]["value"], Value::Int(1)));

        // Only the inverse adjacency claims the missing source. A forward
        // pattern must still validate its right endpoint's incoming domain.
        let mut graph = graphite_storage::Graph::load(&saved.0).unwrap();
        graph.backward.targets[0] = 2;
        let reverse_only = Executor::single("inverse-only", Arc::new(graph));
        for query in [
            "MATCH (a)-->(b) RETURN count(*)",
            "MATCH (a:IntConstant)-->(b:IntConstant) RETURN count(*)",
            "MATCH (a:IntConstant)-->(b:IntConstant) WHERE false RETURN b LIMIT 0",
            "MATCH (a:IntConstant)<--(b:IntConstant) RETURN b.value LIMIT 1",
        ] {
            assert!(
                matches!(
                    reverse_only.execute(query, None),
                    Err(CypherError::Integrity { .. })
                ),
                "{query}"
            );
        }
    }

    #[test]
    fn edge_scan_preserves_empty_rows_filtered_arcs_and_invalid_endpoints() {
        use crate::engine::CancelToken;
        use graphite_storage::node::TAG_INT_CONSTANT;
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        let nodes: Vec<_> = (0..1025)
            .map(|id| serde_json::json!({"id":id,"kind":"IntConstant","value":0}))
            .collect();
        let input = serde_json::json!({"version":1,"methods":[],"nodes":nodes,"edges":[]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &saved.0).unwrap();
        for with_arcs in [false, true] {
            let mut graph = graphite_storage::Graph::load(&saved.0).unwrap();
            if with_arcs {
                // A short adjacency for every source. Only the final target is missing.
                graph.forward.offsets = (0..=1025).collect();
                graph.forward.targets = (0..1025).collect();
                graph.forward.targets[1024] = 1025;
                graph.forward.labels = vec![0; 1025];
            }
            let graph = Arc::new(graph);
            let domain = |types| EdgeDomain {
                tags: vec![TAG_INT_CONSTANT],
                direction: Direction::Outgoing,
                types,
            };
            if !with_arcs {
                graph
                    .validate_node_records(Some(&[TAG_INT_CONSTANT]), || Ok::<_, ()>(()))
                    .unwrap();
                assert!(graph.proven_node_endpoints().is_none());
                let executor = Executor::single("narrow", graph.clone());
                executor.validate_edge_domain(0, &domain(vec![])).unwrap();
            }
            graph
                .validate_node_records(None, || Ok::<_, ()>(()))
                .unwrap();
            let cancelled = CancelToken::new();
            cancelled.cancel();
            let executor =
                Executor::single("cancelled", graph.clone()).with_cancel(cancelled.clone());
            assert!(matches!(
                executor.validate_edge_domain(0, &domain(vec![])),
                Err(CypherError::Cancelled)
            ));
            let executor = Executor::single("rows", graph.clone());
            // The query's type predicate excludes every label-0 arc, including the
            // dangling target. Selecting that arc must still reject its endpoint.
            executor
                .validate_edge_domain(0, &domain(vec!["CONTROL_FLOW".into()]))
                .unwrap();
            if with_arcs {
                assert!(matches!(
                    executor.validate_edge_domain(0, &domain(vec![])),
                    Err(CypherError::Integrity {
                        node: Some(1025),
                        ..
                    })
                ));
            }
        }
    }

    fn adjacency_fixture() -> Saved {
        let (saved, original) = empty();
        drop(original);
        std::fs::remove_dir_all(&saved.0).unwrap();
        let input = br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":0},{"id":1,"kind":"StringConstant","value":"x"}],"edges":[{"from":0,"to":1,"kind":"ASSIGN"}]}"#;
        graphite_storage::interchange::import_json(&input[..], &saved.0).unwrap();
        saved
    }

    fn registered(graph: graphite_storage::Graph) -> Executor {
        let graph = Arc::new(graph);
        graph
            .validate_node_records(None, || Ok::<_, ()>(()))
            .unwrap();
        Executor::single("same-id", graph.clone())
            .with_checked_adjacency(vec![Arc::new(CheckedAdjacency::new(graph))])
    }

    fn outgoing_int(types: &[&str]) -> EdgeDomain {
        EdgeDomain {
            direction: Direction::Outgoing,
            tags: vec![graphite_storage::node::TAG_INT_CONSTANT],
            types: types.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn cancelled_final_adjacency_check_does_not_publish_and_retry_completes() {
        use crate::engine::CancelToken;
        let saved = adjacency_fixture();
        let ex = registered(graphite_storage::Graph::load(&saved.0).unwrap());
        let domain = outgoing_int(&[]);
        let owner = &ex.adjacency[0];
        // This fixture has one row and one arc: one scan checkpoint, then the
        // publication checkpoint. Cancel there, after the scan has succeeded.
        for _ in 0..2 {
            let token = CancelToken::new();
            let mut checks = 0;
            let result = ex.validate_edge_domain_with_control(0, &domain, || {
                checks += 1;
                if checks == 2 {
                    token.cancel();
                }
                token.integrity_checkpoint()
            });
            assert!(matches!(result, Err(CypherError::Cancelled)));
            assert_eq!(checks, 2);
            assert_eq!(owner.complete.load(Ordering::Acquire), 0);
        }
        let mut checks = 0;
        ex.validate_edge_domain_with_control(0, &domain, || {
            checks += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(checks, 2);
        assert_ne!(owner.complete.load(Ordering::Acquire), 0);
        let mut cached_checks = 0;
        ex.validate_edge_domain_with_control(0, &domain, || {
            cached_checks += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(cached_checks, 1);
    }

    #[test]
    fn completed_adjacency_hits_remain_controlled() {
        use crate::engine::CancelToken;
        let saved = adjacency_fixture();
        let ex = registered(graphite_storage::Graph::load(&saved.0).unwrap());
        let domain = outgoing_int(&[]);
        ex.validate_edge_domain(0, &domain).unwrap();
        let owner = ex.adjacency[0].clone();
        assert_ne!(owner.complete.load(Ordering::Acquire), 0);
        let mut next = Executor::new(ex.sources.clone(), false).with_checked_adjacency(vec![owner]);
        next.validate_edge_domain(0, &outgoing_int(&["DATAFLOW"]))
            .unwrap();
        next.cancel = CancelToken::new();
        next.cancel.cancel();
        assert!(matches!(
            next.validate_edge_domain(0, &domain),
            Err(CypherError::Cancelled)
        ));
        next.cancel = CancelToken::with_timeout(0);
        assert!(matches!(
            next.validate_edge_domain(0, &domain),
            Err(CypherError::Timeout(0))
        ));
    }

    #[test]
    fn adjacency_proofs_do_not_cross_directions_types_or_graph_allocations() {
        let saved = adjacency_fixture();
        let mut graph = graphite_storage::Graph::load(&saved.0).unwrap();
        graph.backward.targets[0] = 99;
        let mut ex = registered(graph);
        let outgoing = outgoing_int(&[]);
        ex.validate_edge_domain(0, &outgoing).unwrap();
        let mut incoming = EdgeDomain {
            tags: vec![
                graphite_storage::node::TAG_INT_CONSTANT,
                graphite_storage::node::TAG_STRING_CONSTANT,
            ],
            direction: Direction::Incoming,
            types: vec!["CALL".into()],
        };
        // The broken backwards arc is a data-flow arc, outside the declared CALL domain.
        ex.validate_edge_domain(0, &incoming).unwrap();
        incoming.types.clear();
        assert!(matches!(
            ex.validate_edge_domain(0, &incoming),
            Err(CypherError::Integrity { node: Some(99), .. })
        ));
        // Keep the original owner installed and replace a publicly mutable Source
        // with a different allocation under the same string ID.
        let mut replacement = graphite_storage::Graph::load(&saved.0).unwrap();
        replacement.forward.targets[0] = 88;
        ex.sources[0].graph = Arc::new(replacement);
        ex.sources[0]
            .graph
            .validate_node_records(None, || Ok::<_, ()>(()))
            .unwrap();
        assert!(matches!(
            ex.validate_edge_domain(0, &outgoing),
            Err(CypherError::Integrity { node: Some(88), .. })
        ));
    }

    #[test]
    fn tag_specific_adjacency_proofs_do_not_hide_other_rows_of_the_same_direction() {
        let saved = adjacency_fixture();
        let mut graph = graphite_storage::Graph::load(&saved.0).unwrap();
        // Both tags own an outgoing row. The StringConstant's extra arc is dangling.
        graph.forward.offsets = vec![0, 1, 2];
        graph.forward.targets = vec![1, 77];
        graph.forward.labels = vec![0, 0];
        let ex = registered(graph);
        let mut domain = outgoing_int(&[]);
        ex.validate_edge_domain(0, &domain).unwrap();
        domain
            .tags
            .push(graphite_storage::node::TAG_STRING_CONSTANT);
        assert!(matches!(
            ex.validate_edge_domain(0, &domain),
            Err(CypherError::Integrity { node: Some(77), .. })
        ));
    }

    #[test]
    fn independently_completed_adjacency_components_compose_across_requests() {
        use crate::engine::CancelToken;
        let saved = adjacency_fixture();
        let mut ex = registered(graphite_storage::Graph::load(&saved.0).unwrap());
        let mut incoming = outgoing_int(&[]);
        incoming.tags = vec![graphite_storage::node::TAG_STRING_CONSTANT];
        incoming.direction = Direction::Incoming;
        let domains = [outgoing_int(&[]), incoming];
        let start = std::sync::Barrier::new(domains.len());
        let owner = &ex.adjacency[0];
        let sources = &ex.sources;
        std::thread::scope(|threads| {
            for domain in &domains {
                let start = &start;
                threads.spawn(move || {
                    let worker = Executor::new(sources.clone(), false)
                        .with_checked_adjacency(vec![owner.clone()]);
                    start.wait();
                    worker.validate_edge_domain(0, domain).unwrap();
                });
            }
        });
        ex.cancel = CancelToken::new();
        for domain in &domains {
            ex.validate_edge_domain(0, domain).unwrap();
        }
        assert_ne!(ex.adjacency[0].complete.load(Ordering::Acquire), 0);
    }

    #[test]
    fn declared_domains_include_nested_expressions_union_and_do_not_invent_domains_for_scalars() {
        use graphite_storage::node::TAG_CALL_SITE_NODE;
        for query in [
            "MATCH (n:CallSite) WHERE false RETURN count(*) LIMIT 0",
            "RETURN 1 AS x UNION ALL MATCH (n:CallSite) RETURN n AS x",
            "RETURN EXISTS { MATCH (n:CallSite) RETURN n } AS present",
            "RETURN [(n:CallSite)-->(m:CallSite) | n.caller_name] AS names",
        ] {
            let clauses = crate::parser::parse(query).unwrap();
            let mut domain = Domain::default();
            domain.clauses(&clauses);
            assert!(!domain.all, "{query}");
            assert_eq!(domain.tags, BTreeSet::from([TAG_CALL_SITE_NODE]), "{query}");
        }
        for query in ["RETURN 1", "MATCH (m:Method) RETURN m.name"] {
            let mut domain = Domain::default();
            domain.clauses(&crate::parser::parse(query).unwrap());
            assert!(!domain.all && domain.tags.is_empty());
        }
        let mut domain = Domain::default();
        domain.clauses(&crate::parser::parse("MATCH (n) WHERE false RETURN n LIMIT 0").unwrap());
        assert!(domain.all);
        let mut path_domain = Domain::default();
        path_domain.clauses(
            &crate::parser::parse("MATCH (a:CallSite)-[*1..3]->(b:CallSite) RETURN a").unwrap(),
        );
        assert!(path_domain.all);
    }
}

#[cfg(test)]
mod integrity_control_tests {
    use super::*;
    use crate::engine::CancelToken;
    use std::sync::atomic::Ordering;

    fn work_used(token: &CancelToken) -> u64 {
        token
            .work
            .as_ref()
            .unwrap()
            .consumed
            .load(Ordering::Relaxed)
    }

    #[test]
    fn integrity_checks_do_not_charge_parent_or_child_work() {
        let parent = CancelToken::child_with_limits(CancelToken::new(), 60_000, 1);
        let child = CancelToken::child_with_limits(parent.clone(), 60_000, 1);
        for _ in 0..3 {
            child.integrity_checkpoint().unwrap();
        }
        assert_eq!(work_used(&parent), 0);
        assert_eq!(work_used(&child), 0);
        child.check().unwrap();
        assert_eq!(work_used(&parent), 1);
        assert_eq!(work_used(&child), 1);
        assert!(matches!(child.check(), Err(CypherError::BudgetExceeded(1))));
    }

    #[test]
    fn cancellation_and_deadlines_propagate_without_charging_work() {
        let parent = CancelToken::new();
        let child = CancelToken::child_with_limits(parent.clone(), 60_000, 1);
        let nested = CancelToken::child_with_limits(child.clone(), 60_000, 1);
        parent.cancel();
        assert!(matches!(
            nested.integrity_checkpoint(),
            Err(CypherError::Cancelled)
        ));
        assert_eq!(work_used(&child), 0);
        assert_eq!(work_used(&nested), 0);
        let expired = CancelToken::child_with_limits(CancelToken::with_timeout(0), 60_000, 1);
        assert!(matches!(
            expired.integrity_checkpoint(),
            Err(CypherError::Timeout(0))
        ));
        assert_eq!(work_used(&expired), 0);
        let local = CancelToken::child_with_limits(CancelToken::new(), 0, 1);
        assert!(matches!(
            local.integrity_checkpoint(),
            Err(CypherError::Timeout(0))
        ));
        assert_eq!(work_used(&local), 0);
    }

    #[test]
    fn scalar_query_keeps_its_result_without_an_integrity_budget() {
        let executor = Executor::new(vec![], false);
        let result = executor.execute("RETURN 7 AS value", None).unwrap();
        assert_eq!(result.rows.len(), 1);
        assert!(matches!(result.rows[0]["value"], Value::Int(7)));
    }
}

#[cfg(test)]
mod occurrence_tests {
    use super::*;
    use graphite_storage::node::{TAG_CALL_SITE_NODE, TAG_COUNT, TAG_STRING_CONSTANT};
    use std::sync::Arc;

    struct Saved(std::path::PathBuf);
    impl Drop for Saved {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn executor(cross_kind: bool) -> (Saved, Executor) {
        occurrence_fixture(cross_kind, |_, _| {})
    }
    fn occurrence_fixture(
        cross_kind: bool,
        edit: impl FnOnce(&std::path::Path, &mut [Vec<u32>]),
    ) -> (Saved, Executor) {
        occurrence_fixture_with_edges(cross_kind, serde_json::json!([]), edit)
    }
    fn occurrence_fixture_with_edges(
        cross_kind: bool,
        edges: serde_json::Value,
        edit: impl FnOnce(&std::path::Path, &mut [Vec<u32>]),
    ) -> (Saved, Executor) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "graphite-occurrences-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let method = serde_json::json!({"declaringClass":"Caller","name":"live","parameterTypes":[],"returnType":"void"});
        let input = serde_json::json!({"version":1,"methods":[method],"nodes":[
            {"id":0,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]},
            {"id":1,"kind":"CallSite","caller":method,"callee":method,"line":2,"receiver":null,"arguments":[]},
            {"id":2,"kind":"StringConstant","value":"replacement"}],"edges":edges});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
        let graph = graphite_storage::Graph::load(&path).unwrap();
        let positions: Vec<_> = (0..3).map(|id| graph.node_offset(id).unwrap()).collect();
        drop(graph);
        let mut data = std::fs::read(path.join("graph.nodedata")).unwrap();
        let last = data.len();
        let (id, mut replacement) = if cross_kind {
            (1u32, data[positions[2]..].to_vec())
        } else {
            (0u32, data[positions[0]..positions[1]].to_vec())
        };
        replacement[..4].copy_from_slice(&id.to_be_bytes());
        data.extend(replacement);
        data[4..8].copy_from_slice(&4i32.to_be_bytes());
        std::fs::write(path.join("graph.nodedata"), data).unwrap();
        let mut offsets = std::fs::read(path.join("graph.nodeoffsets")).unwrap();
        offsets[8 + id as usize * 8..16 + id as usize * 8]
            .copy_from_slice(&(last as u64 + 1).to_be_bytes());
        std::fs::write(path.join("graph.nodeoffsets"), offsets).unwrap();
        // Reproduce the writer's occurrence lists, including the obsolete kind.
        let mut lists = vec![Vec::<u32>::new(); TAG_COUNT];
        lists[TAG_CALL_SITE_NODE as usize] = if cross_kind {
            vec![0, 1]
        } else {
            vec![0, 1, 0]
        };
        lists[TAG_STRING_CONSTANT as usize] = if cross_kind { vec![2, 1] } else { vec![2] };
        edit(&path, &mut lists);
        let mut index = (graphite_storage::io::MAGIC_TYPEINDEX | 3)
            .to_be_bytes()
            .to_vec();
        index.extend((TAG_COUNT as i32).to_be_bytes());
        let mut cursor = 8 + TAG_COUNT * 13;
        for (tag, ids) in lists.iter().enumerate() {
            index.push(tag as u8);
            index.extend((ids.len() as i32).to_be_bytes());
            index.extend((cursor as i64).to_be_bytes());
            cursor += ids.len() * 4;
        }
        for ids in lists {
            for id in ids {
                index.extend(id.to_be_bytes());
            }
        }
        std::fs::write(path.join("graph.typeindex"), index).unwrap();
        std::fs::remove_file(path.join("graph.nodeindex")).unwrap();
        let graph = Arc::new(graphite_storage::Graph::load(&path).unwrap());
        (
            Saved(path),
            Executor::single("occurrences", graph).with_compact(),
        )
    }
    // Exercise the count consumer directly, independently of the current pipeline's
    // pre-admission validation of all selected node properties.
    fn direct_count(
        ex: &Executor,
        query: &str,
    ) -> CypherResult<Option<crate::engine::pipeline::QueryResult>> {
        crate::engine::fastpath::count_star(ex, &crate::parser::parse(query).unwrap())
    }

    #[test]
    fn inventory_count_preserves_duplicate_and_alias_multiplicity_and_source_provenance() {
        use crate::engine::{pipeline::INTERNAL_PROVENANCE_KEY, Source};
        let (saved, repeated) = executor(false);
        let (_aliases, aliases) = occurrence_fixture(false, |path, lists| {
            // Alias 3 shares id 0's current frame. Its posting accounts for one of
            // the two physical id 0 occurrences, alongside the original id 0 posting.
            let file = path.join("graph.nodeoffsets");
            let mut bytes = std::fs::read(&file).unwrap();
            bytes[4..8].copy_from_slice(&4u32.to_be_bytes());
            bytes.extend_from_within(8..16);
            std::fs::write(file, bytes).unwrap();
            lists[TAG_CALL_SITE_NODE as usize] = vec![0, 1, 3];
        });
        let empty = saved.0.join("empty");
        graphite_storage::interchange::import_json(
            &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
            &empty,
        )
        .unwrap();
        let ex = Executor::new(
            vec![
                Source {
                    id: "z".into(),
                    graph: repeated.sources[0].graph.clone(),
                },
                Source {
                    id: "empty".into(),
                    graph: Arc::new(graphite_storage::Graph::load(&empty).unwrap()),
                },
                Source {
                    id: "a".into(),
                    graph: aliases.sources[0].graph.clone(),
                },
            ],
            true,
        );
        for (query, expected, contributors) in [
            ("MATCH(n:CallSite) RETURN count(n) AS c", 6, vec!["a", "z"]),
            ("MATCH(n) RETURN count(*) AS c LIMIT 1", 8, vec!["a", "z"]),
            ("MATCH(:CallSite) RETURN count(*) AS c", 6, vec![]),
            ("MATCH(n:Method) RETURN count(*) AS c", 2, vec!["a", "z"]),
            ("MATCH(n:Unknown) RETURN count(*) AS c", 0, vec![]),
        ] {
            let result = direct_count(&ex, query).unwrap().unwrap();
            assert_eq!(result.columns, ["c"]);
            assert!(!result.more && result.compact.is_none());
            let [row] = result.rows.as_slice() else {
                panic!("{query}")
            };
            assert!(
                matches!(row["c"], Value::Int(n) if n == expected),
                "{query}"
            );
            let Value::List(ids) = &row[INTERNAL_PROVENANCE_KEY] else {
                panic!("{query}")
            };
            assert_eq!(
                ids.iter()
                    .map(|id| id.as_str().unwrap())
                    .collect::<Vec<_>>(),
                contributors,
                "{query}"
            );
        }
        for query in [
            "MATCH(n) RETURN count(DISTINCT n)",
            "MATCH(n) RETURN count(*) LIMIT 0",
            "MATCH(n) RETURN count(*) SKIP 1",
        ] {
            assert!(direct_count(&ex, query).unwrap().is_none(), "{query}");
        }
    }

    #[test]
    fn inventory_count_does_not_validate_unused_string_values() {
        let (_saved, ex) = occurrence_fixture(false, |path, _| {
            let file = path.join("graph.nodedata");
            let mut bytes = std::fs::read(&file).unwrap();
            let offsets = std::fs::read(path.join("graph.nodeoffsets")).unwrap();
            let at = u64::from_be_bytes(offsets[24..32].try_into().unwrap()) as usize - 1;
            assert_eq!(bytes[at + 4], TAG_STRING_CONSTANT);
            bytes[at + 5..at + 9].copy_from_slice(&i32::MAX.to_be_bytes());
            std::fs::write(file, bytes).unwrap();
        });
        let result = direct_count(&ex, "MATCH(n:StringConstant) RETURN count(*) AS c")
            .unwrap()
            .unwrap();
        assert!(matches!(result.rows[0]["c"], Value::Int(1)));
        assert!(matches!(
            ex.graph(0).checked_node(2, || Ok::<_, CypherError>(())),
            Err(NodeReadError::Invalid { node: Some(2), reason }) if reason == "invalid string ID 2147483647"
        ));
    }

    #[test]
    fn inventory_count_reports_missing_and_phantom_occurrences_and_cancellation() {
        for (postings, expected) in [
            (vec![0, 1], "physical occurrence missing from type index"),
            (
                vec![0, 1, 0, 0],
                "type-index occurrence missing from physical history",
            ),
        ] {
            let (_saved, ex) = occurrence_fixture(false, |_, lists| {
                lists[TAG_CALL_SITE_NODE as usize] = postings;
            });
            let query = "MATCH(n:CallSite) RETURN count(*)";
            assert!(matches!(
                direct_count(&ex, query), Err(CypherError::Integrity { graph, reason, .. })
                    if graph == "occurrences" && reason == expected
            ));
            ex.cancel.cancel();
            assert!(matches!(
                direct_count(&ex, query),
                Err(CypherError::Cancelled)
            ));
        }
    }

    fn values(ex: &Executor, query: &str) -> Vec<Vec<String>> {
        let result = ex.execute(query, None).unwrap();
        let render = |value: &Value| match value {
            Value::Str(value) => value.to_string(),
            Value::Int(value) => value.to_string(),
            Value::Null => "null".to_string(),
            other => panic!("unexpected {other:?}"),
        };
        if let Some(compact) = result.compact {
            return compact
                .values
                .iter()
                .map(|values| values.iter().map(render).collect())
                .collect();
        }
        result
            .rows
            .iter()
            .map(|row| result.columns.iter().map(|key| render(&row[key])).collect())
            .collect()
    }
    #[test]
    fn malformed_current_record_without_optional_csr_loads_but_required_queries_fail() {
        let (saved, original) = executor(false);
        assert!(!saved.0.join("graph.callsite-string-index").exists());
        let offset = original.graph(0).node_offset(0).unwrap() + 45;
        drop(original);
        let path = saved.0.join("graph.nodedata");
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[offset..offset + 4], &0i32.to_be_bytes());
        bytes[offset..offset + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        std::fs::write(path, bytes).unwrap();
        let graph = Arc::new(graphite_storage::Graph::load(&saved.0).unwrap());
        // Only the intact id1 occurrence enters the optional rebuilt accelerator.
        assert_eq!(graph.call_site_index().unwrap().call_site_count(), 1);
        let ex = Executor::single("malformed-no-csr", graph).with_compact();
        for query in [
            "MATCH (n:CallSite) RETURN count(*)",
            "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN n.caller_name LIMIT 1",
            "MATCH (n:CallSite) WHERE id(n) = 1 RETURN n.caller_name LIMIT 1",
            "MATCH (n:CallSite) RETURN DISTINCT n.caller_name LIMIT 1",
        ] {
            assert!(
                matches!(ex.execute(query, None), Err(CypherError::Integrity { .. })),
                "{query}"
            );
        }
    }

    #[test]
    fn raw_scan_evaluates_current_properties_for_each_historical_occurrence() {
        use crate::engine::scan::ScanPlan;
        use crate::eval::Evaluator;
        let (_saved, ex) = executor(true);
        let query = "MATCH (n) WHERE n.value STARTS WITH 'replace' OR n.caller_name STARTS WITH 'live' RETURN n";
        assert_eq!(ex.graph(0).ids_by_tag(TAG_STRING_CONSTANT), &[2, 1]);
        let ordinary_order: Vec<_> = crate::engine::matching::MergedWalk::new(
            [TAG_CALL_SITE_NODE, TAG_STRING_CONSTANT]
                .into_iter()
                .map(|tag| (tag, ex.graph(0).ids_by_tag(tag))),
        )
        .map(|(_, id)| id)
        .collect();
        assert_eq!(ordinary_order, vec![0, 1, 2, 1]);
        let clauses = crate::parser::parse(query).unwrap();
        let [Clause::Match { patterns, .. }, Clause::Where(predicate), Clause::Return { .. }] =
            clauses.as_slice()
        else {
            panic!("unexpected scan shape")
        };
        let plan = ScanPlan::build(patterns, Some(predicate)).unwrap();
        let mut ids = Vec::new();
        let (result, checked) = crate::engine::scan::dense_prefix_tests::observed_raw_ids(|| {
            plan.run_ids(
                &ex,
                &Evaluator::new(&ex, &ex.params),
                Some(predicate),
                &mut |node| {
                    ids.push(node.id);
                    Ok(true)
                },
            )
        });
        result.unwrap();
        assert_eq!(checked, vec![0, 1]);
        // The CallSite posting for id1 resolves to StringConstant("replacement").
        // The later StringConstant posting for id1 is a second occurrence.
        assert_eq!(ids, ordinary_order);
    }

    #[test]
    fn exact_match_requires_support_for_each_consumed_posting_of_the_selected_tag() {
        let (_saved, wrong_kind) = occurrence_fixture(false, |_, lists| {
            lists[TAG_CALL_SITE_NODE as usize] = vec![0, 0, 2];
        });
        assert!(matches!(
            wrong_kind.execute(
                "MATCH (n:CallSite) WHERE id(n) = 2 RETURN id(n) LIMIT 1",
                None
            ),
            Err(CypherError::Integrity { node: Some(2), .. })
        ));

        let (_saved, duplicate) = occurrence_fixture(false, |_, lists| {
            lists[TAG_CALL_SITE_NODE as usize] = vec![0, 1, 1];
        });
        assert_eq!(
            values(
                &duplicate,
                "MATCH (n:CallSite) WHERE id(n) = 1 RETURN id(n) LIMIT 1"
            ),
            vec![vec!["1".to_string()]]
        );
        assert!(matches!(
            duplicate.execute(
                "MATCH (n:CallSite) WHERE id(n) = 1 RETURN id(n) LIMIT 2",
                None
            ),
            Err(CypherError::Integrity { node: Some(1), .. })
        ));
    }

    #[test]
    fn hop_plans_preserve_source_occurrences_and_filter_on_the_current_target_kind() {
        let edge = serde_json::json!([{"from":0,"to":1,"kind":"ASSIGN"}]);
        let (_saved, repeated) = occurrence_fixture_with_edges(false, edge.clone(), |_, _| {});
        assert_eq!(
            values(&repeated, "MATCH (a:CallSite)-[r]->(b) WHERE a.caller_name STARTS WITH 'li' RETURN id(a),id(b)"),
            vec![vec!["0".to_string(),"1".to_string()];2]
        );
        let (_saved, replacement) = occurrence_fixture_with_edges(true, edge, |_, _| {});
        assert!(values(
            &replacement,
            "MATCH (a)-[r]->(b:CallSite) RETURN type(r),count(*)"
        )
        .is_empty());
        assert_eq!(
            values(
                &replacement,
                "MATCH (a)-[r]->(b:StringConstant) RETURN count(*)"
            ),
            vec![vec!["1".to_string()]]
        );
    }

    #[test]
    fn repeated_and_cross_kind_occurrences_preserve_scalar_scan_group_and_count_answers() {
        for cross_kind in [false, true] {
            let (_saved, ex) = executor(cross_kind);
            let expected: Vec<Vec<String>> = if cross_kind {
                vec![vec!["live".to_string()], vec!["null".to_string()]]
            } else {
                vec![vec!["live".to_string()]; 3]
            };
            assert_eq!(
                values(&ex, "MATCH (n:CallSite) RETURN n.caller_name AS value"),
                expected
            );
            assert!(
                !ex.sources[0]
                    .inventory(&ex, Some(&[TAG_CALL_SITE_NODE]))
                    .unwrap()
                    .current_unique
            );
            assert_eq!(
                values(&ex, "MATCH (n:CallSite) RETURN count(*) AS count"),
                vec![vec![if cross_kind { "2" } else { "3" }.to_string()]]
            );
            for predicate in [
                "n.caller_name STARTS WITH ''",
                "n.caller_name STARTS WITH '' AND n.callee_name CONTAINS 'live'",
            ] {
                let query = format!(
                    "MATCH (n:CallSite) WHERE {predicate} RETURN n.caller_name AS value LIMIT 20"
                );
                assert_eq!(
                    values(&ex, &query),
                    vec![vec!["live".to_string()]; if cross_kind { 1 } else { 3 }]
                );
            }
            let groups = values(
                &ex,
                "MATCH (n:CallSite) RETURN n.caller_name AS value, count(*) AS count",
            );
            assert_eq!(
                groups,
                if cross_kind {
                    vec![
                        vec!["live".to_string(), "1".to_string()],
                        vec!["null".to_string(), "1".to_string()],
                    ]
                } else {
                    vec![vec!["live".to_string(), "3".to_string()]]
                }
            );
            assert_eq!(
                values(
                    &ex,
                    "MATCH (n:CallSite) RETURN DISTINCT n.caller_name AS value"
                ),
                if cross_kind {
                    vec![vec!["live".to_string()], vec!["null".to_string()]]
                } else {
                    vec![vec!["live".to_string()]]
                }
            );
            assert_eq!(
                values(
                    &ex,
                    "MATCH (n:CallSite) WHERE id(n) = 0 RETURN n.caller_name AS value"
                ),
                vec![vec!["live".to_string()]; if cross_kind { 1 } else { 2 }]
            );
        }
    }
}
