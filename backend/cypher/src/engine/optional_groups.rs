//! Fuse a deliberately total OPTIONAL one-hop match into its WITH counts.
//!
//! Keep the aggregate states and encounter order, including unmatched seeds.
//! A registered immutable forward row can supply its degree directly to the
//! compact groups. Other admitted paths stream rows from the original matcher.
//! Arbitrary expressions or bounded work tokens keep the original clause boundaries.
use super::aggregate_state::DeferredCount;
use super::*;
use crate::ast::Direction;
use crate::semantics::short_get;
#[cfg(test)]
use crate::semantics::SHORT_ROW;
use crate::value::NodeRef;
use std::collections::HashSet;

struct Plan<'a> {
    patterns: &'a [Pattern],
    source: &'a str,
    target: &'a str,
    items: &'a [ReturnItem],
    order: Option<&'a [OrderItem]>,
}

impl<'a> Plan<'a> {
    fn build(clauses: &'a [Clause]) -> Option<Self> {
        let [Clause::Match {
            patterns,
            optional: true,
            where_clause: None,
        }, Clause::With {
            items: Some(items),
            distinct: false,
            where_clause: None,
        }, rest @ ..] = clauses
        else {
            return None;
        };
        let [pattern] = patterns.as_slice() else {
            return None;
        };
        let [a, b] = pattern.nodes.as_slice() else {
            return None;
        };
        let [rel] = pattern.rels.as_slice() else {
            return None;
        };
        let (source, target) = (a.variable.as_deref()?, b.variable.as_deref()?);
        if pattern.path_variable.is_some()
            || source == target
            || [source, target].iter().any(|name| is_internal_key(name))
            || [a, b]
                .iter()
                .any(|node| !node.labels.is_empty() || !node.properties.is_empty())
            || rel.variable.is_some()
            || rel.variable_length
            || rel.direction != Direction::Outgoing
            || !rel.properties.is_empty()
            || !matches!(rel.types.as_slice(), [kind] if kind.eq_ignore_ascii_case("DATAFLOW"))
        {
            return None;
        }
        let mut has_count = false;
        for item in items {
            match &item.expr {
                Expr::Variable(v) if v == source => {}
                Expr::Property { expr, key }
                    if key == "graphId"
                        && matches!(expr.as_ref(), Expr::Variable(v) if v == source) => {}
                Expr::CountStar => has_count = true,
                Expr::FunctionCall {
                    name,
                    args,
                    distinct: false,
                } if name.eq_ignore_ascii_case("count")
                    && matches!(args.as_slice(), [Expr::Variable(v)] if v == target) =>
                {
                    has_count = true
                }
                _ => return None,
            }
        }
        let names = item_names(items);
        if !has_count
            || names.iter().any(|name| is_internal_key(name))
            || names.iter().collect::<HashSet<_>>().len() != names.len()
        {
            return None;
        }
        // Ordering expressions are finalized only after every match, but keep
        // admission narrow and avoid alias/hidden aggregate scope differences.
        let order = next_order_by(rest);
        if order.is_some_and(|order| {
            order
                .iter()
                .any(|item| !matches!(&item.expr, Expr::Variable(v) if names.contains(v)))
        }) {
            return None;
        }
        Some(Self {
            patterns,
            source,
            target,
            items,
            order,
        })
    }

    fn total_inputs(&self, ex: &Executor, rows: &[Row]) -> CypherResult<bool> {
        // Admission can scan millions of seeds without entering the matcher.
        // Poll at entry, bounded row intervals, and completion like finalization.
        for (index, row) in rows.iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.check()?;
            }
            if short_get(row, self.target).is_some()
                || short_get(row, INTERNAL_WEIGHT_KEY).is_some()
            {
                ex.cancel.check()?;
                return Ok(false);
            }
            let Some(Value::Node(node)) = short_get(row, self.source) else {
                ex.cancel.check()?;
                return Ok(false);
            };
            let valid = match &ex.property_graph {
                Some(graph) => node.source == 0 && graph.node(node.id).is_some(),
                None => ex
                    .sources
                    .get(node.source as usize)
                    .is_some_and(|source| source.graph.has_node(node.id)),
            };
            if !valid {
                ex.cancel.check()?;
                return Ok(false);
            }
        }
        ex.cancel.check()?;
        Ok(true)
    }
}

// graphId is fixed by a native NodeRef's source. Use that identity as the
// compound grouping key only for the exact graph/source/count(target) shape.
struct CompactGroups<'a> {
    source: &'a str,
    target: &'a str,
    graph_expr: &'a Expr,
    columns: Vec<String>,
    groups: IndexMap<NodeRef, CompactGroup>,
}

struct CompactGroup {
    graph: Value,
    count: DeferredCount,
    provenance: Option<Value>,
}

impl<'a> CompactGroups<'a> {
    fn build(ex: &Executor, plan: &Plan<'a>) -> Option<Self> {
        #[cfg(test)]
        if COMPACT_DISABLED.with(|flag| flag.get()) {
            return None;
        }
        if ex.property_graph.is_some() || plan.order.is_some() {
            return None;
        }
        let [graph, source, count] = plan.items else {
            return None;
        };
        if !matches!(&graph.expr, Expr::Property { expr, key }
            if key == "graphId" && matches!(expr.as_ref(), Expr::Variable(v) if v == plan.source))
            || !matches!(&source.expr, Expr::Variable(v) if v == plan.source)
            || !matches!(&count.expr, Expr::FunctionCall {name, args, distinct: false}
                if name.eq_ignore_ascii_case("count") && matches!(args.as_slice(), [Expr::Variable(v)] if v == plan.target))
        {
            return None;
        }
        Some(Self {
            source: plan.source,
            target: plan.target,
            graph_expr: &graph.expr,
            columns: item_names(plan.items),
            groups: IndexMap::new(),
        })
    }

    /// A row the matcher produced: its target is the node the edge reached.
    fn consume(&mut self, ev: &Evaluator, row: Row) -> CypherResult<bool> {
        let increment = match short_get(&row, self.target) {
            Some(Value::Node(_)) => 1,
            Some(Value::Null) => 0,
            _ => unreachable!("original matcher or unmatched optional row"),
        };
        self.count(ev, row, increment)
    }

    /// A seed no edge leaves: the unmatched optional row, whose target is null. The group key,
    /// the graph and the provenance are all the source's, so the null is counted without first
    /// being written into the row under the target's name.
    fn consume_unmatched(&mut self, ev: &Evaluator, seed: Row) -> CypherResult<bool> {
        self.count(ev, seed, 0)
    }

    fn count_forward_row(
        &mut self,
        ex: &Executor,
        ev: &Evaluator,
        mut seed: Row,
        origin: NodeRef,
    ) -> CypherResult<()> {
        let source = &ex.sources[origin.source as usize];
        let mut degree = 0;
        for edge in source.adjacent_edges(ex, origin.id, false)? {
            ex.tick()?;
            if edge.matches_type("DATAFLOW") {
                if ex.cancel.is_cancelled() {
                    ex.cancel.integrity_checkpoint()?;
                }
                degree += 1;
            }
        }
        if degree != 0 {
            add_provenance(&mut seed, ex, &Value::Node(origin));
        }
        self.count(ev, seed, degree)?;
        Ok(())
    }

    fn count(&mut self, ev: &Evaluator, mut row: Row, increment: i64) -> CypherResult<bool> {
        let Some(Value::Node(node)) = short_get(&row, self.source) else {
            unreachable!("proved source")
        };
        let node = *node;
        match self.groups.entry(node) {
            indexmap::map::Entry::Occupied(mut entry) => {
                let group = entry.get_mut();
                group.count.add(increment);
                merge_provenance_value(&mut group.provenance, &row);
            }
            indexmap::map::Entry::Vacant(entry) => {
                let graph = ev.eval(self.graph_expr, &row)?;
                // An OPTIONAL group only retains this binding. Moving its value
                // releases the seed's hash table and other bindings at insertion.
                let provenance = row.swap_remove(INTERNAL_PROVENANCE_KEY);
                let mut count = DeferredCount::default();
                count.add(increment);
                entry.insert(CompactGroup {
                    graph,
                    count,
                    provenance,
                });
            }
        }
        Ok(true)
    }

    fn finish(self, ex: &Executor) -> CypherResult<(Vec<String>, Vec<Row>)> {
        // Every finished row has the same keys in the same order: the three columns (distinct
        // and not internal, or the plan was declined), then the provenance when the group has
        // one. Building each from its pairs hashed three names, grew the table for the fourth
        // and hashed that too; a copy of a row that already has the keys hashes nothing, and
        // its values are then set by position (Attempt335).
        let plain = Row::from([
            (self.columns[0].clone(), Value::Null),
            (self.columns[1].clone(), Value::Null),
            (self.columns[2].clone(), Value::Null),
        ]);
        let mut traced = plain.clone();
        traced.insert(INTERNAL_PROVENANCE_KEY.into(), Value::Null);
        assert!(
            plain.len() == 3 && traced.len() == 4,
            "proved distinct columns"
        );
        let mut rows = Vec::with_capacity(self.groups.len());
        for (index, (node, group)) in self.groups.into_iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.check()?;
            }
            // All groups, including zero-degree sinks, finish in encounter order
            // before any subsequent LIMIT can discard a row or hide overflow.
            let count = group.count.finish();
            let mut row = match group.provenance {
                Some(provenance) => {
                    let mut row = traced.clone();
                    row[3] = provenance;
                    row
                }
                None => plain.clone(),
            };
            row[0] = group.graph;
            row[1] = Value::Node(node);
            row[2] = Value::Int(count);
            rows.push(row);
        }
        ex.cancel.check()?;
        Ok((self.columns, rows))
    }
}

pub(super) fn try_proven_seed_scan(
    matcher: &Matcher,
    clauses: &[Clause],
) -> CypherResult<Option<(Vec<String>, Vec<Row>)>> {
    #[cfg(test)]
    if DISABLED.with(|flag| flag.get()) {
        return Ok(None);
    }
    let ex = matcher.ex;
    if super::super::optimizations_disabled() || ex.has_work_budget() {
        return Ok(None);
    }
    let [Clause::Match {
        patterns,
        optional: false,
        where_clause: None,
    }, tail @ ..] = clauses
    else {
        return Ok(None);
    };
    let [pattern] = patterns.as_slice() else {
        return Ok(None);
    };
    let [node] = pattern.nodes.as_slice() else {
        return Ok(None);
    };
    if pattern.path_variable.is_some()
        || !pattern.rels.is_empty()
        || node.labels.as_slice() != ["CallSite"]
        || !node.properties.is_empty()
    {
        return Ok(None);
    }
    let Some(plan) = Plan::build(tail) else {
        return Ok(None);
    };
    if node.variable.as_deref() != Some(plan.source) {
        return Ok(None);
    }
    let Some(CompactGroups { columns, .. }) = CompactGroups::build(ex, &plan) else {
        return Ok(None);
    };
    Ok(
        super::degree_groups::project_proven_degrees(matcher, &columns, true)?
            .map(|rows| (columns, rows)),
    )
}

pub(super) fn try_execute(
    ex: &Executor,
    matcher: &Matcher,
    ev: &Evaluator,
    clauses: &[Clause],
    rows: &mut Vec<Row>,
) -> CypherResult<Option<(Vec<String>, Vec<Row>)>> {
    #[cfg(test)]
    if DISABLED.with(|flag| flag.get()) {
        return Ok(None);
    }
    if super::super::optimizations_disabled() || ex.has_work_budget() {
        return Ok(None);
    }
    let Some(plan) = Plan::build(clauses) else {
        return Ok(None);
    };
    if !plan.total_inputs(ex, rows)? {
        return Ok(None);
    }
    #[cfg(test)]
    HITS.with(|hits| hits.set(hits.get() + 1));
    if let Some(mut groups) = CompactGroups::build(ex, &plan) {
        #[cfg(test)]
        COMPACT_HITS.with(|hits| hits.set(hits.get() + 1));
        // A seed starts at most one group, so the seeds bound the table. Sized once, it is
        // not copied into a table twice its size at every doubling on the way to millions
        // of groups, each copy touching fresh pages; the pages of a bound the groups do not
        // reach are never touched at all. A reservation the allocator refuses is not an
        // error: the table then grows as it did before (Attempt336).
        let _ = groups.groups.try_reserve(rows.len());
        // With canonical provenance, repeating the same graph binding or merge
        // cannot change the group. Once a seed breaks that invariant, keep using
        // the original matcher for later seeds that may merge into that group.
        let mut can_fold_forward = ex.cross;
        // Keep seed polling even though the matcher polls edges: sinks have none.
        for (index, seed) in std::mem::take(rows).into_iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.check()?;
            }
            if can_fold_forward {
                can_fold_forward = provenance_in_order(&seed);
                if can_fold_forward {
                    let Some(Value::Node(origin)) = short_get(&seed, groups.source) else {
                        unreachable!("proved source")
                    };
                    if ex.proven_outgoing_origin(*origin) {
                        #[cfg(test)]
                        FORWARD_FOLDS.with(|hits| hits.set(hits.get() + 1));
                        let origin = *origin;
                        groups.count_forward_row(ex, ev, seed, origin)?;
                        continue;
                    }
                }
            }
            let mut produced = false;
            matcher.match_patterns(&seed, plan.patterns, &mut |row| {
                produced = true;
                groups.consume(ev, row)
            })?;
            if !produced {
                groups.consume_unmatched(ev, seed)?;
            }
        }
        ex.cancel.check()?;
        return groups.finish(ex).map(Some);
    }
    let agg = AggPlan::new(plan.items, plan.order, ex.dialect)?;
    let mut groups: IndexMap<Vec<Key>, GroupAcc> = IndexMap::new();
    let mut consume = |row: Row| -> CypherResult<bool> {
        let mut keys = Vec::with_capacity(agg.group_exprs.len());
        let mut values = Vec::with_capacity(agg.group_exprs.len());
        for expr in &agg.group_exprs {
            let value = ev.eval(expr, &row)?;
            keys.push(value_key(&value));
            values.push(value);
        }
        let group = groups.entry(keys).or_insert_with(|| GroupAcc {
            first_row: row.clone(),
            group_values: values,
            agg_states: agg.states(),
        });
        for (at, aggregate) in agg.aggs.iter().enumerate() {
            let value = match &aggregate.arg {
                Some(expr) => ev.eval(expr, &row)?,
                None => star_input(aggregate, &row),
            };
            group.agg_states[at].push(value, 1);
        }
        merge_provenance(&mut group.first_row, &row);
        Ok(true)
    };
    // Ownership transfers only after admission. Release seeds as their matches
    // finish rather than retaining the entire initial MATCH during aggregation.
    for (index, mut seed) in std::mem::take(rows).into_iter().enumerate() {
        if index & 1023 == 0 {
            ex.cancel.check()?;
        }
        let mut produced = false;
        matcher.match_patterns(&seed, plan.patterns, &mut |row| {
            produced = true;
            consume(row)
        })?;
        if !produced {
            seed.insert(plan.target.to_owned(), Value::Null);
            consume(seed)?;
        }
    }
    ex.cancel.check()?;
    let output = finalize_groups(ev, &agg, plan.items, groups)?;
    ex.cancel.check()?;
    Ok(Some((item_names(plan.items), output)))
}

#[cfg(test)]
thread_local! {
    static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COMPACT_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static COMPACT_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FORWARD_FOLDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "optional_groups_tests.rs"]
mod tests;
