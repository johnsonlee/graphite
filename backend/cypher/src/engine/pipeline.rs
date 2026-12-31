//! Clause pipeline: MATCH / WHERE / WITH / RETURN / UNWIND / ORDER BY / SKIP / LIMIT / UNION.

use super::matching::{has_unknown_label, resolve_node_class, Matcher, NodeClass};
use super::partition::{row_weight, PartitionPlan, INTERNAL_WEIGHT_KEY};
use super::Executor;
use crate::ast::{Clause, Expr, Literal, OrderItem, Pattern, ReturnItem, StrOp};
use crate::eval::{contains_aggregation, is_aggregation_name, Evaluator};
use crate::functions::aggregate;
use crate::ordering::compare_order_values;
use crate::parser::parse_cached_with_dialect;
use crate::render::to_cypher_string;
use crate::semantics::{value_key, Key};
use crate::value::Value;
use crate::{CypherError, CypherResult};
use graphite_storage::node::TAG_CALL_SITE_NODE;
use indexmap::IndexMap;
use std::cmp::Ordering;
use std::sync::Arc;

#[path = "aggregate_state.rs"]
mod aggregate_state;
use aggregate_state::AggregateState;

#[path = "two_hop_groups.rs"]
mod two_hop_groups;

#[path = "degree_groups.rs"]
mod degree_groups;

#[path = "grouped_with.rs"]
mod grouped_with;

#[path = "collect_prefix.rs"]
mod collect_prefix;

#[path = "unwind_groups.rs"]
mod unwind_groups;

#[path = "optional_groups.rs"]
mod optional_groups;

pub type Row = IndexMap<String, Value>;

/// Hidden row key carrying cross-graph provenance (sorted unique graph ids as a list of strings).
pub const INTERNAL_PROVENANCE_KEY: &str = "\u{0}graphite.graphIds";
const ORDER_STASH_PREFIX: &str = "\u{0}order:";
const AGG_PLACEHOLDER_PREFIX: &str = "\u{0}agg:";

#[derive(Debug, Clone, Default)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Row>,
    /// Rows as plain values, when the query took the compact path. `rows` is then empty.
    ///
    /// Only an executor built with `with_compact` produces this, and only the HTTP
    /// Cypher route builds one: every other consumer keeps reading `rows`.
    pub compact: Option<CompactRows>,
    /// Whether at least one more row exists beyond the ones returned. Only an executor
    /// built with `with_probe` can set it: it runs every trailing literal `LIMIT n` as
    /// `n + 1`, keeps `n` rows, and records whether the extra one arrived. Without the
    /// probe, or when a segment's LIMIT is not a literal, this stays `false`.
    pub more: bool,
}

/// Projected rows without the per-row map: one `Vec<Value>` per row in `columns`
/// order, and the id of the graph each row came from, for provenance.
#[derive(Debug, Clone, Default)]
pub struct CompactRows {
    pub values: Vec<Vec<Value>>,
    pub graph_ids: Vec<Arc<str>>,
}

impl QueryResult {
    /// Provenance graph ids of a row (cross-graph mode), sorted.
    pub fn graph_ids(row: &Row) -> Vec<String> {
        match row.get(INTERNAL_PROVENANCE_KEY) {
            Some(Value::List(l)) => l
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect(),
            _ => vec![],
        }
    }
}

#[inline]
pub fn is_internal_key(k: &str) -> bool {
    k.starts_with('\u{0}')
}

/// Record the graph id of a bound node/relationship value (cross-graph mode only).
pub fn add_provenance(row: &mut Row, ex: &Executor, v: &Value) {
    if !ex.cross {
        return;
    }
    let source = match v {
        Value::Node(n) => n.source,
        Value::Rel(e) => e.source,
        Value::Method(m) => m.source,
        Value::Path(p) => p.source,
        _ => return,
    };
    let gid = ex.sources[source as usize].id.clone();
    add_provenance_id(row, gid);
}

pub fn add_provenance_id(row: &mut Row, gid: Arc<str>) {
    // The list is kept sorted by id, so a new id goes in at its sorted position,
    // in place when the row owns the list.
    if let Some(Value::List(ids)) = crate::semantics::short_get_mut(row, INTERNAL_PROVENANCE_KEY) {
        insert_provenance_id(ids, gid);
        return;
    }
    row.insert(
        INTERNAL_PROVENANCE_KEY.to_string(),
        Value::list(vec![Value::Str(gid)]),
    );
}

fn insert_provenance_id(ids: &mut Arc<Vec<Value>>, gid: Arc<str>) {
    let at = ids.partition_point(|x| x.as_str() < Some(&gid));
    if ids.get(at).and_then(|x| x.as_str()) == Some(&gid) {
        return;
    }
    Arc::make_mut(ids).insert(at, Value::Str(gid));
}

/// Whether a row's provenance is a list of ids in strictly ascending order, or absent:
/// the state in which merging the row's provenance into a copy of the row changes nothing.
fn provenance_in_order(row: &Row) -> bool {
    match crate::semantics::short_get(row, INTERNAL_PROVENANCE_KEY) {
        Some(Value::List(ids)) => {
            ids.iter().all(|id| matches!(id, Value::Str(_)))
                && ids
                    .windows(2)
                    .all(|pair| pair[0].as_str() < pair[1].as_str())
        }
        _ => true,
    }
}

pub(crate) fn merge_provenance(into: &mut Row, from: &Row) {
    if let Some(Value::List(l)) = crate::semantics::short_get(from, INTERNAL_PROVENANCE_KEY) {
        for v in l.iter() {
            if let Value::Str(s) = v {
                add_provenance_id(into, s.clone());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

impl Executor {
    /// Execute a query; `max_rows` injects/lowers a LIMIT per UNION segment (Kotlin `execute(cypher, maxRows)`).
    pub fn execute(&self, query: &str, max_rows: Option<usize>) -> CypherResult<QueryResult> {
        let clauses = parse_cached_with_dialect(query, self.dialect)?;
        self.execute_clauses(&clauses, max_rows)
    }

    pub fn execute_clauses(
        &self,
        clauses: &[Clause],
        max_rows: Option<usize>,
    ) -> CypherResult<QueryResult> {
        if let Some(graph) = &self.property_graph {
            let mut transaction = graph.begin_transaction(|| self.cancel.check())?;
            let result = self.execute_clauses_inner(clauses, max_rows);
            if result.is_ok() {
                transaction.commit();
            }
            result
        } else {
            self.execute_clauses_inner(clauses, max_rows)
        }
    }

    fn execute_clauses_inner(
        &self,
        clauses: &[Clause],
        max_rows: Option<usize>,
    ) -> CypherResult<QueryResult> {
        self.execute_clauses_seeded(clauses, max_rows, None)
    }

    /// Execute a read-only existential subquery over one correlated input row.
    /// It shares the production pipeline and cancellation budget; it does not
    /// start a nested write transaction or invent a second query interpreter.
    pub fn execute_correlated(&self, clauses: &[Clause], row: &Row) -> CypherResult<QueryResult> {
        if clauses.iter().any(|clause| {
            matches!(
                clause,
                Clause::Create(_)
                    | Clause::Merge { .. }
                    | Clause::Set(_)
                    | Clause::Remove(_)
                    | Clause::Delete { .. }
            )
        }) {
            return Err(CypherError::compilation(
                "SyntaxError",
                "InvalidClauseComposition",
                "Existential subqueries cannot update the graph",
            ));
        }
        let mut clauses = clauses.to_vec();
        // The concise EXISTS form has an implicit projection of matched rows.
        if !clauses
            .iter()
            .any(|clause| matches!(clause, Clause::Return { .. }))
        {
            clauses.push(Clause::Return {
                distinct: false,
                items: Some(vec![ReturnItem {
                    expr: Expr::Literal(crate::ast::Literal::Int(1)),
                    alias: Some("__exists".into()),
                    source_text: None,
                }]),
            });
        }
        self.execute_clauses_seeded(&clauses, None, Some(row))
    }

    fn execute_clauses_seeded(
        &self,
        clauses: &[Clause],
        max_rows: Option<usize>,
        seed: Option<&Row>,
    ) -> CypherResult<QueryResult> {
        self.cancel.check()?;
        if self.property_graph.is_none() {
            if let Some(name) = clauses.iter().find_map(|clause| match clause {
                Clause::Create(_) => Some("CREATE"),
                Clause::Merge { .. } => Some("MERGE"),
                Clause::Delete { .. } => Some("DELETE"),
                Clause::Set(_) => Some("SET"),
                Clause::Remove(_) => Some("REMOVE"),
                _ => None,
            }) {
                return Err(CypherError::NotImplemented(format!(
                    "{name} is not supported — graph is immutable"
                )));
            }
        }
        self.validate_procedure_calls(clauses)?;
        let seed_names = seed
            .map(|row| row.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        // Graphite's established queries are dynamically bound. Static M23
        // admission would change their errors, empty-input behavior and scope.
        let validated = if self.dialect == crate::CypherDialect::Graphite {
            let mut legacy = clauses.to_vec();
            for clause in &mut legacy {
                if let Clause::Return {
                    items: Some(items), ..
                }
                | Clause::With {
                    items: Some(items), ..
                } = clause
                {
                    for item in items {
                        item.source_text = None;
                    }
                }
            }
            legacy
        } else {
            crate::validation::resolve_with_bindings_and_dialect(
                clauses,
                self.procedures.as_deref(),
                &seed_names,
                self.dialect,
            )?
        };
        let clauses = validated.as_slice();
        // Split on UNION markers.
        let mut segments: Vec<(Vec<Clause>, bool)> = vec![(Vec::new(), false)];
        for c in clauses {
            if let Clause::Union { all } = c {
                segments.push((Vec::new(), *all));
            } else {
                segments.last_mut().unwrap().0.push(c.clone());
            }
        }
        // Explicit UNION projections must agree before either branch executes.
        // This is a native compile-time contract, not a renderer-side workaround.
        let mut union_columns: Option<Vec<String>> = None;
        if segments.len() > 1 && self.dialect == crate::CypherDialect::OpenCypherM23 {
            for (segment, _) in &segments {
                if let Some(Clause::Return {
                    items: Some(items), ..
                }) = segment
                    .iter()
                    .rev()
                    .find(|clause| matches!(clause, Clause::Return { .. }))
                {
                    let columns = item_names(items);
                    if union_columns
                        .as_ref()
                        .is_some_and(|expected| expected != &columns)
                    {
                        return Err(CypherError::Syntax {
                            position: 0,
                            message: "All UNION branches must return the same column names".into(),
                            detail: "DifferentColumnsInUnion",
                        });
                    }
                    union_columns = Some(columns);
                }
            }
        }
        let mut result: Option<QueryResult> = None;
        let mut more = false;
        let mut seen: std::collections::HashSet<Vec<Key>> = std::collections::HashSet::new();
        // A UNION that removes duplicates pages over distinct rows. It asks each branch for
        // one distinct row past the page, and only the combined result says whether a next
        // page exists. A branch it can deduplicate as it reads (`distinct_within_branch`)
        // answers that in one read. Any other branch is cut at the window's row count, may
        // then hold fewer distinct rows than the page needs, and is re-read with a larger
        // window, up to a cap.
        let deduplicating = segments.iter().skip(1).any(|(_, all)| !all);
        // Which branches the union deduplicates. A UNION removes duplicates from everything
        // before it and from its own branch; a UNION ALL appends its branch as it is. So a
        // branch is deduplicated when its own operator or any later one is a UNION, and the
        // branches after the last UNION keep every row: `a UNION b UNION ALL c` returns each
        // of c's rows, however often c repeats one.
        let deduplicated: Vec<bool> = (0..segments.len())
            .map(|i| segments.iter().skip(i.max(1)).any(|(_, all)| !all))
            .collect();
        let branches = segments.len();
        let page_rows = max_rows.map(|max| {
            if deduplicating {
                max.saturating_add(1)
            } else {
                max
            }
        });
        for (i, (original, all)) in segments.into_iter().enumerate() {
            let mut factor = 1usize;
            // A branch the union can deduplicate while it reads: every row its window holds
            // is then a distinct one, so one read establishes the page.
            // Only a branch the union deduplicates under a window is ever read again, with a
            // larger one. Every other branch (every query that is not such a UNION) is read
            // once and gives its clauses to that read: cloning them was a copy of the whole
            // query for each graph a request executes on (Attempt333).
            let reread = deduplicated[i] && page_rows.is_some();
            let distinct_branch =
                reread && distinct_within_branch(&mut original.clone(), self.dialect);
            let mut original = Some(original);
            let (r, cut) = loop {
                let mut seg = match &original {
                    Some(clauses) if reread => clauses.clone(),
                    _ => original
                        .take()
                        .expect("a branch that cannot be read again is read once"),
                };
                if distinct_branch {
                    distinct_within_branch(&mut seg, self.dialect);
                }
                self.fold_constant_limit(&mut seg);
                let window = page_rows.map(|rows| rows.saturating_mul(factor));
                let windowed = window.is_some_and(|max| inject_limit(&mut seg, max));
                // A windowed deduplicating branch already reads one distinct row past the page;
                // a raw probe on top would evaluate a row nothing needs (and whose error would
                // fail a page that ends before it). It was cut only if it filled its window.
                let keep = if self.probe && !(deduplicating && windowed) {
                    probe_limit(&mut seg)
                } else {
                    None
                };
                let mut r = {
                    let _first_occurrence = FirstOccurrence::set(self, distinct_branch);
                    if let Some(row) = seed {
                        self.run_segment_seeded(&seg, vec![row.clone()])?
                    } else {
                        // UNION counts and deduplicates ordinary rows before HTTP serialization.
                        self.run_segment(&seg, vec![Row::new()], self.compact && branches == 1)?
                    }
                };
                let beyond = keep.is_some_and(|n| trim_probe(&mut r, n));
                let cut = beyond && windowed;
                // Without the probe, a branch that filled its window may have been cut.
                let maybe_cut = cut
                    || (windowed && keep.is_none() && window.is_some_and(|w| r.rows.len() >= w));
                if let (true, true, Some(needed), Some(window)) =
                    (deduplicated[i], maybe_cut, page_rows, window)
                {
                    let earlier = result
                        .as_ref()
                        .map(|acc| distinct_keys(&acc.rows))
                        .unwrap_or_default();
                    let fresh = distinct_keys(&r.rows)
                        .into_iter()
                        .filter(|key| !earlier.contains(key))
                        .count();
                    if fresh < needed.saturating_sub(earlier.len()) {
                        // The branch's distinct prefix is not established yet: read more of
                        // it, or refuse rather than answer a page that lacks rows.
                        if window < union_branch_row_cap(needed) {
                            factor *= 2;
                            continue;
                        }
                        return Err(CypherError::Other(format!(
                            "A UNION branch repeats its rows too often to page: {window} of its rows hold only \
                             {fresh} new distinct rows, fewer than the page needs. Use UNION ALL with DISTINCT \
                             inside the branch, or narrow the branch"
                        )));
                    }
                }
                // A deduplicating branch cut by the window proves no next page on its own:
                // the combined, distinct result below decides. A row past the query's own
                // LIMIT is reported as for any other query.
                let cut = cut && !deduplicating;
                more |= beyond && (cut || !windowed);
                break (r, cut);
            };
            if cut {
                self.window_cut
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            match &mut result {
                None => {
                    if i == 0 {
                        result = Some(r);
                    }
                }
                Some(acc) => {
                    if all {
                        acc.rows.extend(r.rows);
                    } else {
                        // `seen` holds the keys of the accumulated rows only while those rows
                        // are distinct: the first UNION, and any UNION after a UNION ALL
                        // appended rows, starts over. Seeding on top of the keys of an
                        // earlier UNION dropped every row that UNION had kept
                        // (`1 UNION 2 UNION ALL 1 UNION 3` answered `3`).
                        if seen.len() != acc.rows.len() {
                            seen.clear();
                            acc.rows.retain(|row| seen.insert(visible_key(row)));
                        }
                        acc.rows.extend(
                            r.rows
                                .into_iter()
                                .filter(|row| seen.insert(visible_key(row))),
                        );
                    }
                    if acc.columns.is_empty() {
                        acc.columns = r.columns;
                    } else if self.collect_union_columns
                        && seed.is_none()
                        && acc.columns != r.columns
                    {
                        for name in r.columns {
                            if !acc.columns.contains(&name) {
                                acc.columns.push(name);
                            }
                        }
                    }
                }
            }
        }
        let mut res = result.unwrap_or_default();
        // A node or method the result returns is rendered by the caller after this returns (the
        // server materialises rows as it streams them), and rendering a field, parameter, return
        // or method reads the declared table; so a result that carries one from a graph whose
        // table is unreadable is noted here, before the caller can render it as if the graph
        // declared nothing.
        for row in &res.rows {
            for value in row.values() {
                self.note_declared_result_value(value);
            }
        }
        // A declared table this query needed and could not read ends the query here: the
        // rows were computed as if the graph declared nothing, which is not an answer.
        if let Some(message) = self.take_declared_failure() {
            return Err(crate::error::CypherError::runtime(message));
        }
        // Every branch got the window, so their union can exceed it: the page is the
        // combined result's first `max_rows` rows, and a row past them is the next page's.
        if let (Some(max), true) = (max_rows, branches > 1) {
            if res.rows.len() > max {
                res.rows.truncate(max);
                more = true;
                self.window_cut
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        res.more = more;
        // Strip internal keys except provenance.
        for row in &mut res.rows {
            row.retain(|k, _| !is_internal_key(k) || k == INTERNAL_PROVENANCE_KEY);
        }
        Ok(res)
    }

    /// Replaces a segment's trailing LIMIT expression that reads no row (literals,
    /// parameters, arithmetic: `LIMIT 2 + 6`, `LIMIT $n`) by its value, so the window and
    /// the probe see the limit a literal would give. An expression that does not evaluate
    /// to a count is left for the pipeline, which reports it as before.
    fn fold_constant_limit(&self, seg: &mut [Clause]) {
        let Some(Clause::Limit(expr)) = seg.last_mut() else {
            return;
        };
        if matches!(expr, Expr::Literal(_)) || !reads_no_row(expr) {
            return;
        }
        let ev = Evaluator::new(self, &self.params);
        if let Ok(n @ 0..) = eval_count(&ev, expr, None) {
            *expr = Expr::Literal(Literal::Int(n));
        }
    }

    fn run_segment_seeded(&self, clauses: &[Clause], rows: Vec<Row>) -> CypherResult<QueryResult> {
        self.run_segment(clauses, rows, false)
    }

    fn run_segment(
        &self,
        clauses: &[Clause],
        mut rows: Vec<Row>,
        compact: bool,
    ) -> CypherResult<QueryResult> {
        // Index-only shapes are answered before any row work begins.
        if rows.len() == 1
            && rows[0].is_empty()
            && self.property_graph.is_none()
            && !super::optimizations_disabled()
        {
            if let Some(result) = grouped_with::try_execute(self, clauses)? {
                record_path!("grouped-with");
                return Ok(result);
            }
            if let Some(r) = super::fastpath::count_star(self, clauses)? {
                record_path!("count-index");
                return Ok(r);
            }
            if let Some(r) = super::fastpath::grouped_call_site_property(self, clauses)? {
                record_path!("callsite-groups");
                return Ok(r);
            }
            // The dictionary fast path merges provenance and orders by value; a branch read
            // by first occurrence takes the scan.
            if !self.reads_first_occurrence() {
                if let Some(r) = super::fastpath::distinct_string_property(self, clauses)? {
                    record_path!("distinct-index");
                    return Ok(r);
                }
            }
            if let Some(plan) = super::ordered_property::OrderedPropertyPlan::build(clauses) {
                if let Some(result) = plan.run(self)? {
                    record_path!("ordered-property");
                    return Ok(result);
                }
            }
        }
        let ev = Evaluator::new(self, &self.params);
        let matcher = Matcher { ex: self, ev: &ev };
        let mut columns: Vec<String> = Vec::new();
        let mut i = 0;
        while i < clauses.len() {
            self.cancel.check()?;
            match &clauses[i] {
                Clause::Call(call) => {
                    let (fields, output) = self.execute_procedure(
                        rows,
                        call,
                        super::procedure_calls::standalone(clauses),
                    )?;
                    columns = fields;
                    rows = output;
                }
                Clause::Match {
                    patterns,
                    optional,
                    where_clause,
                } => {
                    if *optional {
                        if let Some(output) = optional_groups::try_execute(
                            self,
                            &matcher,
                            &ev,
                            &clauses[i..],
                            &mut rows,
                        )? {
                            columns = output.columns;
                            rows = output.rows;
                            i += output.consumed;
                            record_path!("optional-groups");
                            continue;
                        }
                    }
                    if self.property_graph.is_none()
                        && !*optional
                        && rows.len() == 1
                        && rows[0].is_empty()
                    {
                        // An aggregation whose expressions read no more of a node than
                        // its type or a few string columns runs once per partition of
                        // such nodes, weighted, and the clauses after the match run
                        // unchanged over those rows.
                        if let Some((plan, consumed)) = PartitionPlan::build(self, &clauses[i..]) {
                            rows = plan.rows(self, &ev)?;
                            record_path!("partition");
                            i += consumed;
                            continue;
                        }
                    }
                    if self.property_graph.is_none() && !*optional {
                        if let Some(plan) =
                            super::with_stream::WithStreamPlan::build(&clauses[i..], &rows)
                        {
                            if let Some(result) = plan.run(self, &matcher, &ev)? {
                                record_path!("with-stream");
                                return Ok(result);
                            }
                        }
                        if let Some(mut shape) = FusedShape::detect(&clauses[i..]) {
                            let out =
                                self.run_fused(&matcher, &ev, rows, patterns, &mut shape, compact)?;
                            record_path!("fused-return");
                            return Ok(out);
                        }
                        // `MATCH [WHERE] WITH ...`: the same streaming scan, projection
                        // and group-by as the RETURN shape, with the clauses after the
                        // WITH left to the loop. Without this the match ran through the
                        // generic matcher -- every node decoded, the WHERE interpreted
                        // per node, every survivor kept as a row until the WITH -- and a
                        // grouped count over a fleet timed out where the same query
                        // written with RETURN answered in milliseconds.
                        if let Some((shape, with_where, consumed)) =
                            FusedShape::detect_with(&clauses[i..])
                        {
                            let filtered_limit =
                                validated_projected_filter_limit(self, &clauses[i..], &rows)?;
                            let budget =
                                filtered_limit.or_else(|| compute_early_limit(&clauses[i..]));
                            let projected_filter = filtered_limit.and(with_where);
                            let prefix_caps = if with_where.is_none() {
                                collect_prefix_caps(&shape, &clauses[i + consumed..])
                            } else {
                                Vec::new()
                            };
                            if with_where.is_none() {
                                if let Some((cols, projected)) = degree_groups::try_projection(
                                    self,
                                    &matcher,
                                    &ev,
                                    &rows,
                                    patterns,
                                    &shape,
                                    &clauses[i + consumed..],
                                )? {
                                    columns = cols;
                                    rows = projected;
                                    i += consumed + 1;
                                    continue;
                                }
                            }
                            record_path!("fused-with");
                            let (cols, projected) = self.run_fused_with(
                                &matcher,
                                &ev,
                                rows,
                                patterns,
                                &shape,
                                budget,
                                &prefix_caps,
                                projected_filter,
                            )?;
                            columns = cols;
                            rows = projected;
                            if let Some(w) = with_where.filter(|_| projected_filter.is_none()) {
                                let mut out = Vec::with_capacity(rows.len());
                                for r in rows {
                                    self.tick()?;
                                    if ev.eval(w, &r)?.as_bool() == Some(true) {
                                        out.push(r);
                                    }
                                }
                                rows = out;
                            }
                            i += consumed;
                            continue;
                        }
                    }
                    let early_limit = compute_early_limit(&clauses[i..]);
                    record_path!("eager-match");
                    rows = self.exec_match(
                        &matcher,
                        &ev,
                        rows,
                        patterns,
                        *optional,
                        where_clause.as_ref(),
                        early_limit,
                    )?;
                }
                Clause::Where(expr) => {
                    let mut out = Vec::with_capacity(rows.len());
                    for r in rows {
                        self.tick()?;
                        if ev.eval(expr, &r)?.as_bool() == Some(true) {
                            out.push(r);
                        }
                    }
                    rows = out;
                }
                Clause::Unwind { expr, variable } => {
                    if let Some((cols, grouped)) =
                        unwind_groups::try_execute(self, &ev, &clauses[i..], &rows)?
                    {
                        columns = cols;
                        rows = grouped;
                        i += 4;
                        record_path!("pair-unwind");
                        continue;
                    }
                    let mut out = Vec::new();
                    for r in rows {
                        self.tick()?;
                        if let Value::List(l) = ev.eval(expr, &r)? {
                            for item in l.iter() {
                                self.tick()?;
                                let mut nr = r.clone();
                                nr.insert(variable.clone(), item.clone());
                                out.push(nr);
                            }
                        }
                    }
                    rows = out;
                }
                Clause::With {
                    distinct,
                    items,
                    where_clause,
                } => {
                    let order = next_order_by(&clauses[i + 1..]);
                    let standard = self.dialect == crate::CypherDialect::OpenCypherM23;
                    let (cols, projected) = project_filtered(
                        &ev,
                        rows,
                        items.as_deref(),
                        *distinct,
                        order,
                        if standard {
                            where_clause.as_ref()
                        } else {
                            None
                        },
                    )?;
                    columns = cols;
                    rows = projected;
                    if !standard {
                        if let Some(predicate) = where_clause {
                            let mut filtered = Vec::with_capacity(rows.len());
                            for row in rows {
                                self.tick()?;
                                if ev.eval(predicate, &row)?.as_bool() == Some(true) {
                                    filtered.push(row);
                                }
                            }
                            rows = filtered;
                        }
                    }
                }
                Clause::Return { distinct, items } => {
                    let order = next_order_by(&clauses[i + 1..]);
                    let (cols, projected) = project(&ev, rows, items.as_deref(), *distinct, order)?;
                    columns = cols;
                    rows = projected;
                }
                Clause::OrderBy(items) => {
                    rows = order_rows(&ev, rows, items)?;
                }
                Clause::Skip(expr) => {
                    let n = eval_count(&ev, expr, rows.first())?;
                    if n < 0 {
                        return Err(CypherError::Other(format!(
                            "Requested element count {n} is less than zero."
                        )));
                    }
                    rows = rows.into_iter().skip(n as usize).collect();
                }
                Clause::Limit(expr) => {
                    let n = eval_count(&ev, expr, rows.first())?;
                    if n < 0 {
                        return Err(CypherError::Other(format!(
                            "Requested element count {n} is less than zero."
                        )));
                    }
                    rows.truncate(n as usize);
                }
                Clause::Create(patterns) if self.property_graph.is_some() => {
                    rows = super::property_matching::create(self, rows, patterns)?;
                }
                Clause::Create(_) => {
                    return Err(CypherError::NotImplemented(
                        "CREATE is not supported — graph is immutable".into(),
                    ))
                }
                Clause::Merge {
                    pattern,
                    on_create,
                    on_match,
                } if self.property_graph.is_some() => {
                    rows =
                        super::property_updates::merge(self, rows, pattern, on_create, on_match)?;
                }
                Clause::Merge { .. } => {
                    return Err(CypherError::NotImplemented(
                        "MERGE is not supported — graph is immutable".into(),
                    ))
                }
                Clause::Delete { detach, exprs } if self.property_graph.is_some() => {
                    super::property_updates::delete(self, &rows, exprs, *detach)?;
                }
                Clause::Delete { .. } => {
                    return Err(CypherError::NotImplemented(
                        "DELETE is not supported — graph is immutable".into(),
                    ))
                }
                Clause::Set(items) if self.property_graph.is_some() => {
                    super::property_updates::set(self, &rows, items)?;
                }
                Clause::Set(_) => {
                    return Err(CypherError::NotImplemented(
                        "SET is not supported — graph is immutable".into(),
                    ))
                }
                Clause::Remove(items) if self.property_graph.is_some() => {
                    super::property_updates::remove(self, &rows, items)?;
                }
                Clause::Remove(_) => {
                    return Err(CypherError::NotImplemented(
                        "REMOVE is not supported — graph is immutable".into(),
                    ))
                }
                Clause::Union { .. } => {
                    return Err(CypherError::NotImplemented(
                        "UNION is handled by CypherExecutor, not QueryPipeline".into(),
                    ))
                }
            }
            i += 1;
        }
        if self.property_graph.is_some()
            && !clauses.iter().any(|c| matches!(c, Clause::Return { .. }))
            && !super::procedure_calls::standalone(clauses)
        {
            return Ok(QueryResult::default());
        }
        if columns.is_empty() {
            if let Some(first) = rows.first() {
                columns = first
                    .keys()
                    .filter(|k| !is_internal_key(k))
                    .cloned()
                    .collect();
            }
        }
        // Strip order stashes.
        for r in &mut rows {
            r.retain(|k, _| {
                !k.starts_with(ORDER_STASH_PREFIX) && !k.starts_with(AGG_PLACEHOLDER_PREFIX)
            });
        }
        Ok(QueryResult {
            columns,
            rows,
            compact: None,
            more: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_match(
        &self,
        matcher: &Matcher,
        ev: &Evaluator,
        rows: Vec<Row>,
        patterns: &[Pattern],
        optional: bool,
        where_clause: Option<&Expr>,
        early_limit: Option<usize>,
    ) -> CypherResult<Vec<Row>> {
        let mut out: Vec<Row> = Vec::new();
        if self.property_graph.is_none() && has_unknown_label(patterns) && !optional {
            return Ok(out);
        }
        for r in rows {
            let mut produced = false;
            let mut stop = false;
            {
                let mut emit = |row: Row| -> CypherResult<bool> {
                    if let Some(w) = where_clause {
                        if ev.eval(w, &row)?.as_bool() != Some(true) {
                            return Ok(true);
                        }
                    }
                    produced = true;
                    out.push(row);
                    if let Some(l) = early_limit {
                        if out.len() >= l {
                            stop = true;
                            return Ok(false);
                        }
                    }
                    Ok(true)
                };
                if self.property_graph.is_some() || !(has_unknown_label(patterns)) {
                    matcher.match_patterns(&r, patterns, &mut emit)?;
                }
            }
            if optional && !produced {
                let mut nr = r.clone();
                for p in patterns {
                    for v in p.variables() {
                        if !nr.contains_key(v) {
                            nr.insert(v.to_string(), Value::Null);
                        }
                    }
                }
                out.push(nr);
            }
            if stop {
                break;
            }
        }
        Ok(out)
    }

    /// Fused MATCH [WHERE] RETURN [ORDER BY] [SKIP] [LIMIT] streaming execution.
    fn run_fused(
        &self,
        matcher: &Matcher,
        ev: &Evaluator,
        rows: Vec<Row>,
        patterns: &[Pattern],
        shape: &mut FusedShape,
        compact: bool,
    ) -> CypherResult<QueryResult> {
        if has_unknown_label(patterns) {
            // No candidates: projection over zero rows.
            let (cols, out) = project(
                ev,
                vec![],
                shape.items.as_deref(),
                shape.distinct,
                shape.order.as_deref(),
            )?;
            return finish_fused(ev, cols, out, shape);
        }
        let skip = match &shape.skip {
            Some(e) => Some(eval_count(ev, e, None)?),
            None => None,
        };
        let limit = match &shape.limit {
            Some(e) => Some(eval_count(ev, e, None)?),
            None => None,
        };
        if let Some(n) = skip.filter(|n| *n < 0).or(limit.filter(|n| *n < 0)) {
            return Err(CypherError::Other(format!(
                "Requested element count {n} is less than zero."
            )));
        }
        let budget: Option<usize> = match (skip, limit) {
            (_, None) => None,
            (Some(s), Some(l)) => Some((s + l) as usize),
            (None, Some(l)) => Some(l as usize),
        };
        let aggregated = match &shape.items {
            Some(items) => items
                .iter()
                .any(|it| aggregation_in_mode(&it.expr, self.dialect)),
            None => false,
        };
        let items = shape.items.as_deref();
        let scan = super::scan::ScanPlan::build(patterns, shape.where_clause.as_ref());
        let hop = if scan.is_none() {
            super::hop::HopPlan::build(patterns, shape.where_clause.as_ref())
        } else {
            None
        };

        // The compact path: no ordering, no DISTINCT, a single empty seed (so nothing
        // precedes the MATCH), a pushed-down scan, and a RETURN of the scanned node's
        // own properties. Everything a row would carry is then already in hand.
        if !aggregated && compact && shape.order.is_none() && !shape.distinct {
            if let (Some(plan), Some(items), [seed]) = (&scan, items, rows.as_slice()) {
                if seed.is_empty() {
                    if let Some(keys) = simple_property_keys(items, plan.variable()) {
                        let columns = item_names(items);
                        let mut values: Vec<Vec<Value>> = Vec::new();
                        let mut graph_ids: Vec<Arc<str>> = Vec::new();
                        // A zero budget means no rows: the sink below only checks the
                        // budget after keeping a row, so it must not run at all.
                        if budget == Some(0) {
                            return Ok(QueryResult {
                                columns,
                                rows: Vec::new(),
                                compact: Some(CompactRows { values, graph_ids }),
                                more: false,
                            });
                        }
                        plan.run_nodes(
                            self,
                            ev,
                            shape.where_clause.as_ref(),
                            &keys,
                            &mut |v, g| {
                                values.push(v);
                                graph_ids.push(g);
                                Ok(budget.is_none_or(|b| values.len() < b))
                            },
                        )?;
                        let skipped = skip.unwrap_or(0).max(0) as usize;
                        record_path!("compact");
                        if skipped > 0 {
                            let n = skipped.min(values.len());
                            values.drain(..n);
                            graph_ids.drain(..n);
                        }
                        return Ok(QueryResult {
                            columns,
                            rows: Vec::new(),
                            compact: Some(CompactRows { values, graph_ids }),
                            more: false,
                        });
                    }
                }
            }
        }

        let ordered_capacity = prepare_bounded_order(shape, aggregated, patterns, &rows);
        let (columns, out) = self.fused_rows(
            matcher,
            ev,
            rows,
            patterns,
            shape,
            &scan,
            &hop,
            budget,
            aggregated,
            ordered_capacity,
            &[],
            keep_projected,
        )?;
        finish_fused(ev, columns, out, shape)
    }

    /// Fused MATCH [WHERE] WITH: the rows the WITH projects, exactly as `project` would
    /// build them from the generic match -- order stashes, provenance and all.
    /// A proven scalar `projected_filter` runs before counting accepted rows;
    /// otherwise the loop handles WITH's WHERE after this returns. `budget` is
    /// present only when compute_early_limit or projected_filter_limit proves it
    /// bounds the rows emitted here.
    #[allow(clippy::too_many_arguments)]
    fn run_fused_with(
        &self,
        matcher: &Matcher,
        ev: &Evaluator,
        rows: Vec<Row>,
        patterns: &[Pattern],
        shape: &FusedShape,
        budget: Option<usize>,
        prefix_caps: &[Option<usize>],
        projected_filter: Option<&Expr>,
    ) -> CypherResult<(Vec<String>, Vec<Row>)> {
        if projected_filter.is_some() && budget == Some(0) {
            // The admitted projection is total and scalar. No candidate is needed
            // for a zero limit; HTTP probing rewrites this to one when requested.
            return Ok((item_names(shape.items.as_deref().unwrap()), Vec::new()));
        }
        if has_unknown_label(patterns) {
            return project(
                ev,
                vec![],
                shape.items.as_deref(),
                shape.distinct,
                shape.order.as_deref(),
            );
        }
        let aggregated = match &shape.items {
            Some(items) => items
                .iter()
                .any(|it| aggregation_in_mode(&it.expr, self.dialect)),
            None => false,
        };
        if projected_filter.is_none() {
            if let Some(result) =
                collect_prefix::try_execute(self, ev, &rows, patterns, shape, prefix_caps)?
            {
                record_path!("collect-prefix");
                return Ok(result);
            }
        }
        let scan = super::scan::ScanPlan::build(patterns, shape.where_clause.as_ref());
        let hop = if scan.is_none() {
            super::hop::HopPlan::build(patterns, shape.where_clause.as_ref())
        } else {
            None
        };
        // Dispatch once per query so ordinary scans and ordered projections
        // do not load or test an absent filter for every projected row.
        macro_rules! project_rows {
            ($accepts:expr) => {
                self.fused_rows(
                    matcher,
                    ev,
                    rows,
                    patterns,
                    shape,
                    &scan,
                    &hop,
                    budget,
                    aggregated,
                    None,
                    prefix_caps,
                    $accepts,
                )
            };
        }
        match projected_filter {
            Some(predicate) => project_rows!(|projected| {
                self.tick()?;
                Ok(ev.eval(predicate, projected)?.as_bool() == Some(true))
            }),
            None => project_rows!(keep_projected),
        }
    }

    /// Stream the match into the projection: a group-by when the items aggregate, a
    /// row per match otherwise, stopping at `budget` rows where the shape allows it.
    /// Returns the columns and the rows before ORDER BY / SKIP / LIMIT are applied.
    #[allow(clippy::too_many_arguments)]
    fn fused_rows(
        &self,
        matcher: &Matcher,
        ev: &Evaluator,
        rows: Vec<Row>,
        patterns: &[Pattern],
        shape: &FusedShape,
        scan: &Option<super::scan::ScanPlan>,
        hop: &Option<super::hop::HopPlan>,
        budget: Option<usize>,
        aggregated: bool,
        ordered_capacity: Option<usize>,
        prefix_caps: &[Option<usize>],
        accepts: impl Fn(&Row) -> CypherResult<bool>,
    ) -> CypherResult<(Vec<String>, Vec<Row>)> {
        let items = shape.items.as_deref();
        if aggregated {
            // Streaming group-by.
            let items = items.unwrap();
            if let Some(mut groups) =
                two_hop_groups::TwoHopGroups::build(self, items, shape, patterns, &rows)
            {
                record_path!("two-hop-groups");
                for row in &rows {
                    self.stream_match(
                        matcher,
                        ev,
                        row,
                        patterns,
                        shape.where_clause.as_ref(),
                        scan,
                        hop,
                        &mut |row| groups.consume(ev, row),
                    )?;
                }
                return groups.finish(self);
            }
            if let Some(mut groups) =
                degree_groups::DegreeGroups::build(self, items, shape, patterns, &rows)
            {
                record_path!("degree-groups");
                for row in &rows {
                    self.stream_match(
                        matcher,
                        ev,
                        row,
                        patterns,
                        shape.where_clause.as_ref(),
                        scan,
                        hop,
                        &mut |row| groups.consume(ev, row),
                    )?;
                }
                return groups.finish(self);
            }
            let mut plan = AggPlan::new(items, shape.order.as_deref(), self.dialect)?;
            plan.prefix_caps = prefix_caps.to_vec();
            record_path!("stream-aggregate");
            let columns = item_names(items);
            let mut groups: IndexMap<Vec<Key>, GroupAcc> = IndexMap::new();
            let mut consume = |row: Row| -> CypherResult<bool> {
                accumulate_group(ev, &plan, &mut groups, row)?;
                Ok(true)
            };
            for r in rows {
                self.stream_match(
                    matcher,
                    ev,
                    &r,
                    patterns,
                    shape.where_clause.as_ref(),
                    scan,
                    hop,
                    &mut consume,
                )?;
            }
            let out = finalize_groups(ev, &plan, items, groups)?;
            return Ok((columns, out));
        }

        // Non-aggregated: stream projection.
        let mut out: Vec<Row> = Vec::new();
        let mut top = ordered_capacity
            .map(|capacity| BoundedOrderedRows::new(capacity, shape.order.as_deref().unwrap()));
        let mut columns: Vec<String> = items.map(item_names).unwrap_or_default();
        // Index of each distinct key into `out`, not just the set of keys. Finding the
        // row to merge provenance into by scanning `out` is linear, and it runs once per
        // duplicate — quadratic on the shape that produces duplicates by the million.
        let mut seen: std::collections::HashMap<Vec<Key>, usize> = std::collections::HashMap::new();
        // A cross-graph DISTINCT cannot stop when it has enough rows. Each row carries the
        // set of graphs it was seen in, and a graph reached after the limit can still hold
        // a duplicate of a row already emitted — which belongs in that row's provenance.
        // The baseline keeps scanning for exactly this reason; stopping early produced
        // rows identical in every visible column but missing a contributing graph.
        let names = items.map(item_names).unwrap_or_default();
        let first_occurrence = self.reads_first_occurrence();
        let distinct_provenance = shape.distinct && self.cross && !first_occurrence;
        // Provenance completion runs as a targeted second pass where it can, so the
        // first pass may stop at the limit like any other.
        let targeted = distinct_provenance
            .then(|| provenance_property(items))
            .flatten();
        let needs_all = shape.order.is_some() || (distinct_provenance && targeted.is_none());
        // The baseline streams `MATCH .. WHERE .. RETURN DISTINCT .. ORDER BY .. LIMIT n`
        // through one pass that ranks each distinct row by sort values read from its
        // first match's bindings, so `ORDER BY n.x` sorts there even though the
        // projected row has no `n`. Its general pipeline, which every other DISTINCT
        // shape takes, sorts the projected rows and so leaves scan order untouched.
        let order_before_distinct = shape.distinct
            && shape.where_clause.is_some()
            && shape.order.is_some()
            && budget.is_some_and(|b| b > 0)
            && items.is_some_and(|items| {
                !items
                    .iter()
                    .any(|it| matches!(&it.expr, Expr::Variable(v) if v == "*"))
            });
        let mut consume = |row: Row| -> CypherResult<bool> {
            let projected = project_row(
                ev,
                &row,
                items,
                &names,
                shape.order.as_deref(),
                shape.distinct,
                order_before_distinct,
                &mut columns,
            )?;
            if !accepts(&projected)? {
                return Ok(true);
            }
            if let Some(top) = &mut top {
                // Project every row first, including every expression and order stash.
                // Losing rows must still report errors and consume the normal scan work.
                if top.encounter & 1023 == 0 {
                    self.cancel.check()?;
                }
                top.push(projected);
                return Ok(true);
            }
            if shape.distinct {
                let k = visible_key(&projected);
                match seen.get(&k) {
                    Some(&at) => {
                        // A branch the union deduplicates by first occurrence keeps that
                        // occurrence as it is.
                        if !first_occurrence {
                            merge_provenance(&mut out[at], &projected);
                        }
                        return Ok(true);
                    }
                    None => {
                        // Past the limit the scan continues only to complete provenance,
                        // so further distinct rows are not collected -- unless every
                        // row is needed anyway: with ORDER BY the winning values can
                        // occur after the budget and must still be collected.
                        if distinct_provenance
                            && !needs_all
                            && budget.is_some_and(|b| out.len() >= b)
                        {
                            return Ok(true);
                        }
                        seen.insert(k, out.len());
                    }
                }
            }
            out.push(projected);
            if !needs_all {
                if let Some(b) = budget {
                    if out.len() >= b {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        };
        let seeds: Vec<Row> = rows.clone();
        let mut cut_short = false;
        for r in rows {
            let cont = self.stream_match(
                matcher,
                ev,
                &r,
                patterns,
                shape.where_clause.as_ref(),
                scan,
                hop,
                &mut consume,
            )?;
            if !cont {
                cut_short = true;
                break;
            }
        }
        // `consume` borrowed `out` and `seen`; its last use is above.
        #[allow(clippy::drop_non_drop)]
        drop(consume);

        if let Some(top) = top {
            self.cancel.check()?;
            return Ok((columns, top.into_encounter_order()));
        }

        // Second pass: complete the provenance of the rows already chosen.
        //
        // A cross-graph DISTINCT row carries the graphs it was seen in, and a graph
        // reached after the limit can still hold a duplicate of a row already emitted.
        // Scanning on to find those costs as much as the query itself. Instead the rows
        // are now known, so their values become the filter: `<property> = one of these`
        // is a disjunction of equalities, which the pushdown answers by binary search in
        // each dictionary and an intersection with the original predicate. Nothing new is
        // collected -- only the provenance of what is already there is merged.
        //
        // It is only needed when the first pass stopped early. A scan that ran to the end
        // has already merged every duplicate's graph into its row, so the second pass
        // would re-plan all sixty-four graphs to learn nothing -- which is what happened
        // on every DISTINCT query whose distinct values were fewer than its LIMIT, and
        // those are most of them.
        if let Some((column, property, variable)) = targeted.filter(|_| cut_short) {
            if let Some(filter) = selected_value_filter(&out, &column, &property, &variable) {
                let combined = match shape.where_clause.clone() {
                    Some(w) => Expr::And(Box::new(w), Box::new(filter)),
                    None => filter,
                };
                let scan2 = super::scan::ScanPlan::build(patterns, Some(&combined));
                let mut merge = |row: Row| -> CypherResult<bool> {
                    let projected = project_row(
                        ev,
                        &row,
                        items,
                        &names,
                        shape.order.as_deref(),
                        shape.distinct,
                        order_before_distinct,
                        &mut columns,
                    )?;
                    if let Some(&at) = seen.get(&visible_key(&projected)) {
                        merge_provenance(&mut out[at], &projected);
                    }
                    Ok(true)
                };
                for r in &seeds {
                    self.stream_match(
                        matcher,
                        ev,
                        r,
                        patterns,
                        Some(&combined),
                        &scan2,
                        &None,
                        &mut merge,
                    )?;
                }
            }
        }
        Ok((columns, out))
    }

    /// Enumerate matches of `patterns` from `row`, applying the WHERE filter (and scan pushdown).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stream_match(
        &self,
        matcher: &Matcher,
        ev: &Evaluator,
        row: &Row,
        patterns: &[Pattern],
        where_clause: Option<&Expr>,
        scan: &Option<super::scan::ScanPlan>,
        hop: &Option<super::hop::HopPlan>,
        consume: &mut dyn FnMut(Row) -> CypherResult<bool>,
    ) -> CypherResult<bool> {
        let mut emit = |r: Row| -> CypherResult<bool> {
            if let Some(w) = where_clause {
                if ev.eval(w, &r)?.as_bool() != Some(true) {
                    return Ok(true);
                }
            }
            consume(r)
        };
        // An exact id names the node outright: cheaper than any scan.
        if let Some(plan) = super::id_candidate::IdCandidatePlan::build(patterns, where_clause, row)
        {
            record_path!("id-seek");
            return plan.run(self, matcher, patterns, &mut emit);
        }
        // Filter literal starting nodes before expanding their fixed or variable-length
        // paths.  The full WHERE remains in `emit`, after every variable is bound.
        if let Some(plan) = super::string_seed::StringSeedPlan::build(patterns, where_clause, row) {
            record_path!("string-seed");
            return plan.run(self, ev, matcher, patterns, &mut emit);
        }
        if let Some(plan) = scan {
            if row.is_empty() {
                record_path!("scan");
                return plan.run(self, ev, row, where_clause, consume);
            }
        }
        if let Some(plan) = hop {
            if row.is_empty() {
                record_path!("hop");
                return plan.run(self, ev, matcher, patterns, where_clause, consume);
            }
        }
        if let Some(plan) =
            super::method_source_guard::MethodSourceGuard::build(self, patterns, where_clause, row)
        {
            record_path!("method-guard");
            return plan.run(self, &mut emit);
        }
        record_path!("matcher");
        matcher.match_patterns(row, patterns, &mut emit)
    }
}

// Bound retained rows, not scan work. Other shapes keep the complete general path:
// DISTINCT needs all keys/provenance, aggregates need all inputs, and nonliteral
// counts can depend on the first sorted row. WITH must not truncate its output.
const MAX_BOUNDED_ORDER_ROWS: usize = 65_536;

fn bounded_order_capacity(
    shape: &FusedShape,
    aggregated: bool,
    patterns: &[Pattern],
    seeds: &[Row],
) -> Option<usize> {
    if aggregated || shape.distinct || shape.order.as_ref()?.is_empty() {
        return None;
    }
    let items = shape.items.as_ref()?;
    if items.is_empty()
        || items
            .iter()
            .any(|item| matches!(&item.expr, Expr::Variable(v) if v == "*"))
    {
        return None;
    }
    // The general comparator is not a total preorder on every Value domain:
    // Node~Method ties and mixed floating/integer comparisons are nontransitive.
    // Prove Int/Str/null sort keys before discarding anything; never discover an
    // unsupported domain after eviction and try to recover by scanning again.
    let [seed] = seeds else { return None };
    let [pattern] = patterns else { return None };
    let [node] = pattern.nodes.as_slice() else {
        return None;
    };
    if !seed.is_empty()
        || pattern.path_variable.is_some()
        || !pattern.rels.is_empty()
        || !matches!(
            resolve_node_class(&node.labels),
            NodeClass::Tags(tags) if tags.as_slice() == [TAG_CALL_SITE_NODE]
        )
    {
        return None;
    }
    let variable = node.variable.as_ref()?;
    let names = item_names(items);
    if names.iter().any(|name| is_internal_key(name))
        || names.iter().collect::<std::collections::HashSet<_>>().len() != names.len()
    {
        return None;
    }
    // These CallSite properties have fixed scalar domains in node_property.
    // Strings use the same UTF-16 ordering as the final stable sort; Int/Str/null
    // also have a fixed cross-type rank. Expressions with an unproven domain
    // still use the full-sort path, without discarding or rescanning any rows.
    let ordered_scalar = |expr: &Expr| match expr {
        Expr::Literal(Literal::Int(_) | Literal::Str(_) | Literal::Null) => true,
        Expr::Property { expr, key } => {
            matches!(expr.as_ref(), Expr::Variable(v) if v == variable)
                && matches!(
                    key.as_str(),
                    "id" | "ordinal"
                        | "line"
                        | "callee_class"
                        | "callee_name"
                        | "callee_signature"
                        | "callee_descriptor"
                        | "caller_class"
                        | "caller_name"
                        | "caller_signature"
                        | "caller_descriptor"
                )
        }
        _ => false,
    };
    for order in shape.order.as_ref()? {
        let expr = match &order.expr {
            Expr::Variable(alias) => {
                &items
                    .get(names.iter().position(|name| name == alias)?)?
                    .expr
            }
            expr => expr,
        };
        if !ordered_scalar(expr) {
            return None;
        }
    }
    let literal = |e: &Expr| match e {
        Expr::Literal(Literal::Int(n)) => usize::try_from(*n).ok(),
        _ => None,
    };
    let limit = literal(shape.limit.as_ref()?)?;
    let skip = match &shape.skip {
        Some(e) => literal(e)?,
        None => 0,
    };
    skip.checked_add(limit)
        .filter(|n| *n <= MAX_BOUNDED_ORDER_ROWS)
}

/// Reuse a projected property as the sort key in the heap and final sort. Admission
/// proves scalar CallSite keys and unique visible columns; other shapes keep their
/// original pre-projection stashes. Match expressions, not rendered column names.
fn prepare_bounded_order(
    shape: &mut FusedShape,
    aggregated: bool,
    patterns: &[Pattern],
    seeds: &[Row],
) -> Option<usize> {
    let capacity = bounded_order_capacity(shape, aggregated, patterns, seeds)?;
    let items = shape.items.as_ref()?;
    for key in shape.order.as_mut()? {
        if !matches!(&key.expr, Expr::Property { expr, .. } if matches!(expr.as_ref(), Expr::Variable(_)))
        {
            continue;
        }
        let mut matching = items.iter().filter(|item| item.expr == key.expr);
        if let Some(item) = matching.next() {
            if matching.next().is_none() {
                key.expr = Expr::Variable(
                    item.alias
                        .clone()
                        .unwrap_or_else(|| to_cypher_string(&item.expr)),
                );
            }
        }
    }
    Some(capacity)
}

struct OrderedCandidate {
    keys: Vec<Value>,
    row: Row,
    encounter: usize,
}

/// Max-heap: the worst retained row is first; later ties lose to earlier rows.
/// Only called after non-DISTINCT explicit projection. Every non-alias sort key
/// is already in ORDER_STASH, and the remaining expressions are bare variables,
/// so extracting keys cannot introduce or suppress expression evaluation errors.
struct BoundedOrderedRows {
    capacity: usize,
    order: Vec<(String, Option<String>, bool)>,
    heap: Vec<OrderedCandidate>,
    encounter: usize,
}

impl BoundedOrderedRows {
    fn new(capacity: usize, items: &[OrderItem]) -> Self {
        Self {
            capacity,
            order: items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let alias = match &item.expr {
                        Expr::Variable(v) => Some(v.clone()),
                        _ => None,
                    };
                    (format!("{ORDER_STASH_PREFIX}{i}"), alias, item.descending)
                })
                .collect(),
            heap: Vec::new(),
            encounter: 0,
        }
    }

    fn compare(&self, a: &OrderedCandidate, b: &OrderedCandidate) -> Ordering {
        for (i, (_, _, descending)) in self.order.iter().enumerate() {
            let cmp = compare_order_values(&a.keys[i], &b.keys[i]);
            let cmp = if *descending { cmp.reverse() } else { cmp };
            if cmp != Ordering::Equal {
                return cmp;
            }
        }
        a.encounter.cmp(&b.encounter)
    }

    fn key<'a>(&self, row: &'a Row, index: usize) -> &'a Value {
        let (stash, alias, _) = &self.order[index];
        row.get(stash)
            .or_else(|| alias.as_ref().and_then(|name| row.get(name)))
            .unwrap_or(&Value::Null)
    }

    fn compare_borrowed(&self, row: &Row, encounter: usize, b: &OrderedCandidate) -> Ordering {
        for (i, (_, _, descending)) in self.order.iter().enumerate() {
            let cmp = compare_order_values(self.key(row, i), &b.keys[i]);
            let cmp = if *descending { cmp.reverse() } else { cmp };
            if cmp != Ordering::Equal {
                return cmp;
            }
        }
        encounter.cmp(&b.encounter)
    }

    fn push(&mut self, row: Row) {
        let encounter = self.encounter;
        self.encounter += 1;
        if self.capacity == 0 {
            return;
        }
        // Projection and its errors have already happened. A full-heap loser
        // needs neither an owned key vector nor cloned key values.
        if self.heap.len() == self.capacity
            && self.compare_borrowed(&row, encounter, &self.heap[0]) != Ordering::Less
        {
            return;
        }
        let keys = (0..self.order.len())
            .map(|i| self.key(&row, i).clone())
            .collect();
        let candidate = OrderedCandidate {
            keys,
            row,
            encounter,
        };
        if self.heap.len() < self.capacity {
            self.heap.push(candidate);
            let mut at = self.heap.len() - 1;
            while at > 0 {
                let parent = (at - 1) / 2;
                if self.compare(&self.heap[at], &self.heap[parent]) != Ordering::Greater {
                    break;
                }
                self.heap.swap(at, parent);
                at = parent;
            }
        } else {
            self.heap[0] = candidate;
            let mut at = 0;
            loop {
                let left = 2 * at + 1;
                if left >= self.heap.len() {
                    break;
                }
                let right = left + 1;
                let child = if right < self.heap.len()
                    && self.compare(&self.heap[right], &self.heap[left]) == Ordering::Greater
                {
                    right
                } else {
                    left
                };
                if self.compare(&self.heap[child], &self.heap[at]) != Ordering::Greater {
                    break;
                }
                self.heap.swap(at, child);
                at = child;
            }
        }
    }

    fn into_encounter_order(mut self) -> Vec<Row> {
        // finish_fused's existing stable sort, count handling and stash removal
        // remain authoritative, including the HTTP probe's injected extra row.
        self.heap.sort_unstable_by_key(|entry| entry.encounter);
        self.heap.into_iter().map(|entry| entry.row).collect()
    }
}

fn finish_fused(
    ev: &Evaluator,
    columns: Vec<String>,
    mut rows: Vec<Row>,
    shape: &FusedShape,
) -> CypherResult<QueryResult> {
    if let Some(order) = &shape.order {
        rows = order_rows(ev, rows, order)?;
    }
    if let Some(e) = &shape.skip {
        let n = eval_count(ev, e, rows.first())?;
        if n < 0 {
            return Err(CypherError::Other(format!(
                "Requested element count {n} is less than zero."
            )));
        }
        rows = rows.into_iter().skip(n as usize).collect();
    }
    if let Some(e) = &shape.limit {
        let n = eval_count(ev, e, rows.first())?;
        if n < 0 {
            return Err(CypherError::Other(format!(
                "Requested element count {n} is less than zero."
            )));
        }
        rows.truncate(n as usize);
    }
    let mut columns = columns;
    if columns.is_empty() {
        if let Some(first) = rows.first() {
            columns = first
                .keys()
                .filter(|k| !is_internal_key(k))
                .cloned()
                .collect();
        }
    }
    for r in &mut rows {
        r.retain(|k, _| {
            !k.starts_with(ORDER_STASH_PREFIX) && !k.starts_with(AGG_PLACEHOLDER_PREFIX)
        });
    }
    Ok(QueryResult {
        columns,
        rows,
        compact: None,
        more: false,
    })
}

/// Shape: MATCH [WHERE] RETURN [ORDER BY] [SKIP] [LIMIT] <end>
pub struct FusedShape {
    pub where_clause: Option<Expr>,
    pub items: Option<Vec<ReturnItem>>,
    pub distinct: bool,
    pub order: Option<Vec<OrderItem>>,
    pub skip: Option<Expr>,
    pub limit: Option<Expr>,
}

impl FusedShape {
    fn detect(clauses: &[Clause]) -> Option<FusedShape> {
        let mut i = 1;
        let mut where_clause = None;
        if let Some(Clause::Where(e)) = clauses.get(i) {
            where_clause = Some(e.clone());
            i += 1;
        }
        let (distinct, items) = match clauses.get(i) {
            Some(Clause::Return { distinct, items }) => (*distinct, items.clone()),
            _ => return None,
        };
        i += 1;
        let mut order = None;
        if let Some(Clause::OrderBy(o)) = clauses.get(i) {
            order = Some(o.clone());
            i += 1;
        }
        let mut skip = None;
        if let Some(Clause::Skip(e)) = clauses.get(i) {
            skip = Some(e.clone());
            i += 1;
        }
        let mut limit = None;
        if let Some(Clause::Limit(e)) = clauses.get(i) {
            limit = Some(e.clone());
            i += 1;
        }
        if i != clauses.len() {
            return None;
        }
        // RETURN * in a fused shape depends on row keys; fine (handled by project_row).
        Some(FusedShape {
            where_clause,
            items,
            distinct,
            order,
            skip,
            limit,
        })
    }

    /// Shape: MATCH [WHERE] WITH <items> [WHERE], with anything at all after it.
    ///
    /// The WITH's own WHERE and the clauses that follow are the loop's, so the shape
    /// carries no SKIP or LIMIT, and only the ORDER BY that directly follows the WITH
    /// -- the one `project` stashes sort values for. Returns the shape, the WITH's
    /// WHERE, and the number of clauses the shape spans.
    fn detect_with(clauses: &[Clause]) -> Option<(FusedShape, Option<&Expr>, usize)> {
        let mut i = 1;
        let mut where_clause = None;
        if let Some(Clause::Where(e)) = clauses.get(i) {
            where_clause = Some(e.clone());
            i += 1;
        }
        let (distinct, items, with_where) = match clauses.get(i) {
            Some(Clause::With {
                distinct,
                items,
                where_clause,
            }) => (*distinct, items.clone(), where_clause.as_ref()),
            _ => return None,
        };
        // A fused projection releases its input row. Predicates needing a dropped
        // binding must use the ordinary projection/filter boundary instead.
        if let (Some(predicate), Some(items)) = (with_where, items.as_deref()) {
            let names = item_names(items).into_iter().collect();
            if !crate::validation::references_only(predicate, &names) {
                return None;
            }
        }
        i += 1;
        let order = next_order_by(&clauses[i..]).map(|o| o.to_vec());
        Some((
            FusedShape {
                where_clause,
                items,
                distinct,
                order,
                skip: None,
                limit: None,
            },
            with_where,
            i,
        ))
    }
}

// ---------------------------------------------------------------------------
// LIMIT injection and early limit
// ---------------------------------------------------------------------------

/// Whether `expr` is computed without a row: literals and parameters combined by arithmetic.
fn reads_no_row(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_) | Expr::Parameter(_) => true,
        Expr::Binary { left, right, .. } => reads_no_row(left) && reads_no_row(right),
        Expr::Unary { expr, .. } => reads_no_row(expr),
        _ => false,
    }
}

/// The most rows of one deduplicating UNION branch read to establish a page's distinct
/// prefix: eight windows, and never fewer than this floor, so a small page over a
/// branch that repeats its rows still completes. Past it the query fails; it never
/// answers a page that lacks rows.
const MIN_UNION_BRANCH_ROW_CAP: usize = 50_000;

fn union_branch_row_cap(window: usize) -> usize {
    window.saturating_mul(8).max(MIN_UNION_BRANCH_ROW_CAP)
}

/// The distinct visible rows of `rows`, as the UNION deduplication keys them.
fn distinct_keys(rows: &[Row]) -> std::collections::HashSet<Vec<Key>> {
    rows.iter().map(visible_key).collect()
}

/// Lowers a segment's LIMIT to `max`, or adds it; returns whether `max` is now the limit
/// that binds the segment's trailing LIMIT (the query's own literal limit was larger, or it
/// had none). A query limit equal to `max` binds itself: a row past it is no page.
/// Makes a branch of a deduplicating UNION remove its own duplicates as it is read, and says
/// whether it could. The union keeps the first occurrence of each row anyway, so a branch
/// that keeps the first occurrence of each of its rows (`FirstOccurrence`) contributes the
/// same rows in the same order; every row a window reads from it is then a distinct one, a
/// branch that fills a window of `n` rows has established `n` distinct rows, and the read
/// stops there however often the branch repeats a row.
///
/// Only a branch that ends in a plain RETURN and has no DISTINCT of its own:
/// - with its own SKIP or LIMIT, DISTINCT would apply before them and choose other rows, and
///   with ORDER BY it could name an expression DISTINCT does not allow;
/// - a DISTINCT the query wrote (on the RETURN or on a WITH) merges the graphs its duplicates
///   came from, and must keep doing so, so the first-occurrence reading may not be on while
///   it runs;
/// - an aggregating RETURN has one row per group already.
///
/// Such a branch is read by row count instead, and re-read with a larger window when its
/// rows repeat.
fn distinct_within_branch(seg: &mut [Clause], dialect: crate::CypherDialect) -> bool {
    let own_distinct = seg
        .iter()
        .any(|clause| matches!(clause, Clause::With { distinct: true, .. }));
    match seg.last_mut() {
        Some(Clause::Return {
            distinct: distinct @ false,
            items,
        }) if !own_distinct
            && !items
                .iter()
                .flatten()
                .any(|item| aggregation_in_mode(&item.expr, dialect)) =>
        {
            *distinct = true;
            true
        }
        _ => false,
    }
}

/// Turns the first-occurrence reading of DISTINCT on for one branch run, and off again when
/// the run ends, however it ends.
struct FirstOccurrence<'a>(Option<&'a Executor>);

impl Executor {
    fn reads_first_occurrence(&self) -> bool {
        self.first_occurrence_distinct
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl<'a> FirstOccurrence<'a> {
    fn set(executor: &'a Executor, on: bool) -> Self {
        if on {
            executor
                .first_occurrence_distinct
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Self(on.then_some(executor))
    }
}

impl Drop for FirstOccurrence<'_> {
    fn drop(&mut self) {
        if let Some(executor) = self.0 {
            executor
                .first_occurrence_distinct
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

fn inject_limit(seg: &mut Vec<Clause>, max: usize) -> bool {
    let lit = Clause::Limit(Expr::Literal(Literal::Int(max as i64)));
    // Earlier LIMIT clauses belong to WITH and determine which rows reach RETURN.
    if let Some(Clause::Limit(expr)) = seg.last_mut() {
        match expr {
            Expr::Literal(Literal::Int(n)) => {
                if *n > max as i64 {
                    *n = max as i64;
                    return true;
                }
                false
            }
            // A parameterised limit stays last and is never probed.
            _ => {
                seg.insert(seg.len() - 1, lit);
                false
            }
        }
    } else {
        seg.push(lit);
        true
    }
}

/// The probe behind `QueryResult::more`: raise a segment's trailing literal `LIMIT n` to
/// `n + 1` and return `n`. Every consumer of the limit (the early match bound, the
/// fast paths, the fused shape, the row pipeline) reads that literal, so one rewrite
/// reaches them all. A segment whose last clause is not a literal LIMIT is left alone
/// and returns `None`: with no limit nothing is cut, and a parameterised limit is not
/// probed.
fn probe_limit(seg: &mut [Clause]) -> Option<usize> {
    match seg.last_mut() {
        Some(Clause::Limit(Expr::Literal(Literal::Int(n)))) if *n >= 0 => {
            let keep = *n as usize;
            *n += 1;
            Some(keep)
        }
        _ => None,
    }
}

/// Keep `n` rows of a probed segment; true when the extra row had arrived.
fn trim_probe(r: &mut QueryResult, n: usize) -> bool {
    match &mut r.compact {
        Some(c) => {
            let extra = c.values.len() > n;
            c.values.truncate(n);
            c.graph_ids.truncate(n);
            extra
        }
        None => {
            let extra = r.rows.len() > n;
            r.rows.truncate(n);
            extra
        }
    }
}

/// A function item lets ordinary scans specialize the row consumer without a predicate.
fn keep_projected(_: &Row) -> CypherResult<bool> {
    Ok(true)
}

/// Shape/schema admission alone cannot prove a CallSite getter total: a later
/// source may contain a malformed record or out-of-range scalar string ID. Keep
/// the same all-source certificate as WITH streaming before allowing early stop,
/// including LIMIT 0. A failed proof restores the original eager WITH boundary.
fn validated_projected_filter_limit(
    ex: &Executor,
    clauses: &[Clause],
    seeds: &[Row],
) -> CypherResult<Option<usize>> {
    let Some(limit) = projected_filter_limit(clauses, seeds) else {
        return Ok(None);
    };
    let Clause::Match { patterns, .. } = &clauses[0] else {
        unreachable!()
    };
    if matches!(resolve_node_class(&patterns[0].nodes[0].labels),
        NodeClass::Tags(tags) if tags.as_slice() == [TAG_CALL_SITE_NODE])
    {
        for source in &ex.sources {
            if !source
                .graph
                .call_site_scalar_records_valid(|| ex.cancel.check())?
            {
                return Ok(None);
            }
        }
    } else {
        let Clause::With {
            items: Some(items), ..
        } = &clauses[1]
        else {
            unreachable!()
        };
        // Other domains have no complete record/string certificate. Their raw
        // getters can still fail on a later SID, so retain eager evaluation.
        // The id getter only checks the bounded node-offset slot, without decoding
        // a record or string; literals likewise need no property validation.
        if items
            .iter()
            .any(|item| matches!(&item.expr, Expr::Property { key, .. } if key != "id"))
        {
            return Ok(None);
        }
    }
    Ok(Some(limit))
}

/// A narrow, total scalar WITH/filter pipeline can count accepted rows while
/// matching. Keep all other shapes on the existing path: early termination must
/// not hide later expression errors, reorder volatile calls, truncate aggregate
/// inputs, or lose DISTINCT provenance. This recognizes AST/schema properties,
/// not a query's spelling or a particular workload.
fn projected_filter_limit(clauses: &[Clause], seeds: &[Row]) -> Option<usize> {
    if super::optimizations_disabled() || !matches!(seeds, [seed] if seed.is_empty()) {
        return None;
    }
    let [Clause::Match {
        patterns,
        optional: false,
        where_clause: None,
    }, Clause::With {
        distinct: false,
        items: Some(items),
        where_clause: Some(predicate),
    }, Clause::Return {
        distinct: false,
        items: Some(returned),
    }, Clause::Limit(Expr::Literal(Literal::Int(limit)))] = clauses
    else {
        return None;
    };
    let [pattern] = patterns.as_slice() else {
        return None;
    };
    let [node] = pattern.nodes.as_slice() else {
        return None;
    };
    if !pattern.rels.is_empty()
        || pattern.path_variable.is_some()
        || !node.properties.is_empty()
        || node.labels.len() != 1
    {
        return None;
    }
    let NodeClass::Tags(tags) = resolve_node_class(&node.labels) else {
        return None;
    };
    let [tag] = tags.as_slice() else { return None };
    let variable = node.variable.as_ref()?;
    let total_projection = |item: &ReturnItem| match &item.expr {
        Expr::Literal(_) => true,
        Expr::Property { expr, key } => {
            matches!(expr.as_ref(), Expr::Variable(v) if v == variable)
                && total_scalar_property(*tag, key)
        }
        _ => false,
    };
    if items.is_empty() || returned.is_empty() || !items.iter().all(total_projection) {
        return None;
    }
    let names = item_names(items);
    let aliases: std::collections::HashSet<_> = names.iter().map(String::as_str).collect();
    if aliases.len() != names.len()
        || aliases
            .iter()
            .any(|name| *name == "*" || is_internal_key(name))
        || !total_projected_predicate(predicate, &aliases, 0)
        || !returned.iter().all(
            |item| matches!(&item.expr, Expr::Variable(name) if aliases.contains(name.as_str())),
        )
    {
        return None;
    }
    usize::try_from(*limit).ok()
}

/// Only properties with an infallible scalar-or-null read qualify. In particular,
/// generic_type/type_info can report a deferred schema error on a later graph.
fn total_scalar_property(tag: u8, key: &str) -> bool {
    use graphite_storage::node::*;
    key == "id"
        || graphite_storage::columns::raw_string_field(tag, key).is_some()
        || (tag == TAG_CALL_SITE_NODE && super::fastpath::raw_string_field(tag, key).is_some())
        || matches!(
            (tag, key),
            (TAG_CALL_SITE_NODE, "line" | "ordinal")
                | (TAG_FIELD_NODE, "static")
                | (TAG_PARAMETER_NODE, "index")
                | (TAG_RETURN_NODE, "actual_type")
                | (
                    TAG_INT_CONSTANT
                        | TAG_LONG_CONSTANT
                        | TAG_FLOAT_CONSTANT
                        | TAG_DOUBLE_CONSTANT
                        | TAG_BOOLEAN_CONSTANT
                        | TAG_NULL_CONSTANT,
                    "value"
                )
        )
}

fn total_projected_predicate(
    expr: &Expr,
    aliases: &std::collections::HashSet<&str>,
    depth: usize,
) -> bool {
    // Bound the extra planning walk; deeper predicates use ordinary evaluation.
    if depth >= 32 {
        return false;
    }
    let scalar = |e: &Expr| {
        matches!(e, Expr::Literal(_))
            || matches!(e, Expr::Variable(v) if aliases.contains(v.as_str()))
    };
    match expr {
        Expr::IsNull(e) | Expr::IsNotNull(e) => scalar(e),
        Expr::Comparison { left, right, .. }
        | Expr::StringOp {
            op: StrOp::StartsWith | StrOp::EndsWith | StrOp::Contains,
            left,
            right,
        } => scalar(left) && scalar(right),
        Expr::And(a, b) => {
            total_projected_predicate(a, aliases, depth + 1)
                && total_projected_predicate(b, aliases, depth + 1)
        }
        _ => false,
    }
}

fn compute_early_limit(clauses: &[Clause]) -> Option<usize> {
    // MATCH followed by RETURN (no aggregation/distinct) and a literal LIMIT.
    //
    // Any number of row-preserving WITH clauses may sit in between. A WITH that only
    // renames or projects emits exactly one row per input row, so a LIMIT after it bounds
    // the match just as tightly. One that filters, aggregates, de-duplicates, orders or
    // pages does not: fewer rows may come out than went in, and stopping the match at n
    // would return short. Those end the walk and the match stays unbounded.
    let mut i = 1;
    while let Some(Clause::With {
        distinct,
        items,
        where_clause,
    }) = clauses.get(i)
    {
        if *distinct || where_clause.is_some() {
            return None;
        }
        if let Some(items) = items {
            if items.iter().any(|it| contains_aggregation(&it.expr)) {
                return None;
            }
        }
        i += 1;
        // ORDER BY / SKIP / LIMIT attached to this WITH break the one-to-one mapping.
        if matches!(
            clauses.get(i),
            Some(Clause::OrderBy(_)) | Some(Clause::Skip(_)) | Some(Clause::Limit(_))
        ) {
            return None;
        }
    }
    match clauses.get(i) {
        Some(Clause::Return {
            distinct: false,
            items,
        }) => {
            if let Some(items) = items {
                if items.iter().any(|it| contains_aggregation(&it.expr)) {
                    return None;
                }
            }
        }
        _ => return None,
    }
    i += 1;
    match clauses.get(i) {
        Some(Clause::Limit(Expr::Literal(Literal::Int(n)))) if i + 1 == clauses.len() => {
            if *n < 0 {
                None
            } else {
                Some(*n as usize)
            }
        }
        _ => None,
    }
}

fn next_order_by(rest: &[Clause]) -> Option<&[OrderItem]> {
    match rest.first() {
        Some(Clause::OrderBy(items)) => Some(items.as_slice()),
        _ => None,
    }
}

fn eval_count(ev: &Evaluator, expr: &Expr, first: Option<&Row>) -> CypherResult<i64> {
    let empty = Row::new();
    let v = ev.eval(expr, first.unwrap_or(&empty))?;
    if ev.context().dialect() == crate::CypherDialect::Graphite {
        return Ok(crate::semantics::to_int_for_skip_limit(&v));
    }
    match v {
        Value::Int(n) if n >= 0 => Ok(n),
        Value::Int(_) => Err(CypherError::execution(
            "SyntaxError",
            "NegativeIntegerArgument",
            "SKIP/LIMIT cannot be negative",
        )),
        _ => Err(CypherError::execution(
            "SyntaxError",
            "InvalidArgumentType",
            "SKIP/LIMIT requires an integer",
        )),
    }
}

// ---------------------------------------------------------------------------
// Projection & aggregation
// ---------------------------------------------------------------------------

fn visible_key(row: &Row) -> Vec<Key> {
    row.iter()
        .filter(|(k, _)| !is_internal_key(k))
        .map(|(_, v)| value_key(v))
        .collect()
}

/// Order-by expressions that are not bare projected columns get pre-evaluated on the pre-projection row.
fn stash_order_values(
    ev: &Evaluator,
    pre: &Row,
    out: &mut Row,
    order: Option<&[OrderItem]>,
    columns: &[String],
) -> CypherResult<()> {
    if let Some(order) = order {
        let mut scope: Option<Row> = None;
        for (i, item) in order.iter().enumerate() {
            let is_col = matches!(&item.expr, Expr::Variable(v) if columns.iter().any(|c| c == v));
            if !is_col {
                if ev.context().dialect() == crate::CypherDialect::Graphite {
                    out.insert(
                        format!("{ORDER_STASH_PREFIX}{i}"),
                        ev.eval(&item.expr, pre)?,
                    );
                    continue;
                }
                let scope = scope.get_or_insert_with(|| {
                    let mut scope = pre.clone();
                    for column in columns {
                        if let Some(value) = out.get(column) {
                            scope.insert(column.clone(), value.clone());
                        }
                    }
                    scope
                });
                let v = ev.eval(&item.expr, scope)?;
                out.insert(format!("{ORDER_STASH_PREFIX}{i}"), v);
            }
        }
    }
    Ok(())
}

/// The property keys of a RETURN list that reads nothing but `<variable>.<key>` items.
fn simple_property_keys(items: &[ReturnItem], variable: &str) -> Option<Vec<String>> {
    items
        .iter()
        .map(|it| match &it.expr {
            Expr::Property { expr, key } => match expr.as_ref() {
                Expr::Variable(v) if v == variable => Some(key.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Column names for a RETURN list, rendered once instead of once per row.
///
/// An unaliased item is named by its own source text, which means rendering the
/// expression back to Cypher. That is a string build and an allocation per column, and
/// it does not depend on the row -- doing it inside the row loop cost a `LIMIT 200`
/// query a thousand redundant renderings.
pub(super) fn item_names(items: &[ReturnItem]) -> Vec<String> {
    items.iter().map(|it| it.column_name()).collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn project_row(
    ev: &Evaluator,
    row: &Row,
    items: Option<&[ReturnItem]>,
    names: &[String],
    order: Option<&[OrderItem]>,
    distinct: bool,
    order_before_distinct: bool,
    columns: &mut Vec<String>,
) -> CypherResult<Row> {
    // Sized up front: a row holds every column plus its provenance, and an `IndexMap`
    // that starts empty reallocates its table and its entries twice on the way there.
    let mut out = Row::with_capacity(names.len().max(row.len()) + 1);
    match items {
        None => {
            for (k, v) in row.iter() {
                if !is_internal_key(k) {
                    out.insert(k.clone(), v.clone());
                }
            }
            if columns.is_empty() {
                *columns = out.keys().cloned().collect();
            }
        }
        Some(items) => {
            for (it, name) in items.iter().zip(names) {
                let v = ev.eval(&it.expr, row)?;
                out.insert(name.clone(), v);
            }
        }
    }
    if let Some(p) = row.get(INTERNAL_PROVENANCE_KEY) {
        out.insert(INTERNAL_PROVENANCE_KEY.to_string(), p.clone());
    }
    if let Some(wt) = row.get(INTERNAL_WEIGHT_KEY) {
        out.insert(INTERNAL_WEIGHT_KEY.to_string(), wt.clone());
    }
    if !distinct || order_before_distinct {
        stash_order_values(ev, row, &mut out, order, columns)?;
    } else if let (crate::CypherDialect::OpenCypherM23, Some(order), Some(items)) =
        (ev.context().dialect(), order, items)
    {
        // DISTINCT removes input bindings, but the same projected expression
        // still denotes its output value, even when ORDER BY uses its old spelling.
        for (i, key) in order.iter().enumerate() {
            if let Some((_, name)) = items
                .iter()
                .zip(names)
                .find(|(item, _)| item.expr == key.expr)
            {
                if let Some(value) = out.get(name).cloned() {
                    out.insert(format!("{ORDER_STASH_PREFIX}{i}"), value);
                }
            }
        }
    }
    Ok(out)
}

struct AggCall {
    name: String,
    distinct: bool,
    arg: Option<Expr>,
    percentile: Option<Expr>,
}

/// A collect used exclusively through literal, bounded positive slices needs only
/// that prefix. The ordinary path still evaluates every argument and merges every
/// graph's provenance; the direct scalar specialization may omit evaluations only
/// after every source certifies them total. Other consumers keep complete state.
fn collect_prefix_caps(shape: &FusedShape, rest: &[Clause]) -> Vec<Option<usize>> {
    if shape.distinct || shape.order.is_some() {
        return Vec::new();
    }
    let Some(items) = shape.items.as_deref() else {
        return Vec::new();
    };
    let Some(Clause::Return {
        distinct: false,
        items: Some(output),
    }) = rest.first()
    else {
        return Vec::new();
    };
    if !matches!(
        &rest[1..],
        [] | [Clause::Limit(Expr::Literal(Literal::Int(0..)))]
    ) {
        return Vec::new();
    }
    // Caps are indexed by aggregate call, not by output item. Nested aggregate
    // projections can expand to several calls; leave those on complete state.
    if items.iter().any(|item| {
        contains_aggregation(&item.expr)
            && !match &item.expr {
                Expr::CountStar => true,
                Expr::FunctionCall { name, .. } => is_aggregation_name(name),
                _ => false,
            }
    }) {
        return Vec::new();
    }
    let names = item_names(items);
    let unique: std::collections::HashSet<_> = names.iter().collect();
    if unique.len() != names.len() {
        return Vec::new();
    }
    let mut prefixes: std::collections::HashMap<&str, usize> = items
        .iter()
        .zip(&names)
        .filter_map(|(item, name)| match &item.expr {
            Expr::FunctionCall {
                name: function,
                distinct: false,
                args,
            } if function.eq_ignore_ascii_case("collect") && args.len() == 1 => {
                Some((name.as_str(), 0))
            }
            _ => None,
        })
        .collect();
    if prefixes.is_empty() {
        return Vec::new();
    }
    for item in output {
        match &item.expr {
            Expr::Literal(_) => {}
            Expr::Variable(name) if name != "*" && !prefixes.contains_key(name.as_str()) => {}
            Expr::Slice { expr, from, to } => {
                let Expr::Variable(name) = expr.as_ref() else {
                    return Vec::new();
                };
                let Some(cap) = prefixes.get_mut(name.as_str()) else {
                    return Vec::new();
                };
                let start = match from.as_deref() {
                    None => 0,
                    Some(Expr::Literal(Literal::Int(n))) if *n >= 0 => *n,
                    _ => return Vec::new(),
                };
                let Some(Expr::Literal(Literal::Int(end))) = to.as_deref() else {
                    return Vec::new();
                };
                if *end < 0 || start.max(*end) > 65_536 {
                    return Vec::new();
                }
                *cap = (*cap).max(start.max(*end) as usize);
            }
            _ => return Vec::new(),
        }
    }
    items
        .iter()
        .zip(&names)
        .filter(|(item, _)| contains_aggregation(&item.expr))
        .map(|(_, name)| prefixes.get(name.as_str()).copied())
        .collect()
}

fn aggregation_in_mode(expr: &Expr, dialect: crate::CypherDialect) -> bool {
    match dialect {
        crate::CypherDialect::Graphite => crate::eval::legacy_contains_aggregation(expr),
        crate::CypherDialect::OpenCypherM23 => contains_aggregation(expr),
    }
}

struct AggPlan {
    dialect: crate::CypherDialect,
    /// Rewritten items with aggregation calls replaced by placeholders.
    rewritten: Vec<Expr>,
    aggs: Vec<AggCall>,
    group_exprs: Vec<Expr>,
    prefix_caps: Vec<Option<usize>>,
    rewritten_order: Option<Vec<OrderItem>>,
}

impl AggPlan {
    fn states(&self) -> GroupStates {
        if let [agg] = self.aggs.as_slice() {
            if agg.arg.is_none()
                && agg.percentile.is_none()
                && !agg.distinct
                && agg.name.eq_ignore_ascii_case("count")
            {
                return GroupStates::CountStar(aggregate_state::DeferredCount::default());
            }
        }
        GroupStates::General(self.general_states())
    }

    fn general_states(&self) -> Vec<AggregateState> {
        self.aggs
            .iter()
            .enumerate()
            .map(|(i, agg)| {
                AggregateState::with_dialect(
                    agg,
                    self.prefix_caps.get(i).copied().flatten(),
                    self.dialect,
                )
            })
            .collect()
    }

    fn new(
        items: &[ReturnItem],
        order: Option<&[OrderItem]>,
        dialect: crate::CypherDialect,
    ) -> CypherResult<AggPlan> {
        let mut aggs = Vec::new();
        let mut rewritten = Vec::new();
        let mut group_exprs = Vec::new();
        for it in items {
            if aggregation_in_mode(&it.expr, dialect) {
                if dialect == crate::CypherDialect::Graphite {
                    if let Some(name) = legacy_nested_aggregation_name(&it.expr) {
                        return Err(CypherError::Aggregation(name));
                    }
                }
                rewritten.push(rewrite_aggs(&it.expr, &mut aggs));
            } else {
                rewritten.push(it.expr.clone());
                group_exprs.push(it.expr.clone());
            }
        }
        let rewritten_order = order.map(|order| {
            order
                .iter()
                .map(|item| OrderItem {
                    expr: if dialect == crate::CypherDialect::OpenCypherM23 {
                        rewrite_aggs(&item.expr, &mut aggs)
                    } else {
                        item.expr.clone()
                    },
                    descending: item.descending,
                })
                .collect()
        });
        Ok(AggPlan {
            dialect,
            rewritten,
            aggs,
            group_exprs,
            prefix_caps: Vec::new(),
            rewritten_order,
        })
    }
}

fn legacy_nested_aggregation_name(e: &Expr) -> Option<String> {
    match e {
        // At the root an aggregate is a projection, not an error.
        Expr::CountStar => None,
        Expr::FunctionCall { name, .. } if is_aggregation_name(name) => None,
        other => legacy_first_aggregation_name(other),
    }
}

fn legacy_first_aggregation_name(e: &Expr) -> Option<String> {
    match e {
        Expr::CountStar => Some("count".to_string()),
        Expr::FunctionCall { name, args, .. } => {
            if is_aggregation_name(name) {
                Some(name.to_ascii_lowercase())
            } else {
                args.iter().find_map(legacy_first_aggregation_name)
            }
        }
        Expr::Property { expr, .. } => legacy_first_aggregation_name(expr),
        Expr::Binary { left, right, .. } => {
            legacy_first_aggregation_name(left).or_else(|| legacy_first_aggregation_name(right))
        }
        Expr::Unary { expr, .. } => legacy_first_aggregation_name(expr),
        Expr::Comparison { left, right, .. } => {
            legacy_first_aggregation_name(left).or_else(|| legacy_first_aggregation_name(right))
        }
        Expr::StringOp { left, right, .. } => {
            legacy_first_aggregation_name(left).or_else(|| legacy_first_aggregation_name(right))
        }
        _ => None,
    }
}

fn rewrite_aggs(e: &Expr, aggs: &mut Vec<AggCall>) -> Expr {
    match e {
        Expr::CountStar => {
            aggs.push(AggCall {
                name: "count".into(),
                distinct: false,
                arg: None,
                percentile: None,
            });
            Expr::Variable(format!("{AGG_PLACEHOLDER_PREFIX}{}", aggs.len() - 1))
        }
        Expr::FunctionCall {
            name,
            distinct,
            args,
        } if is_aggregation_name(name) => {
            let mut arg = args.first().cloned();
            let mut d = *distinct;
            if let Some(Expr::Distinct(inner)) = &arg {
                arg = Some((**inner).clone());
                d = true;
            }
            aggs.push(AggCall {
                name: name.clone(),
                distinct: d,
                arg,
                percentile: if name.eq_ignore_ascii_case("percentilecont")
                    || name.eq_ignore_ascii_case("percentiledisc")
                {
                    args.get(1).cloned()
                } else {
                    None
                },
            });
            Expr::Variable(format!("{AGG_PLACEHOLDER_PREFIX}{}", aggs.len() - 1))
        }
        Expr::FunctionCall {
            name,
            distinct,
            args,
        } => Expr::FunctionCall {
            name: name.clone(),
            distinct: *distinct,
            args: args.iter().map(|a| rewrite_aggs(a, aggs)).collect(),
        },
        Expr::Property { expr, key } => Expr::Property {
            expr: Box::new(rewrite_aggs(expr, aggs)),
            key: key.clone(),
        },
        Expr::Binary { op, left, right } => Expr::Binary {
            op: *op,
            left: Box::new(rewrite_aggs(left, aggs)),
            right: Box::new(rewrite_aggs(right, aggs)),
        },
        Expr::Comparison { op, left, right } => Expr::Comparison {
            op: *op,
            left: Box::new(rewrite_aggs(left, aggs)),
            right: Box::new(rewrite_aggs(right, aggs)),
        },
        Expr::Distinct(inner) => Expr::Distinct(Box::new(rewrite_aggs(inner, aggs))),
        Expr::PredicateFunction {
            name,
            variable,
            list,
            predicate,
        } => Expr::PredicateFunction {
            name: name.clone(),
            variable: variable.clone(),
            list: Box::new(rewrite_aggs(list, aggs)),
            predicate: predicate.as_ref().map(|p| Box::new(rewrite_aggs(p, aggs))),
        },
        Expr::Unary { negate, expr } => Expr::Unary {
            negate: *negate,
            expr: Box::new(rewrite_aggs(expr, aggs)),
        },
        Expr::StringOp { op, left, right } => Expr::StringOp {
            op: *op,
            left: Box::new(rewrite_aggs(left, aggs)),
            right: Box::new(rewrite_aggs(right, aggs)),
        },
        Expr::In { left, right } => Expr::In {
            left: Box::new(rewrite_aggs(left, aggs)),
            right: Box::new(rewrite_aggs(right, aggs)),
        },
        Expr::IsNull(e) => Expr::IsNull(Box::new(rewrite_aggs(e, aggs))),
        Expr::IsNotNull(e) => Expr::IsNotNull(Box::new(rewrite_aggs(e, aggs))),
        Expr::Not(e) => Expr::Not(Box::new(rewrite_aggs(e, aggs))),
        Expr::And(a, b) => Expr::And(
            Box::new(rewrite_aggs(a, aggs)),
            Box::new(rewrite_aggs(b, aggs)),
        ),
        Expr::Or(a, b) => Expr::Or(
            Box::new(rewrite_aggs(a, aggs)),
            Box::new(rewrite_aggs(b, aggs)),
        ),
        Expr::Xor(a, b) => Expr::Xor(
            Box::new(rewrite_aggs(a, aggs)),
            Box::new(rewrite_aggs(b, aggs)),
        ),
        Expr::ListLiteral(items) => {
            Expr::ListLiteral(items.iter().map(|e| rewrite_aggs(e, aggs)).collect())
        }
        Expr::MapLiteral(items) => Expr::MapLiteral(
            items
                .iter()
                .map(|(k, e)| (k.clone(), rewrite_aggs(e, aggs)))
                .collect(),
        ),
        Expr::Case {
            test,
            whens,
            else_expr,
        } => Expr::Case {
            test: test.as_deref().map(|e| Box::new(rewrite_aggs(e, aggs))),
            whens: whens
                .iter()
                .map(|(a, b)| (rewrite_aggs(a, aggs), rewrite_aggs(b, aggs)))
                .collect(),
            else_expr: else_expr
                .as_deref()
                .map(|e| Box::new(rewrite_aggs(e, aggs))),
        },
        Expr::ListComprehension {
            variable,
            list,
            filter,
            map,
        } => Expr::ListComprehension {
            variable: variable.clone(),
            list: Box::new(rewrite_aggs(list, aggs)),
            filter: filter.as_deref().map(|e| Box::new(rewrite_aggs(e, aggs))),
            map: map.as_deref().map(|e| Box::new(rewrite_aggs(e, aggs))),
        },
        Expr::Subscript { expr, index } => Expr::Subscript {
            expr: Box::new(rewrite_aggs(expr, aggs)),
            index: Box::new(rewrite_aggs(index, aggs)),
        },
        Expr::Slice { expr, from, to } => Expr::Slice {
            expr: Box::new(rewrite_aggs(expr, aggs)),
            from: from.as_deref().map(|e| Box::new(rewrite_aggs(e, aggs))),
            to: to.as_deref().map(|e| Box::new(rewrite_aggs(e, aggs))),
        },
        other => other.clone(),
    }
}

/// The per-row input of an aggregate called on `*`.
///
/// `count(*)` only ever counts non-null inputs, so what the input *is* does not matter
/// -- and it was a copy of the whole row, kept alive per row until the group was
/// finalised. Over a million matching records that was gigabytes of maps built to be
/// counted and thrown away, and the reason `RETURN count(*)` over a broad predicate was
/// the one query shape that could take the server down. A constant counts the same.
/// Anything else called on `*` still sees the row, since it may look inside it.
fn star_input(agg: &AggCall, row: &Row) -> Value {
    if agg.name.eq_ignore_ascii_case("count") && !agg.distinct {
        return Value::Bool(true);
    }
    Value::map(
        row.iter()
            .filter(|(k, _)| !is_internal_key(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

// A lone count(*) needs no argument, distinct set or per-group vector.
// Keep the weighted total and its deferred overflow at the original boundary.
enum GroupStates {
    CountStar(aggregate_state::DeferredCount),
    General(Vec<AggregateState>),
}

impl GroupStates {
    fn push(&mut self, index: usize, value: Value, weight: i64) {
        match self {
            Self::CountStar(count) => {
                debug_assert_eq!(index, 0);
                debug_assert!(!value.is_null());
                count.add(weight);
            }
            Self::General(states) => states[index].push(value, weight),
        }
    }
}

struct GroupAcc {
    first_row: Row,
    group_values: Vec<Value>,
    agg_states: GroupStates,
}

/// An aggregate over inputs that each stand for `weights` rows: `count` sums the
/// weights of its non-null inputs, `sum` and `avg` weigh theirs, and `min` and `max`
/// read the values alone. Every other aggregate is refused a weighted input by the
/// partition planner, so reaching it here is a bug.
/// Above this magnitude a floating-point sum of integers can round, and the order
/// of the row-by-row fold would start to matter.
const EXACT_SUM_MAGNITUDE: i128 = 1 << 53;

/// The aggregates over weighted rows. `sum` and `avg` are only ever handed
/// bounded integer inputs (the planner declines anything else): the exact integer
/// total is taken, and it equals the row-by-row floating fold whatever that fold's
/// order as long as the magnitudes total below 2^53, which is checked here rather
/// than assumed.
fn aggregate_weighted(name: &str, values: &[Value], weights: &[i64]) -> CypherResult<Value> {
    let lower = name.to_ascii_lowercase();
    let live = || values.iter().zip(weights).filter(|(v, _)| !v.is_null());
    let exact_total = || -> CypherResult<i128> {
        let (mut total, mut magnitude) = (0i128, 0i128);
        for (v, w) in live() {
            let Value::Int(i) = v else {
                return Err(CypherError::Runtime(format!(
                    "Aggregation {name} over weighted rows needs integer inputs, found {v:?}"
                )));
            };
            total = total.checked_add(*i as i128 * *w as i128).ok_or_else(|| {
                CypherError::execution(
                    "ArithmeticError",
                    "IntegerOverflow",
                    "Integer sum exceeds signed 64-bit range",
                )
            })?;
            magnitude = magnitude
                .checked_add(i.unsigned_abs() as i128 * *w as i128)
                .ok_or_else(|| {
                    CypherError::execution(
                        "ArithmeticError",
                        "IntegerOverflow",
                        "Integer sum exceeds signed 64-bit range",
                    )
                })?;
        }
        if lower == "avg" && magnitude > EXACT_SUM_MAGNITUDE {
            return Err(CypherError::Runtime(format!(
                "Aggregation {name} over weighted rows exceeds the exact floating range"
            )));
        }
        Ok(total)
    };
    Ok(match lower.as_str() {
        "count" => Value::Int(live().map(|(_, w)| *w).sum()),
        "sum" => Value::Int(i64::try_from(exact_total()?).map_err(|_| {
            CypherError::execution(
                "ArithmeticError",
                "IntegerOverflow",
                "Integer sum exceeds signed 64-bit range",
            )
        })?),
        "avg" => {
            let n: i64 = live().map(|(_, w)| *w).sum();
            if n == 0 {
                Value::Null
            } else {
                Value::Float(exact_total()? as f64 / n as f64)
            }
        }
        "min" | "max" => aggregate(name, values)?,
        _ => {
            return Err(CypherError::Runtime(format!(
                "Aggregation {name} cannot be applied to weighted rows"
            )))
        }
    })
}

fn accumulate_group(
    ev: &Evaluator,
    plan: &AggPlan,
    groups: &mut IndexMap<Vec<Key>, GroupAcc>,
    row: Row,
) -> CypherResult<()> {
    accumulate_input(ev, plan, groups, row, std::convert::identity)
}

// Only a new group can retain the input. A reusable projection can lend
// its row for an existing group and copy it once when a group opens.
fn accumulate_input<R: std::borrow::Borrow<Row>>(
    ev: &Evaluator,
    plan: &AggPlan,
    groups: &mut IndexMap<Vec<Key>, GroupAcc>,
    input: R,
    own: impl FnOnce(R) -> Row,
) -> CypherResult<()> {
    let row = input.borrow();
    let mut keyv = Vec::with_capacity(plan.group_exprs.len());
    let mut vals = Vec::with_capacity(plan.group_exprs.len());
    for e in &plan.group_exprs {
        let v = ev.eval(e, row)?;
        keyv.push(value_key(&v));
        vals.push(v);
    }
    match groups.entry(keyv) {
        indexmap::map::Entry::Occupied(entry) => {
            let acc = entry.into_mut();
            push_group_aggregates(ev, plan, row, &mut acc.agg_states)?;
            merge_provenance(&mut acc.first_row, row);
        }
        // A group's first row is the row that opens it. Merging its provenance
        // into a copy of itself changes nothing while the list is in order, so
        // the row is kept as it is, not copied.
        indexmap::map::Entry::Vacant(entry) if provenance_in_order(row) => {
            let mut agg_states = plan.states();
            push_group_aggregates(ev, plan, row, &mut agg_states)?;
            entry.insert(GroupAcc {
                first_row: own(input),
                group_values: vals,
                agg_states,
            });
        }
        indexmap::map::Entry::Vacant(entry) => {
            let acc = entry.insert(GroupAcc {
                first_row: row.clone(),
                group_values: vals,
                agg_states: plan.states(),
            });
            push_group_aggregates(ev, plan, row, &mut acc.agg_states)?;
            merge_provenance(&mut acc.first_row, row);
        }
    }
    Ok(())
}

#[inline(never)]
fn push_group_aggregates(
    ev: &Evaluator,
    plan: &AggPlan,
    row: &Row,
    states: &mut GroupStates,
) -> CypherResult<()> {
    let weight = row_weight(row);
    let states = match states {
        GroupStates::CountStar(count) => {
            count.add(weight);
            return Ok(());
        }
        GroupStates::General(states) => states,
    };
    for (state, aggregate) in states.iter_mut().zip(&plan.aggs) {
        let input = match &aggregate.arg {
            Some(expr) => ev.eval(expr, row)?,
            None => star_input(aggregate, row),
        };
        state.push(input, weight);
    }
    Ok(())
}

/// Project completed (graph, node, count) groups in encounter order. Both
/// callers prove three distinct columns and a grouped RETURN. Only a new
/// group retains a copy of the row. Keep plain and traced keys separate.
fn project_node_counts(
    ex: &Executor,
    ev: &Evaluator,
    columns: Vec<String>,
    finished: Vec<(Value, crate::value::NodeRef, i64, Option<Value>)>,
    poll_input: bool,
    items: &[ReturnItem],
    order: Option<&[OrderItem]>,
) -> CypherResult<(Vec<String>, Vec<Row>)> {
    ex.cancel.check()?; // pipeline entry for RETURN
    let plan = AggPlan::new(items, order, ex.dialect)?;
    let mut groups = IndexMap::new();
    let mut plain = columns
        .into_iter()
        .map(|key| (key, Value::Null))
        .collect::<Row>();
    let mut traced = plain.clone();
    traced.insert(INTERNAL_PROVENANCE_KEY.into(), Value::Null);
    for (graph, node, count, ids) in finished {
        if poll_input {
            ev.context().check_cancelled()?;
        }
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
    Ok((
        item_names(items),
        finalize_groups(ev, &plan, items, groups)?,
    ))
}

fn finalize_groups(
    ev: &Evaluator,
    plan: &AggPlan,
    items: &[ReturnItem],
    groups: IndexMap<Vec<Key>, GroupAcc>,
) -> CypherResult<Vec<Row>> {
    let columns: Vec<String> = items.iter().map(|it| it.column_name()).collect();
    let output = GroupOutput::new(plan, items, &columns);
    let mut out = Vec::with_capacity(groups.len());
    if groups.is_empty() && plan.group_exprs.is_empty() {
        let acc = GroupAcc {
            first_row: Row::new(),
            group_values: vec![],
            agg_states: plan.states(),
        };
        out.push(output.row(ev, acc)?);
        return Ok(out);
    }
    for (_, acc) in groups {
        ev.context().check_cancelled()?;
        out.push(output.row(ev, acc)?);
    }
    Ok(out)
}

/// What every group of one aggregation has in common, worked out once: the output row's
/// keys, which items are nothing but one aggregate, and whether anything is evaluated
/// against the group's first row at all.
struct GroupOutput<'a> {
    plan: &'a AggPlan,
    columns: &'a [String],
    /// Per item: whether it holds an aggregate.
    aggregated: Vec<bool>,
    /// Per item: the aggregate it is, when it is that aggregate and nothing around it.
    direct: Vec<Option<usize>>,
    /// The name each aggregate's value has in the scope other expressions read.
    placeholders: Vec<String>,
    /// The ORDER BY keys, when one of them is not an output column and so has to be
    /// evaluated while the group's scope still exists.
    stash_order: Option<&'a [OrderItem]>,
    /// Whether any expression reads the scope (the first row and the aggregates' values).
    needs_scope: bool,
    /// The output row with every value null, without and with the provenance key.
    plain: Row,
    traced: Row,
    /// Per item: where its column is in the output row.
    slots: Vec<usize>,
    provenance_slot: usize,
}

impl<'a> GroupOutput<'a> {
    fn new(plan: &'a AggPlan, items: &[ReturnItem], columns: &'a [String]) -> Self {
        let aggregated: Vec<bool> = items
            .iter()
            .map(|it| aggregation_in_mode(&it.expr, plan.dialect))
            .collect();
        let placeholders: Vec<String> = (0..plan.aggs.len())
            .map(|ai| format!("{AGG_PLACEHOLDER_PREFIX}{ai}"))
            .collect();
        let direct: Vec<Option<usize>> = plan
            .rewritten
            .iter()
            .zip(&aggregated)
            .map(|(expr, &aggregated)| match expr {
                Expr::Variable(name) if aggregated => placeholders.iter().position(|p| p == name),
                _ => None,
            })
            .collect();
        let stash_order = plan.rewritten_order.as_deref().filter(|order| {
            order.iter().any(
                |item| !matches!(&item.expr, Expr::Variable(v) if columns.iter().any(|c| c == v)),
            )
        });
        let needs_scope = stash_order.is_some()
            || aggregated
                .iter()
                .zip(&direct)
                .any(|(&aggregated, direct)| aggregated && direct.is_none());
        // A column named twice is one key, as it is when the row is filled by insertion.
        let mut plain = Row::with_capacity(columns.len());
        let slots = columns
            .iter()
            .map(|column| plain.insert_full(column.clone(), Value::Null).0)
            .collect();
        let mut traced = plain.clone();
        let provenance_slot = traced
            .insert_full(INTERNAL_PROVENANCE_KEY.to_string(), Value::Null)
            .0;
        Self {
            plan,
            columns,
            aggregated,
            direct,
            placeholders,
            stash_order,
            needs_scope,
            plain,
            traced,
            slots,
            provenance_slot,
        }
    }

    /// One group's output row.
    fn row(&self, ev: &Evaluator, acc: GroupAcc) -> CypherResult<Row> {
        let plan = self.plan;
        let mut finished = Vec::with_capacity(plan.aggs.len());
        match acc.agg_states {
            GroupStates::CountStar(count) => finished.push(Value::Int(count.finish())),
            GroupStates::General(states) => {
                for (agg, state) in plan.aggs.iter().zip(states) {
                    let percentile = agg
                        .percentile
                        .as_ref()
                        .map(|expr| ev.eval(expr, &acc.first_row))
                        .transpose()?;
                    finished.push(state.finish(agg, percentile.as_ref())?);
                }
            }
        }
        // Only an expression around an aggregate, or an ORDER BY key that is not a
        // column, reads the first row: a group whose items are its keys and bare
        // aggregates copies nothing of it.
        let mut scope = Row::new();
        if self.needs_scope {
            scope = acc.first_row.clone();
            scope.extend(
                self.placeholders
                    .iter()
                    .cloned()
                    .zip(finished.iter().cloned()),
            );
        }
        let provenance =
            crate::semantics::short_get(&acc.first_row, INTERNAL_PROVENANCE_KEY).cloned();
        let mut row = match provenance {
            Some(_) => self.traced.clone(),
            None => self.plain.clone(),
        };
        let mut group_values = acc.group_values.into_iter();
        for (idx, &slot) in self.slots.iter().enumerate() {
            row[slot] = match (self.aggregated[idx], self.direct[idx]) {
                (true, Some(ai)) => finished[ai].clone(),
                (true, None) => ev.eval(&plan.rewritten[idx], &scope)?,
                (false, _) => group_values.next().unwrap_or(Value::Null),
            };
        }
        if let Some(provenance) = provenance {
            row[self.provenance_slot] = provenance;
        }
        if let Some(order) = self.stash_order {
            scope.extend(row.iter().map(|(key, value)| (key.clone(), value.clone())));
            stash_order_values(ev, &scope, &mut row, Some(order), self.columns)?;
        }
        Ok(row)
    }
}

/// An explicit single-variable projection can transfer rows already in output order.
/// The actual rendered column must match too, including quoted variable names.
fn is_identity_projection(items: &[ReturnItem], columns: &[String], rows: &[Row]) -> bool {
    let [item] = items else { return false };
    let Expr::Variable(name) = &item.expr else {
        return false;
    };
    if columns.len() != 1 || columns[0] != *name {
        return false;
    }
    rows.iter().all(|row| {
        row.keys()
            .map(String::as_str)
            .eq(std::iter::once(name.as_str())
                .chain(
                    row.contains_key(INTERNAL_PROVENANCE_KEY)
                        .then_some(INTERNAL_PROVENANCE_KEY),
                )
                .chain(
                    row.contains_key(INTERNAL_WEIGHT_KEY)
                        .then_some(INTERNAL_WEIGHT_KEY),
                ))
    })
}

/// Batch projection (`projectAndAggregate`).
fn project(
    ev: &Evaluator,
    rows: Vec<Row>,
    items: Option<&[ReturnItem]>,
    distinct: bool,
    order: Option<&[OrderItem]>,
) -> CypherResult<(Vec<String>, Vec<Row>)> {
    project_filtered(ev, rows, items, distinct, order, None)
}

fn project_filtered(
    ev: &Evaluator,
    rows: Vec<Row>,
    items: Option<&[ReturnItem]>,
    distinct: bool,
    order: Option<&[OrderItem]>,
    predicate: Option<&Expr>,
) -> CypherResult<(Vec<String>, Vec<Row>)> {
    let explicit_items = items.is_some();
    // RETURN * expansion.
    let expanded: Vec<ReturnItem>;
    let items: Option<&[ReturnItem]> = match items {
        None => {
            expanded = rows
                .first()
                .map(|r| {
                    r.keys()
                        .filter(|k| !is_internal_key(k))
                        .map(|k| ReturnItem {
                            source_text: None,
                            expr: Expr::Variable(k.clone()),
                            alias: None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            if expanded.is_empty() {
                return Ok((vec![], vec![]));
            }
            Some(&expanded)
        }
        Some(i) => Some(i),
    };
    let items = items.unwrap();
    let columns: Vec<String> = items.iter().map(|it| it.column_name()).collect();
    if explicit_items
        && !distinct
        && order.is_none()
        && predicate.is_none()
        && is_identity_projection(items, &columns, &rows)
    {
        return Ok((columns, rows));
    }
    let aggregated = items
        .iter()
        .any(|it| aggregation_in_mode(&it.expr, ev.context().dialect()));
    let mut out: Vec<Row>;
    if aggregated {
        let plan = AggPlan::new(items, order, ev.context().dialect())?;
        let mut groups: IndexMap<Vec<Key>, GroupAcc> = IndexMap::new();
        for row in rows {
            // Ungrouped count(*) evaluates no expression that could poll for us.
            ev.context().check_cancelled()?;
            accumulate_group(ev, &plan, &mut groups, row)?;
        }
        out = finalize_groups(ev, &plan, items, groups)?;
    } else {
        out = Vec::with_capacity(rows.len());
        let names = item_names(items);
        let mut cols = columns.clone();
        // Release each input row after its projection and order keys are owned by out.
        for row in rows {
            let projected = project_row(
                ev,
                &row,
                Some(items),
                &names,
                order,
                distinct,
                false,
                &mut cols,
            )?;
            if let Some(predicate) = predicate {
                let mut scope = row;
                scope.extend(columns.iter().filter_map(|name| {
                    crate::semantics::short_get(&projected, name)
                        .map(|value| (name.clone(), value.clone()))
                }));
                if ev.eval(predicate, &scope)?.as_bool() != Some(true) {
                    continue;
                }
            }
            out.push(projected);
        }
    }
    if aggregated {
        if let Some(predicate) = predicate {
            let mut filtered = Vec::with_capacity(out.len());
            for row in out {
                if ev.eval(predicate, &row)?.as_bool() == Some(true) {
                    filtered.push(row);
                }
            }
            out = filtered;
        }
    }
    if distinct {
        let mut seen: IndexMap<Vec<Key>, usize> = IndexMap::new();
        let mut dedup: Vec<Row> = Vec::new();
        for r in out {
            let k = visible_key(&r);
            match seen.get(&k) {
                // A later duplicate adds the graph it came from, except to a branch the
                // union deduplicates by first occurrence.
                Some(_) if ev.context().first_occurrence_distinct() => {}
                Some(&idx) => merge_provenance(&mut dedup[idx], &r),
                None => {
                    seen.insert(k, dedup.len());
                    let mut r = r;
                    // A distinct row stands for itself, whatever it was weighted before.
                    r.shift_remove(INTERNAL_WEIGHT_KEY);
                    dedup.push(r);
                }
            }
        }
        out = dedup;
    }
    Ok((columns, out))
}

fn order_rows(ev: &Evaluator, rows: Vec<Row>, items: &[OrderItem]) -> CypherResult<Vec<Row>> {
    // Precompute sort keys.
    let mut keyed: Vec<(Vec<Value>, Row)> = Vec::with_capacity(rows.len());
    let stashes: Vec<String> = (0..items.len())
        .map(|i| format!("{ORDER_STASH_PREFIX}{i}"))
        .collect();
    for r in rows {
        let mut keys = Vec::with_capacity(items.len());
        for (it, stash) in items.iter().zip(&stashes) {
            let v = match crate::semantics::short_get(&r, stash) {
                Some(v) => v.clone(),
                None => ev.eval(&it.expr, &r)?,
            };
            keys.push(v);
        }
        keyed.push((keys, r));
    }
    keyed.sort_by(|a, b| {
        for (i, it) in items.iter().enumerate() {
            let c = compare_order_values(&a.0[i], &b.0[i]);
            let c = if it.descending { c.reverse() } else { c };
            if c != Ordering::Equal {
                return c;
            }
        }
        Ordering::Equal
    });
    Ok(keyed.into_iter().map(|(_, r)| r).collect())
}

/// The projected column a provenance second pass can filter on: the first item that is
/// a plain `<variable>.<property>`, with its output column name.
///
/// Anything else — a function, a literal, an expression — cannot be turned back into a
/// predicate over the graph, and those queries complete provenance by scanning instead.
fn provenance_property(items: Option<&[ReturnItem]>) -> Option<(String, String, String)> {
    for it in items? {
        if let Expr::Property { expr, key } = &it.expr {
            if let Expr::Variable(v) = expr.as_ref() {
                let column = it
                    .alias
                    .clone()
                    .unwrap_or_else(|| to_cypher_string(&it.expr));
                return Some((column, key.clone(), v.clone()));
            }
        }
    }
    None
}

/// `<variable>.<property> = v1 OR ... = vn` over the distinct values already selected.
///
/// `None` when a selected row has no string there: the filter would then exclude rows
/// whose provenance still needs completing, and a wrong answer is not worth the speed.
fn selected_value_filter(
    out: &[Row],
    column: &str,
    property: &str,
    variable: &str,
) -> Option<Expr> {
    let mut values: Vec<String> = Vec::with_capacity(out.len());
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for row in out {
        match row.get(column) {
            Some(Value::Str(s)) => {
                if seen.insert(s.as_ref()) {
                    values.push(s.to_string());
                }
            }
            _ => return None,
        }
    }
    let property_expr = Expr::Property {
        expr: Box::new(Expr::Variable(variable.to_string())),
        key: property.to_string(),
    };
    let mut iter = values.into_iter().map(|v| Expr::Comparison {
        op: crate::ast::CmpOp::Eq,
        left: Box::new(property_expr.clone()),
        right: Box::new(Expr::Literal(Literal::Str(v))),
    });
    let first = iter.next()?;
    Some(iter.fold(first, |acc, e| Expr::Or(Box::new(acc), Box::new(e))))
}

#[cfg(test)]
mod bounded_order_tests {
    use super::super::Source;
    use super::*;
    use crate::parser::parse;
    use crate::value::{MethodRef, NodeRef};

    fn query_shape(query: &str) -> (Vec<Pattern>, FusedShape) {
        let clauses = parse(query).unwrap();
        let Clause::Match { patterns, .. } = &clauses[0] else {
            panic!("MATCH required")
        };
        (patterns.clone(), FusedShape::detect(&clauses).unwrap())
    }

    fn capacity(query: &str) -> Option<usize> {
        let (patterns, shape) = query_shape(query);
        let aggregated = shape
            .items
            .as_ref()
            .is_some_and(|items| items.iter().any(|item| contains_aggregation(&item.expr)));
        bounded_order_capacity(&shape, aggregated, &patterns, &[Row::new()])
    }

    #[test]
    fn bounded_order_reuses_only_unambiguous_projected_property_keys() {
        for (property, descending) in [("caller_class", false), ("callee_name", true)] {
            let dir = if descending { " DESC" } else { "" };
            let (patterns, mut shape) = query_shape(&format!(
                "MATCH (n:CallSite) RETURN n.{property} ORDER BY n.{property}{dir} LIMIT 200"
            ));
            assert_eq!(
                prepare_bounded_order(&mut shape, false, &patterns, &[Row::new()]),
                Some(200)
            );
            assert_eq!(
                shape.order.unwrap(),
                vec![OrderItem {
                    expr: Expr::Variable(format!("n.{property}")),
                    descending
                }]
            );
        }
        let (patterns, mut shape) = query_shape("MATCH (n:CallSite) RETURN n.callee_name AS `a.b` ORDER BY n.callee_name DESC, n.line LIMIT 3");
        let original = shape.order.clone().unwrap();
        assert_eq!(
            prepare_bounded_order(&mut shape, false, &patterns, &[Row::new()]),
            Some(3)
        );
        let order = shape.order.unwrap();
        assert_eq!(
            order[0],
            OrderItem {
                expr: Expr::Variable("a.b".into()),
                descending: true
            }
        );
        assert_eq!(order[1], original[1]);
        for (projection, order, capacity) in [
            ("n.id AS a, n.id AS b", "n.id", Some(3)),
            (
                "n.callee_name AS `n.caller_class`",
                "n.caller_class",
                Some(3),
            ),
            ("n.caller_class AS a, n.id AS a", "n.caller_class", None),
            ("rand() AS random", "rand()", None),
            ("n.id + 1 AS x", "n.id + 1", None),
        ] {
            let (patterns, mut shape) = query_shape(&format!(
                "MATCH (n:CallSite) RETURN {projection} ORDER BY {order} LIMIT 3"
            ));
            let before = shape.order.clone();
            assert_eq!(
                prepare_bounded_order(&mut shape, false, &patterns, &[Row::new()]),
                capacity
            );
            assert_eq!(shape.order, before);
        }
        let (patterns, mut shape) =
            query_shape("MATCH (n:CallSite) RETURN n.id AS id ORDER BY n.id LIMIT 3");
        shape.items.as_mut().unwrap()[0].alias = Some(INTERNAL_PROVENANCE_KEY.into());
        let before = shape.order.clone();
        assert_eq!(
            prepare_bounded_order(&mut shape, false, &patterns, &[Row::new()]),
            None
        );
        assert_eq!(shape.order, before);
    }

    #[test]
    fn projected_property_keeps_nulls_and_ties_in_encounter_order() {
        let ex = Executor::new(vec![], false);
        let ev = Evaluator::new(&ex, &ex.params);
        for (dir, ids) in [("", [1, 3, 0]), (" DESC", [0, 2, 1])] {
            let (patterns, mut shape) = query_shape(&format!("MATCH (n:CallSite) RETURN n.callee_name AS name, n.id AS id ORDER BY n.callee_name{dir} LIMIT 3"));
            let full_order = shape.order.clone().unwrap();
            let capacity =
                prepare_bounded_order(&mut shape, false, &patterns, &[Row::new()]).unwrap();
            let order = shape.order.as_deref().unwrap();
            let items = shape.items.as_deref().unwrap();
            let names = item_names(items);
            let mut top = BoundedOrderedRows::new(capacity, order);
            let mut full = Vec::new();
            for (id, name) in [Value::Null, Value::str("a"), Value::Null, Value::str("a")]
                .into_iter()
                .enumerate()
            {
                let node = [
                    ("callee_name".to_string(), name),
                    ("id".to_string(), Value::Int(id as i64)),
                ]
                .into_iter()
                .collect();
                let row = [("n".to_string(), Value::map(node))].into_iter().collect();
                let project = |order: &[OrderItem]| {
                    project_row(
                        &ev,
                        &row,
                        Some(items),
                        &names,
                        Some(order),
                        false,
                        false,
                        &mut names.clone(),
                    )
                    .unwrap()
                };
                let projected = project(order);
                assert!(!projected.keys().any(|k| k.starts_with(ORDER_STASH_PREFIX)));
                top.push(projected);
                full.push(project(&full_order));
            }
            let ids_from = |rows: &[Row]| -> Vec<i64> {
                rows.iter()
                    .take(capacity)
                    .map(|row| match row["id"] {
                        Value::Int(id) => id,
                        _ => panic!("integer id expected"),
                    })
                    .collect()
            };
            let actual = order_rows(&ev, top.into_encounter_order(), order).unwrap();
            let expected = order_rows(&ev, full, &full_order).unwrap();
            assert_eq!(ids_from(&actual), ids_from(&expected));
            assert_eq!(ids_from(&actual), ids);
        }
    }

    #[test]
    fn admission_proves_integer_sort_keys_and_literal_bounded_counts() {
        let prefix = "MATCH (n:CallSiteNode) RETURN n.id AS id, n.ordinal AS ordinal";
        assert_eq!(
            capacity(&format!("{prefix} ORDER BY ordinal, id LIMIT 32")),
            Some(32)
        );
        assert_eq!(
            capacity(&format!(
                "{prefix} ORDER BY n.ordinal DESC, id SKIP 7 LIMIT 32"
            )),
            Some(39)
        );
        assert_eq!(
            capacity(&format!("{prefix} ORDER BY ordinal LIMIT 0")),
            Some(0)
        );
        assert_eq!(
            capacity(&format!("{prefix} ORDER BY ordinal LIMIT 65536")),
            Some(65536)
        );
        for tail in [
            "ORDER BY ordinal LIMIT 65537",
            "ORDER BY ordinal SKIP 1 LIMIT 65536",
            "ORDER BY ordinal LIMIT -1",
            "ORDER BY ordinal LIMIT $limit",
            "ORDER BY ordinal",
            "ORDER BY ordinal SKIP $skip LIMIT 32",
            "LIMIT 32",
        ] {
            assert_eq!(capacity(&format!("{prefix} {tail}")), None, "{tail}");
        }
        for query in [
            "MATCH (n:CallSiteNode) RETURN DISTINCT n.id AS id ORDER BY id LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN count(n) AS id ORDER BY id LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN n.id AS id, n.ordinal AS id ORDER BY id LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN * ORDER BY n.id LIMIT 32",
            "MATCH (n) RETURN n.id AS id ORDER BY id LIMIT 32",
            "MATCH (n:Method) RETURN n.id AS id ORDER BY id LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN n.unknown AS key ORDER BY key LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN n.id + 0 AS id ORDER BY id LIMIT 32",
        ] {
            assert_eq!(capacity(query), None, "{query}");
        }
        let (patterns, shape) = query_shape(&format!("{prefix} ORDER BY ordinal LIMIT 32"));
        let mut bound = Row::new();
        bound.insert("n".into(), Value::Null);
        assert_eq!(
            bounded_order_capacity(&shape, false, &patterns, &[bound]),
            None
        );
    }

    #[test]
    fn admission_resolves_callsite_aliases_and_rejects_wider_domains() {
        for label in [
            "CallSite",
            "CALLSITE",
            "callsitenode",
            "cAlLsItEnOdE",
            "CallSite:CallSiteNode",
            "CallSite:Node",
            "CallSite:Field",
        ] {
            for property in ["caller_class", "callee_name"] {
                for direction in ["", " DESC"] {
                    let query = format!("MATCH (n:{label}) RETURN n.{property} ORDER BY n.{property}{direction} LIMIT 200");
                    let (patterns, _) = query_shape(&query);
                    assert_eq!(
                        patterns[0].nodes[0].labels,
                        label.split(':').map(str::to_string).collect::<Vec<_>>(),
                        "Parser must retain the original label spelling"
                    );
                    assert_eq!(capacity(&query), Some(200), "{query}");
                }
            }
            assert_eq!(
                capacity(&format!("MATCH (n:{label}) RETURN n.callee_name AS name ORDER BY name DESC SKIP 2 LIMIT 3")),
                Some(5),
                "Alias projection and literal skip remain eligible"
            );
        }
        for label in [
            "Node",
            "Node:CallSite",
            "Method",
            "CallSite:Method",
            "Field:CallSite",
            "Constant",
        ] {
            let query = format!(
                "MATCH (n:{label}) RETURN n.caller_class ORDER BY n.caller_class LIMIT 200"
            );
            assert_eq!(capacity(&query), None, "{query}");
        }
        for query in [
            "MATCH (n:CallSite) RETURN DISTINCT n.caller_class ORDER BY n.caller_class LIMIT 200",
            "MATCH (n:CallSite) RETURN * ORDER BY n.caller_class LIMIT 200",
            "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT $limit",
            "MATCH (n:CallSite) RETURN n.unknown AS key ORDER BY key LIMIT 200",
            "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT 65537",
        ] {
            assert_eq!(capacity(query), None, "{query}");
        }
    }

    #[test]
    fn admission_proves_callsite_string_keys_without_admitting_unknown_domains() {
        for property in [
            "callee_class",
            "callee_name",
            "callee_signature",
            "callee_descriptor",
            "caller_class",
            "caller_name",
            "caller_signature",
            "caller_descriptor",
        ] {
            for order in ["key", &format!("n.{property} DESC")] {
                assert_eq!(
                    capacity(&format!(
                        "MATCH (n:CallSiteNode) RETURN n.{property} AS key, n.id AS id ORDER BY {order}, id SKIP 3 LIMIT 20"
                    )),
                    Some(23),
                    "{property}: {order}"
                );
            }
        }
        assert_eq!(
            capacity("MATCH (n:CallSiteNode) RETURN 'same' AS key ORDER BY key LIMIT 1"),
            Some(1)
        );
        for query in [
            "MATCH (n:CallSiteNode) RETURN toString(n.id) AS key ORDER BY key LIMIT 20",
            "MATCH (n:CallSiteNode) RETURN $key AS key ORDER BY key LIMIT 20",
            "MATCH (n:CallSiteNode) RETURN n.callee_name AS key ORDER BY key LIMIT $limit",
            "MATCH (n:CallSiteNode) RETURN DISTINCT n.callee_name AS key ORDER BY key LIMIT 20",
            "MATCH (n:CallSiteNode) RETURN n.callee_name AS key, n.id AS key ORDER BY key LIMIT 20",
            "MATCH (n:Method) RETURN n.name AS key ORDER BY key LIMIT 20",
        ] {
            assert_eq!(capacity(query), None, "{query}");
        }
    }

    #[test]
    fn string_heap_matches_utf16_stable_sort_with_nulls_ties_and_mixed_directions() {
        let ex = Executor::new(vec![], false);
        let ev = Evaluator::new(&ex, &ex.params);
        let input: Vec<Row> = [
            None,
            Some("a"),
            Some("\u{10000}"),
            Some("\u{e000}"),
            Some("a"),
            Some("\u{1f600}"),
            Some("A"),
            Some("a"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let mut row = Row::new();
            row.insert("name".into(), name.map(Value::str).unwrap_or(Value::Null));
            row.insert("line".into(), Value::Int((i % 2) as i64));
            row.insert("encounter".into(), Value::Int(i as i64));
            add_provenance_id(&mut row, Arc::from(if i % 2 == 0 { "a" } else { "b" }));
            row
        })
        .collect();
        for order_text in ["name, line DESC", "name DESC, line"] {
            let (_, shape) = query_shape(&format!(
                "MATCH (n:CallSiteNode) RETURN n.callee_name AS name, n.line AS line ORDER BY {order_text} LIMIT 8"
            ));
            let order = shape.order.as_deref().unwrap();
            for limit in [0, 1, 3, 5, 8, 12] {
                let mut top = BoundedOrderedRows::new(limit, order);
                for row in input.clone() {
                    top.push(row);
                    assert!(top.heap.len() <= limit);
                }
                assert_eq!(top.encounter, input.len());
                let actual = order_rows(&ev, top.into_encounter_order(), order).unwrap();
                let expected: Vec<_> = order_rows(&ev, input.clone(), order)
                    .unwrap()
                    .into_iter()
                    .take(limit)
                    .collect();
                assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
                if limit == 8 && order_text == "name, line DESC" {
                    let encounters: Vec<_> = actual
                        .iter()
                        .map(|r| match r["encounter"] {
                            Value::Int(id) => id,
                            ref other => panic!("Unexpected encounter: {other:?}"),
                        })
                        .collect();
                    assert_eq!(encounters, [6, 1, 7, 4, 2, 5, 3, 0]);
                    assert_eq!(QueryResult::graph_ids(&actual[1]), ["b"]);
                    assert_eq!(QueryResult::graph_ids(&actual[2]), ["b"]);
                }
            }
        }
    }

    #[test]
    fn nontransitive_value_domains_are_rejected_before_any_scan() {
        let low = Value::Node(NodeRef { source: 0, id: 1 });
        let middle = Value::Method(MethodRef {
            source: 0,
            index: 0,
        });
        let high = Value::Node(NodeRef { source: 0, id: 2 });
        assert_eq!(compare_order_values(&low, &middle), Ordering::Equal);
        assert_eq!(compare_order_values(&middle, &high), Ordering::Equal);
        assert_eq!(compare_order_values(&low, &high), Ordering::Less);
        let negative = Value::Float(-0.0);
        let zero = Value::Int(0);
        let positive = Value::Float(0.0);
        assert_eq!(compare_order_values(&negative, &zero), Ordering::Equal);
        assert_eq!(compare_order_values(&zero, &positive), Ordering::Equal);
        assert_eq!(compare_order_values(&negative, &positive), Ordering::Less);
        for expression in [
            "n",
            "$key",
            "CASE WHEN n.id = 0 THEN n ELSE $method END",
            "CASE WHEN n.id = 0 THEN -0.0 WHEN n.id = 1 THEN 0 ELSE 0.0 END",
            "CASE WHEN n.id = 0 THEN 9007199254740993 ELSE 9007199254740992.0 END",
        ] {
            assert_eq!(
                capacity(&format!(
                    "MATCH (n:CallSiteNode) RETURN {expression} AS key ORDER BY key LIMIT 1"
                )),
                None
            );
        }
    }

    #[test]
    fn heap_matches_complete_stable_sort_with_stashes_nulls_ties_and_provenance() {
        let (_, shape) = query_shape(
            "MATCH (n:CallSiteNode) RETURN n.id AS id ORDER BY n.ordinal DESC, id LIMIT 4",
        );
        let order = shape.order.as_deref().unwrap();
        let ex = Executor::new(vec![], false);
        let ev = Evaluator::new(&ex, &ex.params);
        let input: Vec<Row> = [
            Some(7),
            None,
            Some(-3),
            Some(7),
            Some(i64::MAX),
            Some(i64::MIN),
            None,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, ordinal)| {
            let mut row = Row::new();
            row.insert("id".into(), Value::Int((i % 3) as i64));
            row.insert("payload".into(), Value::str(format!("encounter-{i}")));
            row.insert(
                format!("{ORDER_STASH_PREFIX}0"),
                ordinal.map(Value::Int).unwrap_or(Value::Null),
            );
            add_provenance_id(&mut row, Arc::from(if i % 2 == 0 { "a" } else { "b" }));
            row
        })
        .collect();
        for limit in [0, 1, 2, 4, 7, 12] {
            let mut top = BoundedOrderedRows::new(limit, order);
            for row in input.clone() {
                top.push(row);
                assert!(top.heap.len() <= limit);
            }
            assert_eq!(top.encounter, input.len(), "No early scan termination");
            let actual = order_rows(&ev, top.into_encounter_order(), order).unwrap();
            let expected: Vec<Row> = order_rows(&ev, input.clone(), order)
                .unwrap()
                .into_iter()
                .take(limit)
                .collect();
            assert_eq!(
                format!("{actual:?}"),
                format!("{expected:?}"),
                "limit={limit}"
            );
            if limit == 4 {
                let payloads: Vec<_> = actual
                    .iter()
                    .map(|row| row["payload"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    payloads,
                    ["encounter-6", "encounter-1", "encounter-4", "encounter-0"]
                );
                assert_eq!(QueryResult::graph_ids(&actual[0]), ["a"]);
            }
        }
    }

    #[test]
    fn borrowed_order_keys_preserve_stash_precedence_alias_and_missing_null() {
        let (_, shape) = query_shape(
            "MATCH (n:CallSiteNode) RETURN n.id AS id ORDER BY id, n.ordinal DESC LIMIT 2",
        );
        let top = BoundedOrderedRows::new(2, shape.order.as_deref().unwrap());
        let mut row = Row::new();
        row.insert("id".into(), Value::Int(99));
        let stash = format!("{ORDER_STASH_PREFIX}0");
        row.insert(stash.clone(), Value::Int(-7));
        assert!(std::ptr::eq(top.key(&row, 0), &row[&stash]));
        assert!(matches!(top.key(&row, 0), Value::Int(-7)));
        row.shift_remove(&stash);
        assert!(std::ptr::eq(top.key(&row, 0), &row["id"]));
        assert!(matches!(top.key(&row, 0), Value::Int(99)));
        row.shift_remove("id");
        assert!(top.key(&row, 0).is_null());
        // A property expression has only its evaluated stash, not an alias lookup.
        row.insert("n.ordinal".into(), Value::Int(42));
        assert!(top.key(&row, 1).is_null());
        let stash = format!("{ORDER_STASH_PREFIX}1");
        row.insert(stash.clone(), Value::Null);
        assert!(std::ptr::eq(top.key(&row, 1), &row[&stash]));
    }

    #[test]
    fn full_heap_borrowed_admission_discards_losers_and_later_ties_but_keeps_better_rows() {
        let (_, shape) = query_shape(
            "MATCH (n:CallSiteNode) RETURN n.id AS id ORDER BY id, n.ordinal DESC LIMIT 2",
        );
        let order = shape.order.as_deref().unwrap();
        let make_row = |id: Value, ordinal: Value, payload: &str| {
            let payload: Arc<str> = Arc::from(payload);
            let weak = Arc::downgrade(&payload);
            let mut row = Row::new();
            row.insert("id".into(), id);
            row.insert(format!("{ORDER_STASH_PREFIX}1"), ordinal);
            row.insert("payload".into(), Value::Str(payload));
            add_provenance_id(&mut row, Arc::from("real-source"));
            (row, weak)
        };
        let mut top = BoundedOrderedRows::new(2, order);
        let (first, first_payload) = make_row(Value::Int(2), Value::Int(5), "first");
        top.push(first);
        let (best, best_payload) = make_row(Value::Int(1), Value::Null, "best");
        top.push(best);
        for (id, ordinal, payload) in [
            (Value::Int(3), Value::Int(100), "worse"),
            (Value::Int(2), Value::Int(5), "later-tie"),
            (Value::Null, Value::Int(100), "null-id"),
        ] {
            let (row, weak) = make_row(id, ordinal, payload);
            top.push(row);
            assert!(weak.upgrade().is_none(), "Rejected row must be released");
            assert_eq!(top.heap.len(), 2);
            assert!(first_payload.upgrade().is_some());
            assert!(best_payload.upgrade().is_some());
        }
        let (mut row, weak) = make_row(Value::Int(-10), Value::Int(100), "stash-loser");
        row.insert(format!("{ORDER_STASH_PREFIX}0"), Value::Int(4));
        top.push(row);
        assert!(weak.upgrade().is_none(), "Stashed key overrides the alias");
        let (winner, winner_payload) = make_row(Value::Int(2), Value::Int(9), "winner");
        top.push(winner);
        assert!(
            first_payload.upgrade().is_none(),
            "Replaced row is released"
        );
        assert!(winner_payload.upgrade().is_some());
        assert_eq!(top.encounter, 7, "Losing rows still count as encounters");
        let ex = Executor::new(vec![], false);
        let ev = Evaluator::new(&ex, &ex.params);
        let rows = order_rows(&ev, top.into_encounter_order(), order).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r["payload"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["best", "winner"]
        );
        assert_eq!(QueryResult::graph_ids(&rows[0]), ["real-source"]);
        assert_eq!(QueryResult::graph_ids(&rows[1]), ["real-source"]);
    }

    #[test]
    fn losing_and_zero_limit_rows_still_evaluate_every_projection_expression() {
        let (_, shape) = query_shape("MATCH (n:CallSiteNode) RETURN n.id AS id, CASE WHEN n.id = 2 THEN head(range(0, n.id, $step)) ELSE n.id END AS payload ORDER BY id LIMIT 1");
        let ex = Executor::new(vec![], false).with_params([("step".into(), Value::Int(0))].into());
        let ev = Evaluator::new(&ex, &ex.params);
        let names = item_names(shape.items.as_deref().unwrap());
        for limit in [0, 1] {
            let mut top = BoundedOrderedRows::new(limit, shape.order.as_deref().unwrap());
            let mut columns = names.clone();
            for id in 0..3 {
                let mut node = IndexMap::new();
                node.insert("id".into(), Value::Int(id));
                let mut source = Row::new();
                source.insert("n".into(), Value::map(node));
                let row = project_row(
                    &ev,
                    &source,
                    shape.items.as_deref(),
                    &names,
                    shape.order.as_deref(),
                    false,
                    false,
                    &mut columns,
                );
                if id == 2 {
                    assert_eq!(
                        row.unwrap_err(),
                        CypherError::Runtime("Step cannot be zero in range()".into())
                    );
                } else {
                    top.push(row.unwrap());
                }
            }
        }
    }

    fn full_sort(ex: &Executor, query: &str) -> CypherResult<QueryResult> {
        let (patterns, shape) = query_shape(query);
        let ev = Evaluator::new(ex, &ex.params);
        let matcher = Matcher { ex, ev: &ev };
        let scan = super::super::scan::ScanPlan::build(&patterns, shape.where_clause.as_ref());
        let (columns, rows) = ex.fused_rows(
            &matcher,
            &ev,
            vec![Row::new()],
            &patterns,
            &shape,
            &scan,
            &None,
            None,
            false,
            None,
            &[],
            keep_projected,
        )?;
        finish_fused(&ev, columns, rows, &shape)
    }

    fn real_graph() -> Option<Arc<graphite_storage::graph::Graph>> {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return None;
        };
        Some(Arc::new(
            graphite_storage::graph::Graph::load(std::path::Path::new(&dir)).unwrap(),
        ))
    }

    #[test]
    fn real_executor_preserves_late_losing_expression_errors_even_with_limit_zero() {
        let Some(graph) = real_graph() else { return };
        let ex =
            Executor::single("real", graph).with_params([("step".into(), Value::Int(0))].into());
        let all = ex
            .execute("MATCH (n:CallSiteNode) RETURN n.id AS id", None)
            .unwrap();
        let ids: Vec<_> = all
            .rows
            .iter()
            .map(|row| match row["id"] {
                Value::Int(id) => id,
                ref other => panic!("CallSite id must be an integer: {other:?}"),
            })
            .collect();
        assert!(
            ids.len() > 1,
            "Real core fixture must contain multiple calls"
        );
        let last = *ids.last().unwrap();
        assert!(
            last > *ids.iter().min().unwrap(),
            "Late error must occur after a better candidate"
        );
        for limit in [0, 1] {
            for (key, order) in [("n.id", "key"), ("'same'", "key"), ("'same'", "n.id")] {
                let query = format!("MATCH (n:CallSiteNode) RETURN n.id AS id, {key} AS key, CASE WHEN n.id = {last} THEN head(range(0, n.id, $step)) ELSE 0 END AS payload ORDER BY {order} LIMIT {limit}");
                assert_eq!(capacity(&query), Some(limit));
                let reference = full_sort(&ex, &query).unwrap_err();
                let actual = ex.execute(&query, None).unwrap_err();
                assert_eq!(
                    actual,
                    CypherError::Runtime("Step cannot be zero in range()".into())
                );
                assert_eq!(format!("{actual:?}"), format!("{reference:?}"));
            }
        }
    }

    #[test]
    fn real_executor_never_swallows_cancelled_or_timed_out_ordered_requests() {
        let Some(graph) = real_graph() else { return };
        for limit in [0, 1, 32] {
            for order in ["ordinal, id", "n.callee_class, n.callee_name, id"] {
                let query = format!("MATCH (n:CallSiteNode) RETURN n.id AS id, n.ordinal AS ordinal ORDER BY {order} LIMIT {limit}");
                assert_eq!(capacity(&query), Some(limit));
                let cancelled = super::super::CancelToken::new();
                cancelled.cancel();
                let ex = Executor::single("real", graph.clone()).with_cancel(cancelled);
                assert!(matches!(
                    ex.execute(&query, None),
                    Err(CypherError::Cancelled)
                ));
                let timed_out = super::super::CancelToken::new();
                timed_out.timeout(60_000);
                let ex = Executor::single("real", graph.clone()).with_cancel(timed_out);
                assert!(matches!(
                    ex.execute(&query, None),
                    Err(CypherError::Timeout(60_000))
                ));
            }
        }
    }

    #[test]
    fn real_alias_order_matches_full_sort_with_multilabels_and_probe() {
        let Some(graph) = real_graph() else { return };
        let ex = Executor::new(
            vec![
                Source {
                    id: Arc::from("a"),
                    graph: graph.clone(),
                },
                Source {
                    id: Arc::from("b"),
                    graph,
                },
            ],
            true,
        );
        let all_calls = ex
            .execute("MATCH (n:CallSiteNode) RETURN n.id AS id", None)
            .unwrap();
        assert!(
            all_calls.rows.len() > 5,
            "Real fixture must exercise eviction"
        );
        let ev = Evaluator::new(&ex, &ex.params);
        let matcher = Matcher { ex: &ex, ev: &ev };
        for (label, admitted, nonempty) in [
            ("CallSite", true, true),
            ("CALLSITE", true, true),
            ("callsitenode", true, true),
            ("CallSite:CallSiteNode", true, true),
            ("CallSite:Node", true, true),
            ("CallSite:Field", true, false),
            ("Node:CallSite", false, true),
            ("CallSite:Method", false, false),
        ] {
            for (property, direction) in [("caller_class", ""), ("callee_name", " DESC")] {
                let query = format!("MATCH (n:{label}) RETURN n.{property} ORDER BY n.{property}{direction} LIMIT 3");
                assert_eq!(capacity(&query), admitted.then_some(3), "{query}");
                let expected = full_sort(&ex, &query).unwrap();
                let actual = ex.execute(&query, None).unwrap();
                assert_eq!(actual.columns, vec![format!("n.{property}")], "{query}");
                assert_eq!(actual.columns, expected.columns, "{query}");
                assert_eq!(
                    format!("{:?}", actual.rows),
                    format!("{:?}", expected.rows),
                    "{query}"
                );
                assert_eq!(actual.rows.len(), if nonempty { 3 } else { 0 }, "{query}");
                for row in &actual.rows {
                    assert!(row[&format!("n.{property}")].as_str().is_some(), "{query}");
                    let ids = QueryResult::graph_ids(row);
                    assert!(ids == ["a"] || ids == ["b"], "{query}: {ids:?}");
                }
                if admitted {
                    let (patterns, shape) = query_shape(&query);
                    let scan =
                        super::super::scan::ScanPlan::build(&patterns, shape.where_clause.as_ref());
                    let (_, retained) = ex
                        .fused_rows(
                            &matcher,
                            &ev,
                            vec![Row::new()],
                            &patterns,
                            &shape,
                            &scan,
                            &None,
                            Some(3),
                            false,
                            capacity(&query),
                            &[],
                            keep_projected,
                        )
                        .unwrap();
                    assert_eq!(
                        retained.len(),
                        if nonempty { 3 } else { 0 },
                        "Heap must retain only capacity before finish_fused truncates: {query}"
                    );
                }
                let probe = Executor::new(ex.sources.clone(), true).with_probe();
                let probed = probe.execute(&query, None).unwrap();
                assert_eq!(probed.columns, actual.columns, "{query}");
                assert_eq!(
                    format!("{:?}", probed.rows),
                    format!("{:?}", actual.rows),
                    "{query}"
                );
                assert_eq!(probed.more, nonempty, "{query}");
            }
        }
        for label in ["CallSite", "CALLSITE", "CallSite:Node"] {
            let query = format!("MATCH (n:{label}) RETURN n.id AS id, n.callee_name AS name ORDER BY name DESC, id SKIP 2 LIMIT 3");
            assert_eq!(capacity(&query), Some(5));
            let expected = full_sort(&ex, &query).unwrap();
            let actual = ex.execute(&query, None).unwrap();
            assert_eq!(actual.columns, expected.columns);
            assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
            let cancelled = super::super::CancelToken::new();
            cancelled.cancel();
            let cancelled_ex = Executor::new(ex.sources.clone(), true).with_cancel(cancelled);
            assert!(matches!(
                cancelled_ex.execute(&query, None),
                Err(CypherError::Cancelled)
            ));
        }
    }

    #[test]
    fn real_fixture_matches_full_sort_rows_provenance_skip_and_http_probe() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let graph =
            Arc::new(graphite_storage::graph::Graph::load(std::path::Path::new(&dir)).unwrap());
        let ex = Executor::new(
            vec![
                Source {
                    id: Arc::from("a"),
                    graph: graph.clone(),
                },
                Source {
                    id: Arc::from("b"),
                    graph,
                },
            ],
            true,
        );
        let ev = Evaluator::new(&ex, &ex.params);
        let matcher = Matcher { ex: &ex, ev: &ev };
        let cases = [
            "MATCH (n:CallSiteNode) RETURN n.id AS id, n.ordinal AS ordinal ORDER BY ordinal, id LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN n.id AS id, n.ordinal AS ordinal ORDER BY n.ordinal DESC, id SKIP 7 LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN n.id AS id, n.callee_name AS name ORDER BY id LIMIT 0",
            "MATCH (n:CallSiteNode) WHERE n.id < 0 RETURN n.id AS id ORDER BY id LIMIT 32",
            "MATCH (n:CallSiteNode) RETURN n.callee_class AS className, n.callee_name AS methodName ORDER BY className, methodName LIMIT 20",
            "MATCH (n:CallSiteNode) RETURN n.id AS id, n.caller_name AS name ORDER BY n.caller_class DESC, name, id SKIP 7 LIMIT 20",
            "MATCH (n:CallSiteNode) RETURN n.id AS id, n.callee_descriptor AS descriptor ORDER BY descriptor DESC, n.caller_signature LIMIT 20",
            "MATCH (n:CallSiteNode) RETURN n.id AS id, n.callee_signature AS signature ORDER BY signature, n.caller_descriptor DESC LIMIT 20",
            "MATCH (n:CallSiteNode) RETURN n.callee_name AS name ORDER BY name LIMIT 0",
            "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT 200",
            "MATCH (n:CallSite) RETURN n.callee_name ORDER BY n.callee_name DESC LIMIT 200",
        ];
        for query in cases {
            let (patterns, shape) = query_shape(query);
            assert!(bounded_order_capacity(&shape, false, &patterns, &[Row::new()]).is_some());
            let scan = super::super::scan::ScanPlan::build(&patterns, shape.where_clause.as_ref());
            let (columns, rows) = ex
                .fused_rows(
                    &matcher,
                    &ev,
                    vec![Row::new()],
                    &patterns,
                    &shape,
                    &scan,
                    &None,
                    None,
                    false,
                    None,
                    &[],
                    keep_projected,
                )
                .unwrap();
            let expected = finish_fused(&ev, columns, rows, &shape).unwrap();
            let actual = ex.execute(query, None).unwrap();
            assert_eq!(actual.columns, expected.columns, "{query}");
            assert_eq!(
                format!("{:?}", actual.rows),
                format!("{:?}", expected.rows),
                "{query}"
            );
            if query == cases[0] {
                assert_eq!(
                    actual.rows.len(),
                    32,
                    "Real core fixture must contain enough calls"
                );
                assert_eq!(QueryResult::graph_ids(&actual.rows[0]), ["a"]);
                assert_eq!(QueryResult::graph_ids(&actual.rows[1]), ["b"]);
            }
        }
        for query in [cases[0], cases[4], cases[5]] {
            let plain = ex.execute(query, None).unwrap();
            let probed_ex = Executor::new(ex.sources.clone(), true).with_probe();
            let probed = probed_ex.execute(query, None).unwrap();
            assert_eq!(format!("{:?}", plain.rows), format!("{:?}", probed.rows));
            assert!(probed.more);
        }
    }
}

#[cfg(test)]
mod probe_tests {
    use super::super::Source;
    use super::*;
    use crate::parser::parse;

    fn clauses(q: &str) -> Vec<Clause> {
        parse(q).unwrap()
    }

    fn trailing_limit(seg: &[Clause]) -> Option<i64> {
        match seg.last() {
            Some(Clause::Limit(Expr::Literal(Literal::Int(n)))) => Some(*n),
            _ => None,
        }
    }

    #[test]
    fn the_probe_raises_a_trailing_literal_limit_by_one_and_remembers_it() {
        let mut seg = clauses("MATCH (n) RETURN n LIMIT 5");
        assert_eq!(probe_limit(&mut seg), Some(5));
        assert_eq!(trailing_limit(&seg), Some(6));
        let mut zero = clauses("MATCH (n) RETURN n LIMIT 0");
        assert_eq!(probe_limit(&mut zero), Some(0));
        assert_eq!(trailing_limit(&zero), Some(1));
        let mut skipped = clauses("MATCH (n) RETURN n ORDER BY n.line SKIP 2 LIMIT 3");
        assert_eq!(probe_limit(&mut skipped), Some(3));
        assert_eq!(trailing_limit(&skipped), Some(4));
    }

    #[test]
    fn the_probe_leaves_other_segments_alone() {
        let mut none = clauses("MATCH (n) RETURN n");
        assert_eq!(probe_limit(&mut none), None);
        let mut expr = clauses("MATCH (n) RETURN n LIMIT 2 + 3");
        assert_eq!(probe_limit(&mut expr), None);
        assert!(matches!(expr.last(), Some(Clause::Limit(_))));
        let mut inner = clauses("MATCH (n) WITH n LIMIT 5 RETURN n");
        assert_eq!(probe_limit(&mut inner), None);
    }

    #[test]
    fn the_injected_cap_and_the_probe_compose() {
        // The HTTP route injects the API cap first, then probes: the cap becomes the
        // trailing literal, so the probe sees min(user limit, cap).
        let mut seg = clauses("MATCH (n) RETURN n LIMIT 5000");
        inject_limit(&mut seg, 1000);
        assert_eq!(probe_limit(&mut seg), Some(1000));
        assert_eq!(trailing_limit(&seg), Some(1001));
        let mut seg = clauses("MATCH (n) RETURN n");
        inject_limit(&mut seg, 1000);
        assert_eq!(probe_limit(&mut seg), Some(1000));
    }

    #[test]
    fn trimming_keeps_n_rows_and_reports_the_extra_one() {
        let row = |i: i64| {
            let mut r = Row::new();
            r.insert("x".into(), Value::Int(i));
            r
        };
        let mut r = QueryResult {
            columns: vec!["x".into()],
            rows: (0..4).map(row).collect(),
            compact: None,
            more: false,
        };
        assert!(trim_probe(&mut r, 3));
        assert_eq!(r.rows.len(), 3);
        assert!(!trim_probe(&mut r, 3));
        let mut c = QueryResult {
            columns: vec!["x".into()],
            rows: Vec::new(),
            compact: Some(CompactRows {
                values: (0..2).map(|i| vec![Value::Int(i)]).collect(),
                graph_ids: vec![Arc::from("g"), Arc::from("g")],
            }),
            more: false,
        };
        assert!(trim_probe(&mut c, 1));
        let compact = c.compact.as_ref().unwrap();
        assert_eq!(compact.values.len(), 1);
        assert_eq!(compact.graph_ids.len(), 1);
        assert!(!trim_probe(&mut c, 1));
        assert!(!trim_probe(&mut c, 0) || c.compact.as_ref().unwrap().values.is_empty());
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`): the probed rows are the rows a
    /// plain execution returns, and `more` says whether a LIMIT cut anything.
    #[test]
    fn probed_execution_returns_the_same_rows_and_knows_when_more_exist() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let graph =
            Arc::new(graphite_storage::graph::Graph::load(std::path::Path::new(&dir)).unwrap());
        let sources = || {
            vec![Source {
                id: Arc::from("g"),
                graph: graph.clone(),
            }]
        };
        let plain = Executor::new(sources(), false);
        let probed = Executor::new(sources(), false).with_probe();
        let compact = Executor::new(sources(), false).with_compact().with_probe();
        let cases: &[(&str, Option<usize>, bool)] = &[
            ("MATCH (n:CallSiteNode) RETURN n.callee_name LIMIT 5", None, true),
            ("MATCH (n:CallSiteNode) RETURN n.callee_name LIMIT 0", None, true),
            ("MATCH (n:CallSiteNode) RETURN n.callee_name", Some(10), true),
            ("MATCH (n:CallSiteNode) RETURN count(n) AS c", Some(10), false),
            ("MATCH (n:CallSiteNode) RETURN DISTINCT n.callee_class AS c LIMIT 3", None, true),
            ("MATCH (n:CallSiteNode) RETURN n.callee_name AS x ORDER BY x SKIP 2 LIMIT 3", None, true),
            ("MATCH (n:CallSiteNode) WHERE n.callee_name = 'zzz_no_such' RETURN n LIMIT 5", None, false),
            ("MATCH (n:CallSiteNode) RETURN n.callee_class AS c LIMIT 2 UNION MATCH (n:CallSiteNode) RETURN n.callee_class AS c LIMIT 2", None, true),
            ("MATCH (n:CallSiteNode) WHERE n.callee_name = 'zzz_no_such' RETURN n", Some(10), false),
        ];
        for (q, cap, expect_more) in cases {
            let a = plain
                .execute(q, *cap)
                .unwrap_or_else(|e| panic!("{q}: {e}"));
            let b = probed
                .execute(q, *cap)
                .unwrap_or_else(|e| panic!("{q}: {e}"));
            assert!(!a.more, "{q}: a plain execution never reports more");
            assert_eq!(
                a.rows.len(),
                b.rows.len(),
                "{q}: the probe changes the row count"
            );
            assert_eq!(b.more, *expect_more, "{q}: more");
            let c = compact
                .execute(q, *cap)
                .unwrap_or_else(|e| panic!("{q}: {e}"));
            let returned = c
                .compact
                .as_ref()
                .map(|c| c.values.len())
                .unwrap_or(c.rows.len());
            assert_eq!(
                returned,
                a.rows.len(),
                "{q}: the compact probe changes the row count"
            );
            assert_eq!(c.more, *expect_more, "{q}: compact more");
        }
        // ORDER BY: the probe must not change which rows come first.
        let q = "MATCH (n:CallSiteNode) RETURN n.callee_name AS x ORDER BY x LIMIT 3";
        let a = plain.execute(q, None).unwrap();
        let b = probed.execute(q, None).unwrap();
        let names = |r: &QueryResult| -> Vec<String> {
            r.rows
                .iter()
                .map(|row| format!("{:?}", row.get("x")))
                .collect()
        };
        assert_eq!(names(&a), names(&b));
        assert!(b.more);
    }
}

#[cfg(test)]
mod with_prefix_tests {
    use super::super::{Executor, Source};
    use super::*;
    use crate::parser::parse;

    #[test]
    fn collect_keeps_non_null_values_in_input_order_with_count_and_distinct() {
        let ex = Executor::new(Vec::new(), false);
        let result = ex
            .execute(
                "UNWIND [2, null, 2, 1] AS x RETURN collect(x) AS xs, \
             collect(DISTINCT x) AS ds, count(x) AS n, count(*) AS rows",
                None,
            )
            .unwrap();
        assert_eq!(result.rows.len(), 1);
        let row = &result.rows[0];
        assert!(matches!(
            row["xs"].as_list(),
            Some([Value::Int(2), Value::Int(2), Value::Int(1)])
        ));
        assert!(matches!(
            row["ds"].as_list(),
            Some([Value::Int(2), Value::Int(1)])
        ));
        assert!(matches!(row["n"], Value::Int(3)));
        assert!(matches!(row["rows"], Value::Int(4)));
    }

    #[test]
    fn weighted_rows_keep_distinct_collect_and_reject_plain_collect() {
        let ex = Executor::new(Vec::new(), false);
        let ev = Evaluator::new(&ex, &ex.params);
        let apply = |query| {
            let clauses = parse(query).unwrap();
            let [Clause::Return { items, .. }] = clauses.as_slice() else {
                panic!("expected one projection");
            };
            let rows = [
                (Value::Int(2), 2),
                (Value::Null, 9),
                (Value::Int(2), 4),
                (Value::Int(1), 3),
            ]
            .into_iter()
            .map(|(value, weight)| {
                Row::from([
                    ("x".to_string(), value),
                    (INTERNAL_WEIGHT_KEY.to_string(), Value::Int(weight)),
                ])
            })
            .collect();
            project(&ev, rows, items.as_deref(), false, None)
        };
        let (_, rows) =
            apply("RETURN collect(DISTINCT x) AS ds, count(x) AS n, count(*) AS total").unwrap();
        assert_eq!(rows.len(), 1);
        assert!(matches!(
            rows[0]["ds"].as_list(),
            Some([Value::Int(2), Value::Int(1)])
        ));
        assert!(matches!(rows[0]["n"], Value::Int(9)));
        assert!(matches!(rows[0]["total"], Value::Int(18)));
        let error = apply("RETURN collect(x)").unwrap_err();
        assert!(error
            .to_string()
            .contains("cannot be applied to weighted rows"));
    }

    #[test]
    fn collect_on_empty_input_emits_only_an_ungrouped_row() {
        let ex = Executor::new(Vec::new(), false);
        let result = ex
            .execute(
                "UNWIND [] AS x RETURN collect(x) AS xs, collect(DISTINCT x) AS ds, count(*) AS n",
                None,
            )
            .unwrap();
        assert_eq!(result.rows.len(), 1);
        let row = &result.rows[0];
        assert!(matches!(row["xs"].as_list(), Some([])));
        assert!(matches!(row["ds"].as_list(), Some([])));
        assert!(matches!(row["n"], Value::Int(0)));
        assert!(ex
            .execute("UNWIND [] AS x RETURN x AS k, collect(x) AS xs", None)
            .unwrap()
            .rows
            .is_empty());
    }

    fn detect(q: &str) -> Option<(FusedShape, Option<Expr>, usize)> {
        let clauses = parse(q).unwrap();
        FusedShape::detect_with(&clauses).map(|(s, w, n)| (s, w.cloned(), n))
    }

    #[test]
    fn the_with_prefix_spans_match_where_and_with_and_keeps_the_with_order_by() {
        let (shape, with_where, n) = detect(
            "MATCH (n) WHERE n.x = 1 WITH n.a AS a, count(*) AS c RETURN a, c ORDER BY c LIMIT 5",
        )
        .expect("MATCH WHERE WITH is the prefix shape");
        assert_eq!(n, 3);
        assert!(shape.where_clause.is_some());
        assert!(with_where.is_none());
        // The ORDER BY belongs to the RETURN, not the WITH.
        assert!(shape.order.is_none());
        assert!(shape.skip.is_none() && shape.limit.is_none());
        assert!(!shape.distinct);
        assert_eq!(shape.items.as_ref().map(|i| i.len()), Some(2));

        let (shape, with_where, n) =
            detect("MATCH (n) WITH DISTINCT n.a AS a ORDER BY a LIMIT 5 RETURN a").unwrap();
        assert_eq!(n, 2);
        assert!(shape.where_clause.is_none());
        assert!(with_where.is_none());
        assert!(shape.distinct);
        assert!(
            shape.order.is_some(),
            "the ORDER BY after the WITH is the WITH's"
        );

        let (shape, with_where, n) = detect("MATCH (n) WITH n WHERE n.x = 1 RETURN n").unwrap();
        assert_eq!(n, 2);
        assert!(shape.where_clause.is_none());
        assert!(with_where.is_some());
        assert!(shape.items.is_some());

        let (shape, _, _) = detect("MATCH (n) WITH * RETURN *").unwrap();
        assert!(shape.items.is_none(), "WITH * projects the row as it is");
    }

    #[test]
    fn anything_but_a_with_after_the_match_is_not_the_prefix_shape() {
        for q in [
            "MATCH (n) RETURN n",
            "MATCH (n) WHERE n.x = 1 RETURN n LIMIT 5",
            "MATCH (n) UNWIND [1, 2] AS i WITH n, i RETURN n, i",
            "MATCH (n) MATCH (m) WITH n, m RETURN n, m",
        ] {
            assert!(detect(q).is_none(), "{q}");
        }
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`, the core jar in CI), as two
    /// sources in cross-graph mode: every WITH-prefixed shape produces the rows,
    /// columns and provenance the generic pipeline produces. The generic rows come
    /// from the same query with `UNWIND [1] AS one` between the match and the WITH,
    /// which keeps the row set and forces the row-by-row path.
    #[test]
    fn a_fused_with_prefix_answers_as_the_generic_pipeline_does() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let graph =
            Arc::new(graphite_storage::graph::Graph::load(std::path::Path::new(&dir)).unwrap());
        let sources: Vec<Source> = ["a", "b"]
            .iter()
            .map(|id| Source {
                id: Arc::from(*id),
                graph: graph.clone(),
            })
            .collect();
        let ex = Executor::new(sources, true);
        let render = |r: &QueryResult| -> Vec<String> {
            let mut out = vec![format!("columns={:?}", r.columns)];
            for row in &r.rows {
                let cells: Vec<String> = r
                    .columns
                    .iter()
                    .map(|c| format!("{:?}", row.get(c)))
                    .collect();
                out.push(format!(
                    "{} | {:?}",
                    cells.join(" | "),
                    QueryResult::graph_ids(row)
                ));
            }
            out
        };
        // (match and where, the rest); the generic twin gets an UNWIND in between.
        let cases: &[(&str, &str, bool)] = &[
            // The reported shape: a grouped count per graph over a call-site prefix.
            (
                r#"MATCH (n {type: "CallSiteNode"}) WHERE n.callee_class STARTS WITH "java.util." AND NOT n.caller_class STARTS WITH "java.util.""#,
                r#"WITH n.graphId AS graphId, split(replace(n.callee_class, "java.util.", ""), ".")[0] AS provider, count(*) AS calls RETURN graphId, provider, calls ORDER BY graphId ASC, calls DESC LIMIT 160"#,
                true,
            ),
            // A label, no WHERE, a grouped count.
            (
                "MATCH (n:CallSiteNode)",
                "WITH n.callee_name AS m, count(*) AS k RETURN m, k ORDER BY k DESC, m LIMIT 5",
                true,
            ),
            // The collected values retain encounter order, including across graphs.
            (
                "MATCH (n:CallSiteNode)",
                "WITH collect(n.callee_name) AS names RETURN names[0..10] AS names",
                true,
            ),
            // A row-preserving WITH under a LIMIT: the match stops early in scan order.
            (
                r#"MATCH (n:CallSiteNode) WHERE n.callee_class STARTS WITH "java.util.""#,
                "WITH n.callee_class AS c, n.callee_name AS m RETURN c, m LIMIT 50",
                true,
            ),
            // The WITH's own WHERE.
            (
                r#"MATCH (n:CallSiteNode) WHERE n.callee_class STARTS WITH "java.util.""#,
                r#"WITH n.callee_class AS c, n.callee_name AS m WHERE m STARTS WITH "get" RETURN c, m ORDER BY c, m LIMIT 50"#,
                true,
            ),
            // DISTINCT across graphs: both graphs end up in each row's provenance.
            (
                r#"MATCH (n:CallSiteNode) WHERE n.callee_class STARTS WITH "java.util.""#,
                "WITH DISTINCT n.callee_class AS c RETURN c ORDER BY c LIMIT 30",
                true,
            ),

            // An ORDER BY on the WITH over pre-projection expressions, then LIMIT.
            (
                r#"MATCH (n:CallSiteNode) WHERE n.callee_class STARTS WITH "java.util.""#,
                "WITH n ORDER BY n.callee_name DESC, n.callee_class, n.id LIMIT 10 RETURN n.callee_name AS m, n.graphId AS g",
                true,
            ),
            // WITH * with a WHERE, then a grouped RETURN.
            (
                r#"MATCH (n:CallSiteNode) WHERE n.callee_name = "get""#,
                r#"WITH * WHERE n.callee_class CONTAINS "Map" RETURN n.callee_class AS c, count(*) AS k ORDER BY k DESC, c LIMIT 15"#,
                true,
            ),
            // Aggregates without a group, one of them over the synthetic graphId.
            (
                r#"MATCH (n:CallSiteNode) WHERE n.callee_class STARTS WITH "java.util.""#,
                "WITH count(*) AS k, collect(DISTINCT n.graphId) AS gs RETURN k, size(gs) AS g",
                true,
            ),
            // An unknown label: no candidates, and a count of zero.
            ("MATCH (n:NoSuchLabel)", "WITH count(*) AS k RETURN k", true),
            ("MATCH (n:NoSuchLabel)", "WITH n.x AS x RETURN x", false),
        ];
        for (head, rest, expect_rows) in cases {
            let fused = format!("{head} {rest}");
            let generic = format!("{head} UNWIND [1] AS one {rest}");
            let a = ex
                .execute(&fused, Some(1000))
                .unwrap_or_else(|e| panic!("{fused}: {e}"));
            let b = ex
                .execute(&generic, Some(1000))
                .unwrap_or_else(|e| panic!("{generic}: {e}"));
            assert_eq!(!a.rows.is_empty(), *expect_rows, "{fused}: rows");
            assert_eq!(render(&a), render(&b), "{fused}");
        }
        // The reported shape's rows really do name their graph, and both graphs.
        let r = ex
            .execute(
                r#"MATCH (n {type: "CallSiteNode"}) WHERE n.callee_class STARTS WITH "java.util." WITH n.graphId AS g, count(*) AS c RETURN g, c ORDER BY g"#,
                None,
            )
            .unwrap();
        let ids: Vec<String> = r
            .rows
            .iter()
            .map(|row| format!("{:?}", row.get("g")))
            .collect();
        assert_eq!(ids, [r#"Some(Str("a"))"#, r#"Some(Str("b"))"#]);
        assert_eq!(QueryResult::graph_ids(&r.rows[0]), ["a"]);
        assert_eq!(QueryResult::graph_ids(&r.rows[1]), ["b"]);
    }
}

#[cfg(test)]
#[path = "identity_projection_tests.rs"]
mod identity_projection_tests;

#[cfg(test)]
#[path = "owned_projection_tests.rs"]
mod owned_projection_tests;

#[cfg(test)]
#[path = "group_output_tests.rs"]
mod group_output_tests;

#[cfg(test)]
#[path = "pipeline_with_filter_tests.rs"]
mod projected_filter_tests;
