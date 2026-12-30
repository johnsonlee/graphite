//! Compact first-stage degree counts; traversal and the aggregate tail stay shared.
//!
//! For a physical source node, graphId is a deterministic source property, so the
//! two grouping keys (graphId, node) have exactly the same partition as NodeRef.
//! Keep encounter order and shared deferred overflow, without per-edge key/value
//! vectors or a generic aggregate-state allocation per source node.
use super::aggregate_state::DeferredCount;
use super::*;
use crate::ast::Direction;
use crate::value::NodeRef;

pub(super) struct DegreeGroups<'a> {
    variable: &'a str,
    graph_expr: &'a Expr,
    columns: Vec<String>,
    groups: IndexMap<NodeRef, DegreeGroup>,
}

struct DegreeGroup {
    graph: Value,
    count: DeferredCount,
    // Keep only the hidden value. Retaining a filtered row also keeps its
    // key and its full backing allocation alive until every node is counted.
    provenance: Option<Value>,
}

impl DegreeGroup {
    fn merge_ids(&mut self, row: &Row) {
        let Some(Value::List(ids)) = crate::semantics::short_get(row, INTERNAL_PROVENANCE_KEY)
        else {
            return;
        };
        for id in ids.iter() {
            if let Value::Str(id) = id {
                if let Some(Value::List(known)) = &mut self.provenance {
                    insert_provenance_id(known, id.clone());
                } else {
                    self.provenance = Some(Value::list(vec![Value::Str(id.clone())]));
                }
            }
        }
    }
}

impl<'a> DegreeGroups<'a> {
    pub(super) fn build(
        ex: &Executor,
        items: &'a [ReturnItem],
        shape: &FusedShape,
        patterns: &'a [Pattern],
        seeds: &[Row],
    ) -> Option<Self> {
        // Keep standalone WITH admission unchanged. Only the checked adjacent
        // projections below can borrow counts for other physical sources.
        if !Self::compact_with(patterns) {
            return None;
        }
        Self::for_projection(ex, items, shape, patterns, seeds)
    }

    fn compact_with(patterns: &[Pattern]) -> bool {
        matches!(patterns, [pattern] if pattern.nodes.first().is_some_and(|node| node.labels.as_slice() == ["CallSite"]))
    }

    fn for_projection(
        ex: &Executor,
        items: &'a [ReturnItem],
        shape: &FusedShape,
        patterns: &'a [Pattern],
        seeds: &[Row],
    ) -> Option<Self> {
        #[cfg(test)]
        if DISABLED.with(|flag| flag.get()) {
            return None;
        }
        if super::super::optimizations_disabled()
            || ex.property_graph.is_some()
            || shape.distinct
            || shape.order.is_some()
            || shape.where_clause.is_some()
            || seeds.len() != 1
            || !seeds[0].is_empty()
        {
            return None;
        }
        // Budgeted requests retain precisely the existing admission and tick path.
        let mut token = Some(ex.cancel.as_ref());
        while let Some(current) = token {
            if current.work.is_some() {
                return None;
            }
            token = current.parent.as_deref();
        }
        let [pattern] = patterns else { return None };
        let [source, target] = pattern.nodes.as_slice() else {
            return None;
        };
        let [rel] = pattern.rels.as_slice() else {
            return None;
        };
        let variable = source.variable.as_deref()?;
        if pattern.path_variable.is_some()
            // A single physical label can span several tags. Virtual methods
            // bind MethodRef rather than the NodeRef required by consume().
            || source.labels.len() != 1
            || !matches!(resolve_node_class(&source.labels), NodeClass::Tags(_))
            || !source.properties.is_empty()
            || !target.labels.is_empty()
            || !target.properties.is_empty()
            || target.variable.as_deref() == Some(variable)
            || rel.variable.is_some()
            || rel.variable_length
            || rel.direction != Direction::Outgoing
            || rel.types.as_slice() != ["DATAFLOW"]
            || !rel.properties.is_empty()
            || is_internal_key(variable)
            || target.variable.as_deref().is_some_and(is_internal_key)
        {
            return None;
        }
        let [graph, node, count] = items else {
            return None;
        };
        if !matches!(&graph.expr, Expr::Property { expr, key }
            if key == "graphId" && matches!(expr.as_ref(), Expr::Variable(v) if v == variable))
            || !matches!(&node.expr, Expr::Variable(v) if v == variable)
            || !matches!(count.expr, Expr::CountStar)
        {
            return None;
        }
        let columns = item_names(items);
        if columns.iter().any(|name| is_internal_key(name))
            || columns
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                != 3
        {
            return None;
        }
        Some(Self {
            variable,
            graph_expr: &graph.expr,
            columns,
            groups: IndexMap::new(),
        })
    }

    pub(super) fn consume(&mut self, ev: &Evaluator, mut row: Row) -> CypherResult<bool> {
        let Some(Value::Node(node)) = crate::semantics::short_get(&row, self.variable) else {
            unreachable!("admitted single physical DATAFLOW match binds a source node")
        };
        let node = *node;
        match self.groups.entry(node) {
            indexmap::map::Entry::Occupied(mut entry) => {
                let group = entry.get_mut();
                group.count.add(1);
                group.merge_ids(&row);
            }
            indexmap::map::Entry::Vacant(entry) => {
                // graphId cannot vary for repeated instances of one physical NodeRef.
                let graph = ev.eval(self.graph_expr, &row)?;
                let mut count = DeferredCount::default();
                count.add(1);
                entry.insert(DegreeGroup {
                    graph,
                    count,
                    provenance: row.swap_remove(INTERNAL_PROVENANCE_KEY),
                });
            }
        }
        Ok(true)
    }

    fn project(
        self,
        ex: &Executor,
        ev: &Evaluator,
        items: &[ReturnItem],
        order: Option<&[OrderItem]>,
    ) -> CypherResult<(Vec<String>, Vec<Row>)> {
        // Finish all counts before RETURN planning or evaluation.
        let mut finished = Vec::with_capacity(self.groups.len());
        // Poll every row in both passes through the evaluator. The executor
        // applies its normal cancellation and deadline cadence to these ticks.
        ex.cancel.check()?;
        for (node, group) in self.groups {
            ev.context().check_cancelled()?;
            let count = group.count.finish();
            finished.push((group.graph, node, count, group.provenance));
        }
        project_node_counts(ex, ev, self.columns, finished, true, items, order)
    }

    pub(super) fn finish(self, ex: &Executor) -> CypherResult<(Vec<String>, Vec<Row>)> {
        let mut rows = Vec::with_capacity(self.groups.len());
        for (index, (node, group)) in self.groups.into_iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.check()?;
            }
            // Finish every group before downstream ORDER/LIMIT, including LIMIT 0.
            let count = group.count.finish();
            let mut row = Row::from([
                (self.columns[0].clone(), group.graph),
                (self.columns[1].clone(), Value::Node(node)),
                (self.columns[2].clone(), Value::Int(count)),
            ]);
            if let Some(provenance) = group.provenance {
                row.insert(INTERNAL_PROVENANCE_KEY.into(), provenance);
            }
            rows.push(row);
        }
        Ok((self.columns, rows))
    }
}

// Only an adjacent histogram or maximum may borrow degree rows. Every other tail
// still receives the materialized WITH, including DISTINCT and filters.
pub(super) fn try_projection(
    ex: &Executor,
    matcher: &Matcher,
    ev: &Evaluator,
    seeds: &[Row],
    patterns: &[Pattern],
    shape: &FusedShape,
    tail: &[Clause],
) -> CypherResult<Option<(Vec<String>, Vec<Row>)>> {
    let [Clause::Return {
        distinct: false,
        items: Some(items),
    }, rest @ ..] = tail
    else {
        return Ok(None);
    };
    let (g, d, _path) = match items.as_slice() {
        [graph, degree, count] => {
            let (Expr::Variable(g), Expr::Variable(d), Expr::CountStar) =
                (&graph.expr, &degree.expr, &count.expr)
            else {
                return Ok(None);
            };
            (g, d, "degree-histogram")
        }
        [graph, maximum] => {
            let (
                Expr::Variable(g),
                Expr::FunctionCall {
                    name,
                    distinct: false,
                    args,
                },
            ) = (&graph.expr, &maximum.expr)
            else {
                return Ok(None);
            };
            let [Expr::Variable(d)] = args.as_slice() else {
                return Ok(None);
            };
            if !name.eq_ignore_ascii_case("max") {
                return Ok(None);
            }
            (g, d, "degree-maximum")
        }
        _ => return Ok(None),
    };
    let Some(input) = shape.items.as_deref() else {
        return Ok(None);
    };
    let Some(mut groups) = DegreeGroups::for_projection(ex, input, shape, patterns, seeds) else {
        return Ok(None);
    };
    if g != &groups.columns[0] || d != &groups.columns[2] || has_unknown_label(patterns) {
        return Ok(None);
    }
    #[cfg(test)]
    HISTOGRAMS.with(|hits| hits.set(hits.get() + 1));
    let scan = super::super::scan::ScanPlan::build(patterns, None);
    let hop = if scan.is_none() {
        super::super::hop::HopPlan::build(patterns, None)
    } else {
        None
    };
    ex.stream_match(
        matcher,
        ev,
        &seeds[0],
        patterns,
        None,
        &scan,
        &hop,
        &mut |row| groups.consume(ev, row),
    )?;
    let result = groups.project(ex, ev, items, next_order_by(rest))?;
    record_path!(_path);
    Ok(Some(result))
}

#[cfg(test)]
thread_local! {
    static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HISTOGRAMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };

}

#[cfg(test)]
#[path = "degree_groups_tests.rs"]
mod tests;
