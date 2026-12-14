//! Fuse a deliberately total OPTIONAL one-hop match into its WITH counts.
//!
//! Keep the original matcher, unmatched-null row, aggregate states and encounter
//! order. For an adjacent graph rollup, finish the WITH into compact values
//! before lending reusable rows to the ordinary RETURN accumulator. Bounded
//! work tokens keep the original clause boundaries.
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
    provenance: Row,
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

    fn count(&mut self, ev: &Evaluator, mut row: Row, increment: i64) -> CypherResult<bool> {
        let Some(Value::Node(node)) = short_get(&row, self.source) else {
            unreachable!("proved source")
        };
        let node = *node;
        match self.groups.entry(node) {
            indexmap::map::Entry::Occupied(mut entry) => {
                let group = entry.get_mut();
                group.count.add(increment);
                merge_provenance(&mut group.provenance, &row);
            }
            indexmap::map::Entry::Vacant(entry) => {
                let graph = ev.eval(self.graph_expr, &row)?;
                row.retain(|key, _| key == INTERNAL_PROVENANCE_KEY);
                let mut count = DeferredCount::default();
                count.add(increment);
                entry.insert(CompactGroup {
                    graph,
                    count,
                    provenance: row,
                });
            }
        }
        Ok(true)
    }

    // The adjacent RETURN must group only by the graph column. Leave
    // expansion, DISTINCT and other grouping shapes to normal projection.
    fn can_reduce(&self, items: &[ReturnItem]) -> bool {
        let [graph, aggregates @ ..] = items else {
            return false;
        };
        matches!(&graph.expr, Expr::Variable(v) if v == &self.columns[0])
            && !aggregates.is_empty()
            && aggregates.iter().all(|item| match &item.expr {
                Expr::CountStar => true,
                Expr::FunctionCall {
                    name,
                    distinct: false,
                    args,
                } if name.eq_ignore_ascii_case("sum") && args.len() == 1 => true,
                _ => false,
            })
    }

    fn reduce(
        self,
        ex: &Executor,
        ev: &Evaluator,
        items: &[ReturnItem],
        order: Option<&[OrderItem]>,
    ) -> CypherResult<Output> {
        // Finish every WITH count before RETURN planning or evaluation can
        // fail. Keep the original cancellation polls and encounter order.
        // Release seed maps in this polled pass, including for zero counts.
        let mut finished = Vec::with_capacity(self.groups.len());
        for (index, (node, group)) in self.groups.into_iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.check()?;
            }
            let count = group.count.finish();
            let ids = group.provenance.into_values().next();
            finished.push((group.graph, node, count, ids));
        }
        ex.cancel.check()?;
        ex.cancel.check()?; // pipeline entry for RETURN
        let plan = AggPlan::new(items, order, ex.dialect)?;
        let mut groups = IndexMap::new();
        let mut plain = self
            .columns
            .into_iter()
            .map(|key| (key, Value::Null))
            .collect::<Row>();
        let mut traced = plain.clone();
        traced.insert(INTERNAL_PROVENANCE_KEY.into(), Value::Null);
        for (graph, node, count, ids) in finished {
            let row = if let Some(value) = ids {
                traced[3] = value;
                &mut traced
            } else {
                &mut plain
            };
            row[0] = graph;
            row[1] = Value::Node(node);
            row[2] = Value::Int(count);
            accumulate_input(ev, &plan, &mut groups, &*row, Row::clone)?;
        }
        Ok(Output {
            columns: item_names(items),
            rows: finalize_groups(ev, &plan, items, groups)?,
            consumed: 3,
        })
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
        // Avoid keeping a string buffer more than twice the size of its
        // replacement for every output row.
        let first_key_limit = self.columns[0].len().saturating_mul(2);
        let mut rows = Vec::with_capacity(self.groups.len());
        for (index, (node, group)) in self.groups.into_iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.check()?;
            }
            // All groups, including zero-degree sinks, finish in encounter order
            // before any subsequent LIMIT can discard a row or hide overflow.
            let count = group.count.finish();
            // count retained only the provenance entry.
            let mut row = group.provenance;
            let provenance = row.first_mut().map(|(key, value)| {
                debug_assert_eq!(key, INTERNAL_PROVENANCE_KEY);
                std::mem::replace(value, Value::Null)
            });
            let template = if provenance.is_some() {
                &traced
            } else {
                &plain
            };
            if row.capacity() > template.capacity() {
                // A wide seed must not keep its oversized allocation in the output.
                row = template.clone();
            } else {
                if row
                    .first()
                    .is_some_and(|(key, _)| key.capacity() > first_key_limit)
                {
                    // The provenance value is already safe. Drop just its oversized
                    // key and let clone_from reuse the map in template order.
                    row.clear();
                }
                row.clone_from(template);
            }
            if let Some(value) = provenance {
                row[3] = value;
            }
            row[0] = group.graph;
            row[1] = Value::Node(node);
            row[2] = Value::Int(count);
            rows.push(row);
        }
        ex.cancel.check()?;
        Ok((self.columns, rows))
    }
}

pub(super) struct Output {
    pub(super) columns: Vec<String>,
    pub(super) rows: Vec<Row>,
    pub(super) consumed: usize,
}

pub(super) fn try_execute(
    ex: &Executor,
    matcher: &Matcher,
    ev: &Evaluator,
    clauses: &[Clause],
    rows: &mut Vec<Row>,
) -> CypherResult<Option<Output>> {
    #[cfg(test)]
    if DISABLED.with(|flag| flag.get()) {
        return Ok(None);
    }
    if super::super::optimizations_disabled() || has_work_budget(ex) {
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
        // Keep seed polling even though the matcher polls edges: sinks have none.
        for (index, seed) in std::mem::take(rows).into_iter().enumerate() {
            if index & 1023 == 0 {
                ex.cancel.check()?;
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
        if let [Clause::Return {
            distinct: false,
            items: Some(items),
        }, rest @ ..] = &clauses[2..]
        {
            if groups.can_reduce(items) {
                #[cfg(test)]
                REDUCED.with(|hits| hits.set(hits.get() + 1));
                return groups.reduce(ex, ev, items, next_order_by(rest)).map(Some);
            }
        }
        let (columns, rows) = groups.finish(ex)?;
        return Ok(Some(Output {
            columns,
            rows,
            consumed: 2,
        }));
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
    Ok(Some(Output {
        columns: item_names(plan.items),
        rows: output,
        consumed: 2,
    }))
}

fn has_work_budget(ex: &Executor) -> bool {
    let mut token = Some(ex.cancel.as_ref());
    while let Some(current) = token {
        if current.work.is_some() {
            return true;
        }
        token = current.parent.as_deref();
    }
    false
}

#[cfg(test)]
thread_local! {
    static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COMPACT_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REDUCED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COMPACT_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "optional_groups_tests.rs"]
mod tests;
