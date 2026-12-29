//! Pattern matching (MATCH / OPTIONAL MATCH) with relationship-uniqueness semantics.

use super::pipeline::{add_provenance, Row, INTERNAL_PROVENANCE_KEY};
use super::props::{is_method_label, label_tags, REL_TYPE_NAMES};
use super::Executor;
use crate::ast::{Direction, NodePattern, Pattern, RelPattern};
use crate::eval::Evaluator;
use crate::semantics::cypher_equals;
use crate::value::{EdgeRef, MethodRef, NodeRef, PathValue, SourceIdx, Value};
use crate::CypherResult;
use graphite_storage::graph::EdgeFamily;
use graphite_storage::node::TAG_COUNT;
use graphite_storage::Edge;
use std::cell::OnceCell;
use std::sync::Arc;

/// Emit callback: return Ok(false) to stop enumeration.
pub type Emit<'e> = dyn FnMut(Row) -> CypherResult<bool> + 'e;

#[derive(Default, Clone)]
pub struct MatchState {
    /// Edges already bound in this MATCH (relationship isomorphism).
    pub used: Vec<(SourceIdx, Edge)>,
    pub tracking: bool,
}

impl MatchState {
    #[inline]
    fn is_used(&self, s: SourceIdx, e: &Edge) -> bool {
        self.tracking && self.used.iter().any(|(us, ue)| *us == s && ue == e)
    }
}

/// Resolved node label constraint.
#[derive(Clone)]
pub enum NodeClass {
    /// Node tags admitted by the first label (all tags when unlabeled).
    Tags(Vec<u8>),
    /// `Method` virtual nodes.
    Method,
    /// Unknown label → no candidates.
    None,
}

pub fn resolve_node_class(labels: &[String]) -> NodeClass {
    if labels.iter().any(|l| is_method_label(l)) {
        return NodeClass::Method;
    }
    match labels.first() {
        None => NodeClass::Tags((0..TAG_COUNT as u8).collect()),
        Some(l) => match label_tags(l) {
            Some(t) => NodeClass::Tags(t),
            None => NodeClass::None,
        },
    }
}

pub fn has_unknown_label(patterns: &[Pattern]) -> bool {
    patterns.iter().any(|p| {
        p.nodes.iter().any(|n| {
            n.labels
                .iter()
                .any(|l| !is_method_label(l) && label_tags(l).is_none())
        })
    })
}

/// Match a relationship pattern's type list against an edge (`matchesRelationshipType`).
pub fn rel_type_matches(types: &[String], e: &Edge) -> bool {
    if types.is_empty() {
        return true;
    }
    let fam = e.family();
    types.iter().any(|t| {
        let t = t.as_str();
        match fam {
            EdgeFamily::DataFlow => {
                t.eq_ignore_ascii_case("DATAFLOW") || t.eq_ignore_ascii_case("DATA_FLOW")
            }
            EdgeFamily::Call => t.eq_ignore_ascii_case("CALL"),
            EdgeFamily::Type => t.eq_ignore_ascii_case("TYPE"),
            EdgeFamily::ControlFlow => {
                t.eq_ignore_ascii_case("CONTROL_FLOW") || t.eq_ignore_ascii_case("CONTROLFLOW")
            }
            EdgeFamily::Resource => {
                t.eq_ignore_ascii_case("RESOURCE") || t.eq_ignore_ascii_case(e.rel_type())
            }
        }
    })
}

/// True when the type list can match at least one edge family (`resolveEdgeType`).
pub fn rel_types_resolvable(types: &[String]) -> bool {
    if types.is_empty() {
        return true;
    }
    types
        .iter()
        .any(|t| REL_TYPE_NAMES.iter().any(|k| k.eq_ignore_ascii_case(t)))
}

pub struct Matcher<'a> {
    pub ex: &'a Executor,
    pub ev: &'a Evaluator<'a>,
}

impl<'a> Matcher<'a> {
    /// Enumerate matches of all `patterns` (comma-separated) extending `row`.
    pub fn match_patterns(
        &self,
        row: &Row,
        patterns: &[Pattern],
        emit: &mut Emit<'_>,
    ) -> CypherResult<bool> {
        if self.ex.property_graph.is_some() {
            return super::property_matching::match_patterns(self.ex, row, patterns, emit);
        }
        let mut state = Self::state_for(patterns);
        self.match_from(row, patterns, 0, &mut state, emit)
    }

    /// Enumerate matches of all `patterns` extending `row` in which the first node of
    /// the first pattern is `cand`, exactly as `match_patterns` would once its own
    /// enumeration reached `cand`: the constraints on that node are still checked, and
    /// the rest of the patterns are matched from it.
    pub fn match_patterns_at(
        &self,
        row: &Row,
        patterns: &[Pattern],
        cand: Value,
        emit: &mut Emit<'_>,
    ) -> CypherResult<bool> {
        let mut state = Self::state_for(patterns);
        let mut inner = |r: Row, st: &mut MatchState| -> CypherResult<bool> {
            if patterns.len() == 1 {
                emit(r)
            } else {
                self.match_from(&r, patterns, 1, st, emit)
            }
        };
        self.match_candidate(row, &patterns[0], cand, None, &mut state, &mut inner)
    }

    fn state_for(patterns: &[Pattern]) -> MatchState {
        MatchState {
            used: Vec::new(),
            tracking: patterns.len() > 1
                || patterns
                    .iter()
                    .any(|p| p.rels.len() >= 2 || p.path_variable.is_some()),
        }
    }

    fn match_from(
        &self,
        row: &Row,
        patterns: &[Pattern],
        idx: usize,
        state: &mut MatchState,
        emit: &mut Emit<'_>,
    ) -> CypherResult<bool> {
        if idx == patterns.len() {
            return emit(row.clone());
        }
        let pattern = &patterns[idx];
        let used_before = state.used.len();
        let mut inner = |r: Row, st: &mut MatchState| -> CypherResult<bool> {
            if idx + 1 == patterns.len() {
                emit(r)
            } else {
                self.match_from(&r, patterns, idx + 1, st, emit)
            }
        };
        let cont = self.match_pattern(row, pattern, state, &mut inner)?;
        state.used.truncate(used_before);
        Ok(cont)
    }

    /// Match `pattern` with `cand` as its first node: check the node's constraints,
    /// bind it, and extend along the relationships.
    fn match_candidate(
        &self,
        row: &Row,
        pattern: &Pattern,
        cand: Value,
        singleton: Option<&OnceCell<Value>>,
        state: &mut MatchState,
        next: &mut dyn FnMut(Row, &mut MatchState) -> CypherResult<bool>,
    ) -> CypherResult<bool> {
        let first = &pattern.nodes[0];
        if !self.node_matches(&cand, first, row)? {
            return Ok(true);
        }
        let mut r = row.clone();
        if let Some(v) = &first.variable {
            r.insert(v.clone(), cand.clone());
            if let (Some(ids), Value::Node(node)) = (singleton, &cand) {
                let list = ids.get_or_init(|| {
                    Value::list(vec![Value::Str(
                        self.ex.sources[node.source as usize].id.clone(),
                    )])
                });
                r.insert(INTERNAL_PROVENANCE_KEY.to_owned(), list.clone());
            } else {
                add_provenance(&mut r, self.ex, &cand);
            }
        }
        let mut trail_nodes: Vec<Value> = Vec::new();
        let mut trail_edges: Vec<EdgeRef> = Vec::new();
        if pattern.path_variable.is_some() {
            trail_nodes.push(cand.clone());
        }
        self.extend(
            r,
            pattern,
            0,
            &cand,
            state,
            &mut trail_nodes,
            &mut trail_edges,
            next,
        )
    }

    /// Match a single pattern; `next` receives each complete binding with the state.
    pub fn match_pattern(
        &self,
        row: &Row,
        pattern: &Pattern,
        state: &mut MatchState,
        next: &mut dyn FnMut(Row, &mut MatchState) -> CypherResult<bool>,
    ) -> CypherResult<bool> {
        let first = &pattern.nodes[0];
        let class = resolve_node_class(&first.labels);
        if let Some(v) = &first.variable {
            if let Some(existing) = crate::semantics::short_get(row, v) {
                let ok = match (&class, existing) {
                    (NodeClass::Method, Value::Method(_)) => true,
                    (NodeClass::Tags(tags), Value::Node(n)) => self
                        .ex
                        .graph(n.source)
                        .node_tag(n.id)
                        .map(|t| tags.contains(&t))
                        .unwrap_or(false),
                    _ => false,
                };
                if !ok {
                    return Ok(true);
                }
                return self.match_candidate(row, pattern, existing.clone(), None, state, next);
            }
        }
        match class {
            NodeClass::None => Ok(true),
            NodeClass::Method => {
                for (si, src) in self.ex.sources.iter().enumerate() {
                    for i in 0..src.graph.method_count() {
                        self.ex.tick()?;
                        let v = Value::Method(MethodRef {
                            source: si as SourceIdx,
                            index: i as u32,
                        });
                        if !self.match_candidate(row, pattern, v, None, state, next)? {
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            }
            NodeClass::Tags(tags) => {
                for (si, src) in self.ex.sources.iter().enumerate() {
                    let walk =
                        MergedWalk::new(tags.iter().map(|&tag| (tag, src.graph.ids_by_tag(tag))));
                    // An empty seed starts with just this source's id. Share its list
                    // within this scan. Later merges detach via Arc::make_mut.
                    let singleton = OnceCell::new();
                    let shared = (self.ex.cross && row.is_empty()).then_some(&singleton);
                    for (_, id) in walk {
                        self.ex.tick()?;
                        let v = Value::Node(NodeRef {
                            source: si as SourceIdx,
                            id,
                        });
                        if !self.match_candidate(row, pattern, v, shared, state, next)? {
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            }
        }
    }

    /// Check labels beyond the first and inline properties (`matchesNodeConstraints`).
    pub fn node_matches(&self, cand: &Value, np: &NodePattern, row: &Row) -> CypherResult<bool> {
        match cand {
            Value::Method(_) => {
                if np.labels.iter().any(|l| !is_method_label(l)) {
                    return Ok(false);
                }
            }
            Value::Node(n) => {
                if np.labels.len() > 1 {
                    let tag = match self.ex.graph(n.source).node_tag(n.id) {
                        Some(t) => t,
                        None => return Ok(false),
                    };
                    let labels = super::props::node_labels(tag);
                    for l in &np.labels[1..] {
                        let by_class = label_tags(l).map(|t| t.contains(&tag)).unwrap_or(false);
                        let by_name = labels.iter().any(|x| x.eq_ignore_ascii_case(l));
                        if !by_class && !by_name {
                            return Ok(false);
                        }
                    }
                }
            }
            _ => return Ok(false),
        }
        for (k, e) in &np.properties {
            let expected = self.ev.eval(e, row)?;
            let actual = self.value_property(cand, k);
            if cypher_equals(&actual, &expected) != Some(true) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn value_property(&self, v: &Value, key: &str) -> Value {
        use crate::context::GraphContext;
        match v {
            Value::Node(n) => self.ex.node_property(*n, key),
            Value::Method(m) => self.ex.method_property(*m, key),
            _ => Value::Null,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn extend(
        &self,
        mut row: Row,
        pattern: &Pattern,
        hop: usize,
        current: &Value,
        state: &mut MatchState,
        trail_nodes: &mut Vec<Value>,
        trail_edges: &mut Vec<EdgeRef>,
        next: &mut dyn FnMut(Row, &mut MatchState) -> CypherResult<bool>,
    ) -> CypherResult<bool> {
        if hop == pattern.rels.len() {
            if let Some(pv) = &pattern.path_variable {
                row.insert(pv.clone(), self.build_path(trail_nodes, trail_edges));
            }
            return next(row, state);
        }
        let rel = &pattern.rels[hop];
        let target = &pattern.nodes[hop + 1];
        let cur = match current {
            Value::Node(n) => *n,
            _ => return Ok(true), // Method nodes have no edges.
        };
        if !rel_types_resolvable(&rel.types) {
            return Ok(true);
        }
        let target_class = resolve_node_class(&target.labels);
        // Reuse the resolved vector for tracked trails. Keep independent
        // expansions on their existing allocation path.
        let target_tags = match target_class {
            NodeClass::Tags(tags) if state.tracking => tags,
            NodeClass::Tags(ref tags) => tags.clone(),
            NodeClass::None | NodeClass::Method => return Ok(true),
        };
        if rel.variable_length {
            let min = rel.min_hops.unwrap_or(1) as usize;
            let max = rel.max_hops.map(|m| m as usize);
            let mut path: Vec<EdgeRef> = Vec::new();
            return self.extend_var(
                &row,
                pattern,
                hop,
                cur,
                rel,
                target,
                &target_tags,
                min,
                max,
                &mut path,
                state,
                trail_nodes,
                trail_edges,
                next,
            );
        }
        let edges = self.edge_iter(cur, rel.direction);
        for e in edges {
            self.ex.tick()?;
            if !self.edge_ok(cur.source, &e, rel, &row, state)? {
                continue;
            }
            let tgt_id = if e.from == cur.id && rel.direction != Direction::Incoming {
                e.to
            } else {
                e.from
            };
            let tgt = NodeRef {
                source: cur.source,
                id: tgt_id,
            };
            if !self.target_ok(tgt, &target_tags, target, &row)? {
                continue;
            }
            let er = EdgeRef {
                property_id: None,
                source: cur.source,
                edge: e,
            };
            let mut r = row.clone();
            if let Some(v) = &rel.variable {
                r.insert(v.clone(), Value::Rel(er));
                add_provenance(&mut r, self.ex, &Value::Rel(er));
            }
            let tv = Value::Node(tgt);
            if let Some(v) = &target.variable {
                r.insert(v.clone(), tv.clone());
                add_provenance(&mut r, self.ex, &tv);
            }
            let pushed = state.tracking;
            if pushed {
                state.used.push((cur.source, e));
            }
            if pattern.path_variable.is_some() {
                trail_edges.push(er);
                trail_nodes.push(tv.clone());
            }
            let cont = self.extend(
                r,
                pattern,
                hop + 1,
                &tv,
                state,
                trail_nodes,
                trail_edges,
                next,
            )?;
            if pattern.path_variable.is_some() {
                trail_edges.pop();
                trail_nodes.pop();
            }
            if pushed {
                state.used.pop();
            }
            if !cont {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[allow(clippy::too_many_arguments)]
    fn extend_var(
        &self,
        row: &Row,
        pattern: &Pattern,
        hop: usize,
        cur: NodeRef,
        rel: &RelPattern,
        target: &NodePattern,
        target_tags: &[u8],
        min: usize,
        max: Option<usize>,
        path: &mut Vec<EdgeRef>,
        state: &mut MatchState,
        trail_nodes: &mut Vec<Value>,
        trail_edges: &mut Vec<EdgeRef>,
        next: &mut dyn FnMut(Row, &mut MatchState) -> CypherResult<bool>,
    ) -> CypherResult<bool> {
        // Zero-length match.
        if path.len() >= min && self.target_ok(cur, target_tags, target, row)? {
            let mut r = row.clone();
            if let Some(v) = &rel.variable {
                r.insert(
                    v.clone(),
                    Value::list(path.iter().map(|e| Value::Rel(*e)).collect()),
                );
            }
            let tv = Value::Node(cur);
            if let Some(v) = &target.variable {
                r.insert(v.clone(), tv.clone());
                add_provenance(&mut r, self.ex, &tv);
            }
            let pushed = state.tracking;
            let before = state.used.len();
            if pushed {
                for e in path.iter() {
                    state.used.push((e.source, e.edge));
                }
            }
            let cont = self.extend(
                r,
                pattern,
                hop + 1,
                &tv,
                state,
                trail_nodes,
                trail_edges,
                next,
            )?;
            state.used.truncate(before);
            if !cont {
                return Ok(false);
            }
        }
        if let Some(m) = max {
            if path.len() >= m {
                return Ok(true);
            }
        }
        let edges = self.edge_iter(cur, rel.direction);
        for e in edges {
            self.ex.tick()?;
            if path.iter().any(|p| p.edge == e) {
                continue;
            }
            if !self.edge_ok(cur.source, &e, rel, row, state)? {
                continue;
            }
            let tgt_id = if e.from == cur.id && rel.direction != Direction::Incoming {
                e.to
            } else {
                e.from
            };
            let tgt = NodeRef {
                source: cur.source,
                id: tgt_id,
            };
            let er = EdgeRef {
                property_id: None,
                source: cur.source,
                edge: e,
            };
            path.push(er);
            if pattern.path_variable.is_some() {
                trail_edges.push(er);
                trail_nodes.push(Value::Node(tgt));
            }
            let cont = self.extend_var(
                row,
                pattern,
                hop,
                tgt,
                rel,
                target,
                target_tags,
                min,
                max,
                path,
                state,
                trail_nodes,
                trail_edges,
                next,
            )?;
            if pattern.path_variable.is_some() {
                trail_edges.pop();
                trail_nodes.pop();
            }
            path.pop();
            if !cont {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Construct both CSR slices before yielding anything. neighbors() performs
    // the range access eagerly; Edge construction thereafter is infallible. This
    // preserves malformed-adjacency visibility even when the consumer stops early.
    // Keep outgoing-before-incoming order and suppress only incoming self-loops.
    fn edge_iter(&self, n: NodeRef, dir: Direction) -> impl Iterator<Item = Edge> + '_ {
        let g = self.ex.graph(n.source);
        let outgoing = (dir != Direction::Incoming).then(|| g.outgoing(n.id));
        let incoming = (dir != Direction::Outgoing).then(|| g.incoming(n.id));
        outgoing.into_iter().flatten().chain(
            incoming
                .into_iter()
                .flatten()
                .filter(move |e| dir != Direction::Both || e.from != e.to),
        )
    }

    /// Edges of `n` in a direction; BOTH = outgoing then incoming (skipping self-loops on the incoming side).
    pub fn edges_of(&self, n: NodeRef, dir: Direction) -> Vec<Edge> {
        let g = self.ex.graph(n.source);
        match dir {
            Direction::Outgoing => g.outgoing(n.id).collect(),
            Direction::Incoming => g.incoming(n.id).collect(),
            Direction::Both => {
                let mut v: Vec<Edge> = g.outgoing(n.id).collect();
                v.extend(g.incoming(n.id).filter(|e| e.from != e.to));
                v
            }
        }
    }

    fn edge_ok(
        &self,
        source: SourceIdx,
        e: &Edge,
        rel: &RelPattern,
        row: &Row,
        state: &MatchState,
    ) -> CypherResult<bool> {
        if !rel_type_matches(&rel.types, e) {
            return Ok(false);
        }
        if state.is_used(source, e) {
            return Ok(false);
        }
        if let Some(v) = &rel.variable {
            if let Some(existing) = crate::semantics::short_get(row, v) {
                let same = match existing {
                    Value::Rel(er) => er.source == source && er.edge == *e,
                    Value::List(l) => l.iter().any(
                        |x| matches!(x, Value::Rel(er) if er.source == source && er.edge == *e),
                    ),
                    _ => false,
                };
                if !same {
                    return Ok(false);
                }
            }
        }
        for (k, expr) in &rel.properties {
            let expected = self.ev.eval(expr, row)?;
            let er = EdgeRef {
                property_id: None,
                source,
                edge: *e,
            };
            let actual = super::props::rel_property(self.ex.graph(source), er, k, None);
            if !matches!(k.as_str(), "kind" | "virtual" | "dynamic") {
                return Ok(false);
            }
            if cypher_equals(&actual, &expected) != Some(true) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn target_ok(
        &self,
        tgt: NodeRef,
        tags: &[u8],
        np: &NodePattern,
        row: &Row,
    ) -> CypherResult<bool> {
        let tag = match self.ex.graph(tgt.source).node_tag(tgt.id) {
            Some(t) => t,
            None => return Ok(false),
        };
        if !tags.contains(&tag) {
            return Ok(false);
        }
        let tv = Value::Node(tgt);
        if let Some(v) = &np.variable {
            if let Some(existing) = crate::semantics::short_get(row, v) {
                if !matches!(existing, Value::Node(n) if *n == tgt) {
                    return Ok(false);
                }
            }
        }
        self.node_matches(&tv, np, row)
    }

    fn build_path(&self, nodes: &[Value], edges: &[EdgeRef]) -> Value {
        let source = edges
            .first()
            .map(|e| e.source)
            .or_else(|| match nodes.first() {
                Some(Value::Node(n)) => Some(n.source),
                _ => None,
            })
            .unwrap_or(0);
        let node_ids = nodes
            .iter()
            .filter_map(|v| match v {
                Value::Node(n) => Some(n.id),
                _ => None,
            })
            .collect();
        Value::Path(Arc::new(PathValue {
            property_path: None,
            source,
            nodes: node_ids,
            edges: edges.iter().map(|e| e.edge).collect(),
        }))
    }
}

/// The order one graph's nodes of a class are walked: the class's type id lists, each
/// in nodedata write order, merged by their current heads, smallest id first. With
/// ascending lists that is id order across types, as the Kotlin server walks it (the
/// order a LIMIT cuts); a type a frontend wrote out of id order keeps its own order
/// within the walk. The matcher and the partitioned evaluation share this one walk,
/// so both meet the graph's nodes, and first meet each group, in the same order.
pub(crate) struct MergedWalk<'a> {
    lists: Vec<(u8, &'a [u32], usize)>,
}

impl<'a> MergedWalk<'a> {
    pub(crate) fn new(lists: impl IntoIterator<Item = (u8, &'a [u32])>) -> Self {
        MergedWalk {
            lists: lists
                .into_iter()
                .filter(|(_, ids)| !ids.is_empty())
                .map(|(tag, ids)| (tag, ids, 0usize))
                .collect(),
        }
    }
}

impl Iterator for MergedWalk<'_> {
    type Item = (u8, u32);

    fn next(&mut self) -> Option<(u8, u32)> {
        let best = self
            .lists
            .iter()
            .enumerate()
            .map(|(i, (_, ids, pos))| (ids[*pos], i))
            .min()
            .map(|(_, i)| i)?;
        let (tag, ids, pos) = &mut self.lists[best];
        let item = (*tag, ids[*pos]);
        *pos += 1;
        if *pos >= ids.len() {
            self.lists.swap_remove(best);
        }
        Some(item)
    }
}

#[cfg(test)]
mod walk_tests {
    use super::MergedWalk;

    #[test]
    fn a_merged_walk_takes_the_smallest_head_and_keeps_each_lists_own_order() {
        let a = [5u32, 1];
        let b = [3u32];
        let w = [2u32, 9];
        let walk: Vec<(u8, u32)> =
            MergedWalk::new([(0u8, &a[..]), (1, &b[..]), (2, &w[..])]).collect();
        assert_eq!(walk, [(2, 2), (1, 3), (0, 5), (0, 1), (2, 9)]);
        // Ascending lists merge into id order; empty lists are skipped.
        let x = [1u32, 4, 6];
        let y = [2u32, 3, 5];
        let e: [u32; 0] = [];
        let ids: Vec<u32> = MergedWalk::new([(0u8, &x[..]), (1, &e[..]), (2, &y[..])])
            .map(|(_, id)| id)
            .collect();
        assert_eq!(ids, [1, 2, 3, 4, 5, 6]);
        assert_eq!(MergedWalk::new([(0u8, &e[..])]).count(), 0);
    }
}

#[cfg(test)]
#[path = "matching_tests.rs"]
mod matching_tests;
