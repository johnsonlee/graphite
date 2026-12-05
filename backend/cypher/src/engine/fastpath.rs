//! Aggregate fast paths that answer a query from indexes instead of row-by-row work.
//!
//! Each returns `None` unless the clause shape matches exactly, so the general
//! pipeline stays the single source of truth for everything else.

use super::matching::{resolve_node_class, NodeClass};
use super::pipeline::{
    add_provenance_id, merge_provenance, QueryResult, Row, INTERNAL_PROVENANCE_KEY,
};
use super::{Executor, Source};
use crate::ast::{Clause, Expr, OrderItem, Pattern, ReturnItem};
use crate::render::to_cypher_string;
use crate::value::Value;
use crate::CypherResult;
use graphite_storage::node::{read_call_site_strings, StrId, TAG_CALL_SITE_NODE};
use graphite_storage::Graph;
use indexmap::IndexMap;

mod bounded_distinct;
mod bounded_groups;

pub(super) use bounded_groups::bounded_call_site_groups;

/// `MATCH (n[:Label]) RETURN count(*)` / `count(n)` — count verified occurrences, including historical postings.
pub fn count_star(ex: &Executor, clauses: &[Clause]) -> CypherResult<Option<QueryResult>> {
    // A trailing LIMIT is tolerated: `execute(query, max_rows)` appends one, and a
    // limit cannot change a single-row aggregate unless it is zero.
    let (patterns, items) = match match_shape_prefix(clauses)? {
        Some(v) => v,
        None => return Ok(None),
    };
    match &clauses[2..] {
        [] => {}
        [Clause::Limit(Expr::Literal(crate::ast::Literal::Int(n)))] if *n > 0 => {}
        _ => return Ok(None),
    }
    if items.len() != 1 {
        return Ok(None);
    }
    let item = &items[0];
    // Only a bare node pattern is a type count: a relationship or a property map
    // narrows the rows, and the pattern's own variable may be absent.
    let p = &patterns[0];
    if !p.rels.is_empty()
        || p.nodes.len() != 1
        || p.path_variable.is_some()
        || !p.nodes[0].properties.is_empty()
    {
        return Ok(None);
    }
    let variable = single_node_variable(p);
    // The baseline derives a row's provenance from the nodes bound in it: a pattern
    // without a variable binds nothing, so its count names no graph.
    let named = variable.is_some();
    let counts_rows = match &item.expr {
        Expr::CountStar => true,
        Expr::FunctionCall {
            name,
            args,
            distinct: false,
        } if name.eq_ignore_ascii_case("count") => {
            match (args.as_slice(), &variable) {
                // count(n) counts non-null bindings, which for a bare scan is every node.
                ([Expr::Variable(v)], Some(var)) => v == var,
                _ => false,
            }
        }
        _ => false,
    };
    if !counts_rows {
        return Ok(None);
    }
    let tags = match resolve_node_class(&patterns[0].nodes[0].labels) {
        NodeClass::Tags(t) => {
            if p.nodes[0].labels.iter().skip(1).any(|label| {
                !super::props::label_tags(label)
                    .is_some_and(|allowed| t.iter().all(|tag| allowed.contains(tag)))
            }) {
                return Ok(None);
            }
            t
        }
        // Method nodes are counted from metadata; an unknown label counts nothing.
        NodeClass::Method => {
            if p.nodes[0]
                .labels
                .iter()
                .any(|label| !super::props::is_method_label(label))
            {
                return Ok(None);
            }
            let per_source: Vec<i64> = ex
                .sources
                .iter()
                .map(|s| s.graph.method_count() as i64)
                .collect();
            return Ok(Some(count_result(ex, item, &per_source, named)));
        }
        NodeClass::None => {
            let per_source = vec![0i64; ex.sources.len()];
            return Ok(Some(count_result(ex, item, &per_source, named)));
        }
    };
    let domain = (!p.nodes[0].labels.is_empty()).then_some(tags.as_slice());
    let mut per_source = Vec::with_capacity(ex.sources.len());
    for source in &ex.sources {
        let inventory = source.inventory(ex, domain)?;
        per_source.push(inventory.occurrences as i64);
    }
    Ok(Some(count_result(ex, item, &per_source, named)))
}

fn count_result(ex: &Executor, item: &ReturnItem, per_source: &[i64], named: bool) -> QueryResult {
    let column = item
        .alias
        .clone()
        .unwrap_or_else(|| to_cypher_string(&item.expr));
    let mut row = Row::new();
    row.insert(column.clone(), Value::Int(per_source.iter().sum()));
    if ex.cross {
        // Provenance names the graphs that actually contributed a row, so a label that
        // matches nothing leaves it empty.
        for (s, count) in ex.sources.iter().zip(per_source) {
            if named && *count > 0 {
                add_provenance_id(&mut row, s.id.clone());
            }
        }
        if !row.contains_key(INTERNAL_PROVENANCE_KEY) {
            row.insert(INTERNAL_PROVENANCE_KEY.to_string(), Value::list(vec![]));
        }
    }
    QueryResult {
        columns: vec![column],
        rows: vec![row],
        compact: None,
        more: false,
    }
}

/// `MATCH (n:CallSiteNode) RETURN n.<prop>, count(*) ORDER BY count(*) DESC LIMIT k`
/// — grouped by reading raw string ids, with no record decoding.
pub fn grouped_call_site_property(
    ex: &Executor,
    clauses: &[Clause],
) -> CypherResult<Option<QueryResult>> {
    grouped_call_site_property_impl(ex, clauses, indexed_call_site_property_counts, true)
}

// Retain the original full-row merge/sort path for an independent index-free
// test oracle, without the bounded winner specialization.
#[cfg(test)]
fn grouped_call_site_property_with_counts(
    ex: &Executor,
    clauses: &[Clause],
    counts_for: fn(&Executor, &Source, usize) -> CypherResult<IndexMap<StrId, i64>>,
) -> CypherResult<Option<QueryResult>> {
    grouped_call_site_property_impl(ex, clauses, counts_for, false)
}

fn grouped_call_site_property_impl(
    ex: &Executor,
    clauses: &[Clause],
    counts_for: fn(&Executor, &Source, usize) -> CypherResult<IndexMap<StrId, i64>>,
    bounded: bool,
) -> CypherResult<Option<QueryResult>> {
    // Shape: MATCH, RETURN, then optional ORDER BY and LIMIT.
    let (patterns, items) = match match_shape_prefix(clauses)? {
        Some(v) => v,
        None => return Ok(None),
    };
    if items.len() != 2 {
        return Ok(None);
    }
    let variable = match single_node_variable(&patterns[0]) {
        Some(v) => v,
        None => return Ok(None),
    };
    let property = match &items[0].expr {
        Expr::Property { expr, key } => match expr.as_ref() {
            Expr::Variable(v) if *v == variable => key.clone(),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let field = match CALL_SITE_FIELDS.iter().position(|f| *f == property) {
        Some(i) => i,
        None => return Ok(None),
    };
    if !matches!(&items[1].expr, Expr::CountStar) {
        return Ok(None);
    }
    if !matches!(
        resolve_node_class(&patterns[0].nodes[0].labels),
        NodeClass::Tags(ref t) if t.as_slice() == [TAG_CALL_SITE_NODE]
    ) || patterns[0].nodes[0].labels.iter().any(|label| {
        !super::props::label_tags(label).is_some_and(|tags| tags.contains(&TAG_CALL_SITE_NODE))
    }) {
        return Ok(None);
    }
    // Only "order by the count alias, descending" is accelerated. A bare `count(*)`
    // in ORDER BY is an inline aggregation, which must raise the usual error, so any
    // shape this does not recognise falls through to the general pipeline.
    let (order, limit) = trailing_order_and_limit(&clauses[2..]);
    let count_alias = items[1].alias.clone();
    let descending_by_count = match (order, &count_alias) {
        (None, _) => false,
        (Some(o), Some(alias)) => {
            o.len() == 1 && o[0].descending && matches!(&o[0].expr, Expr::Variable(v) if v == alias)
        }
        (Some(_), None) => return Ok(None),
    };
    if order.is_some() && !descending_by_count {
        return Ok(None);
    }

    let columns = vec![
        items[0]
            .alias
            .clone()
            .unwrap_or_else(|| to_cypher_string(&items[0].expr)),
        items[1]
            .alias
            .clone()
            .unwrap_or_else(|| to_cypher_string(&items[1].expr)),
    ];
    if bounded {
        if let Some(limit) = limit {
            if let Some(result) =
                bounded_call_site_groups(ex, field, &columns, limit, None, descending_by_count)?
            {
                return Ok(Some(result));
            }
        }
    }
    // Counting by string id keeps each graph's aggregation in integers. Groups are
    // one per value across every graph, as the baseline aggregates the union of the
    // sources' rows: a value seen in two graphs is one row, its counts summed and
    // both graphs in its provenance, in first-seen order.
    let mut rows: Vec<Row> = Vec::new();
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for s in &ex.sources {
        let graph = &s.graph;
        // A historical posting can resolve to a different kind. Its missing
        // property participates in the general aggregate as a null group.
        if !s.inventory(ex, Some(&[TAG_CALL_SITE_NODE]))?.current_unique {
            return Ok(None);
        }
        let counts = counts_for(ex, s, field)?;
        for (key, count) in counts {
            let value = graph.str(key);
            if let Some(&i) = at.get(value) {
                if let Some(Value::Int(n)) = rows[i].get_mut(&columns[1]) {
                    *n += count;
                }
                if ex.cross {
                    add_provenance_id(&mut rows[i], s.id.clone());
                }
                continue;
            }
            let mut row = Row::new();
            row.insert(columns[0].clone(), Value::str(value));
            row.insert(columns[1].clone(), Value::Int(count));
            if ex.cross {
                add_provenance_id(&mut row, s.id.clone());
            }
            at.insert(value.to_string(), rows.len());
            rows.push(row);
        }
    }
    if descending_by_count {
        let count_column = columns[1].clone();
        // Stable, so equal counts keep first-seen order.
        rows.sort_by(|a, b| {
            let get = |r: &Row| match r.get(&count_column) {
                Some(Value::Int(i)) => *i,
                _ => 0,
            };
            get(b).cmp(&get(a))
        });
    }
    if let Some(l) = limit {
        rows.truncate(l);
    }
    Ok(Some(QueryResult {
        columns,
        rows,
        compact: None,
        more: false,
    }))
}

/// Count each string once from complete validated postings, then restore the
/// raw type-index walk's first-seen group order before the global merge. Reading
/// group lengths and first nodes never enumerates the posting IDs.
fn indexed_call_site_property_counts(
    ex: &Executor,
    source: &Source,
    field: usize,
) -> CypherResult<IndexMap<StrId, i64>> {
    let graph = &source.graph;
    match validated_call_site_property_counts(ex, graph, field)? {
        Some(counts) => Ok(counts),
        None => raw_call_site_property_counts(ex, source, field),
    }
}

// Keep validation separate from the raw counter: DISTINCT must preserve its own
// original raw fallback, including single-source finite-LIMIT early termination.
fn validated_call_site_property_counts(
    ex: &Executor,
    graph: &Graph,
    field: usize,
) -> CypherResult<Option<IndexMap<StrId, i64>>> {
    ex.cancel.check()?;
    // A leftover accelerator must not contribute rows to an empty matcher domain.
    if graph.count_by_tag(TAG_CALL_SITE_NODE) == 0 {
        return Ok(Some(IndexMap::new()));
    }
    let Some(index) = ex.validated_ordered_call_site(graph, field, || ex.cancel.check())? else {
        return Ok(None);
    };
    let Some(groups) = index.property_values(field, false) else {
        return Ok(None);
    };
    let mut counts = Vec::new();
    for (key, nodes) in groups {
        ex.tick()?;
        // Validation proves every group nonempty and the complete count in range.
        let Some(first) = nodes.first() else {
            return Ok(None);
        };
        counts.push((first, key, nodes.len() as i64));
    }
    ex.cancel.check()?;
    counts.sort_unstable_by_key(|(first, _, _)| *first);
    ex.cancel.check()?;
    Ok(Some(
        counts
            .into_iter()
            .map(|(_, key, count)| (key, count))
            .collect(),
    ))
}

/// The original raw counter, deliberately retained as both malformed/legacy
/// fallback and the complete-results differential oracle.
fn raw_call_site_property_counts(
    ex: &Executor,
    source: &Source,
    field: usize,
) -> CypherResult<IndexMap<StrId, i64>> {
    let graph = &source.graph;
    let data = graph.nodedata();
    let mut counts: IndexMap<StrId, i64> = IndexMap::new();
    for &id in graph.ids_by_tag(TAG_CALL_SITE_NODE) {
        ex.tick()?;
        let offset = source.checked_offset(ex, id)?;
        let cs = read_call_site_strings(data, offset);
        let key = [
            cs.caller_class,
            cs.caller_name,
            cs.callee_class,
            cs.callee_name,
        ][field];
        source.check_string(ex, id, key)?;
        *counts.entry(key).or_insert(0) += 1;
    }
    Ok(counts)
}

const CALL_SITE_FIELDS: [&str; 4] = ["caller_class", "caller_name", "callee_class", "callee_name"];

/// `MATCH (n:Label) RETURN DISTINCT n.<prop> [ORDER BY <same> [ASC]] [LIMIT k]`
/// for properties stored as a single string id, read straight from the record.
///
/// The dictionary is sorted, so ordering by the property is ordering by string id —
/// the values never have to be compared as strings.
pub fn distinct_string_property(
    ex: &Executor,
    clauses: &[Clause],
) -> CypherResult<Option<QueryResult>> {
    if let Some(result) = bounded_distinct::try_execute(ex, clauses)? {
        return Ok(Some(result));
    }
    distinct_string_property_with_ids(ex, clauses, indexed_distinct_string_ids)
}

type DistinctStringIds =
    fn(&Executor, &Source, u8, StringField, bool, Option<usize>) -> CypherResult<Vec<StrId>>;

// Global row order, value deduplication, source provenance, sorting and LIMIT are
// shared with the retained raw-only oracle; only the per-source ID producer varies.
fn distinct_string_property_with_ids(
    ex: &Executor,
    clauses: &[Clause],
    ids_for: DistinctStringIds,
) -> CypherResult<Option<QueryResult>> {
    let patterns = match clauses.first() {
        Some(Clause::Match {
            patterns,
            optional: false,
            where_clause: None,
        }) => patterns,
        _ => return Ok(None),
    };
    if patterns.len() != 1 {
        return Ok(None);
    }
    let items = match clauses.get(1) {
        Some(Clause::Return {
            distinct: true,
            items: Some(items),
        }) if items.len() == 1 => items,
        _ => return Ok(None),
    };
    let variable = match single_node_variable(&patterns[0]) {
        Some(v) => v,
        None => return Ok(None),
    };
    let property = match &items[0].expr {
        Expr::Property { expr, key } => match expr.as_ref() {
            Expr::Variable(v) if *v == variable => key.clone(),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let tag = match resolve_node_class(&patterns[0].nodes[0].labels) {
        NodeClass::Tags(t) if t.len() == 1 => t[0],
        _ => return Ok(None),
    };
    if patterns[0].nodes[0]
        .labels
        .iter()
        .any(|label| !super::props::label_tags(label).is_some_and(|tags| tags.contains(&tag)))
    {
        return Ok(None);
    }
    let field = match raw_string_field(tag, &property) {
        Some(f) => f,
        None => return Ok(None),
    };
    let (order, limit) = trailing_order_and_limit(&clauses[2..]);
    let column = items[0]
        .alias
        .clone()
        .unwrap_or_else(|| to_cypher_string(&items[0].expr));
    // `ORDER BY n.value` after a DISTINCT projection does not sort: the projected row
    // has no `n` binding, so the sort key is null for every row and the stable sort
    // leaves scan order untouched. Only an alias names a real projected column, so
    // anything else is handed to the general pipeline, which reproduces that exactly.
    let sorted = match order {
        None => false,
        Some(o) => {
            let orders_by_alias = o.len() == 1
                && !o[0].descending
                && match (&o[0].expr, &items[0].alias) {
                    (Expr::Variable(v), Some(alias)) => v == alias,
                    _ => false,
                };
            if !orders_by_alias {
                return Ok(None);
            }
            true
        }
    };

    let mut rows: Vec<Row> = Vec::new();
    for s in &ex.sources {
        let graph = &s.graph;
        if !s.inventory(ex, Some(&[tag]))?.current_unique {
            return Ok(None);
        }
        let ids = ids_for(ex, s, tag, field, sorted, limit)?;
        for key in ids {
            let mut row = Row::new();
            row.insert(column.clone(), Value::str(graph.str(key)));
            if ex.cross {
                add_provenance_id(&mut row, s.id.clone());
            }
            rows.push(row);
        }
    }
    // Several sources produce several ordered runs, which must be merged and
    // re-deduped -- a value's later occurrences add their graph to the row kept.
    if ex.sources.len() > 1 {
        let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut merged: Vec<Row> = Vec::new();
        for r in rows {
            let key = match r.get(&column) {
                Some(Value::Str(s)) => s.to_string(),
                _ => String::new(),
            };
            match at.get(&key) {
                Some(&i) => merge_provenance(&mut merged[i], &r),
                None => {
                    at.insert(key, merged.len());
                    merged.push(r);
                }
            }
        }
        rows = merged;
        if sorted {
            rows.sort_by(|a, b| {
                let get = |r: &Row| match r.get(&column) {
                    Some(Value::Str(s)) => s.to_string(),
                    _ => String::new(),
                };
                graphite_storage::strings::java_cmp(&get(a), &get(b))
            });
        }
    }
    if let Some(l) = limit {
        rows.truncate(l);
    }
    Ok(Some(QueryResult {
        columns: vec![column],
        rows,
        compact: None,
        more: false,
    }))
}

/// Multi-source CallSite DISTINCT needs every source's distinct values, including
/// later contributions to already-selected rows' provenance. Enumerate complete
/// validated CSR groups, never limit the contributing graph set or posting runs.
fn indexed_distinct_string_ids(
    ex: &Executor,
    source: &Source,
    tag: u8,
    field: StringField,
    sorted: bool,
    limit: Option<usize>,
) -> CypherResult<Vec<StrId>> {
    let graph = &source.graph;
    if ex.sources.len() > 1 && tag == TAG_CALL_SITE_NODE {
        if let StringField::CallSite(property) = field {
            if let Some(counts) = validated_call_site_property_counts(ex, graph, property)? {
                let mut ids: Vec<_> = counts.into_keys().collect();
                if sorted {
                    ids.sort_unstable();
                }
                return Ok(ids);
            }
        }
    }
    raw_distinct_string_ids(ex, source, tag, field, sorted, limit)
}

/// The original DISTINCT per-source scan. Retain it verbatim for unproved,
/// non-CallSite and single-source queries, and as the complete-results oracle.
fn raw_distinct_string_ids(
    ex: &Executor,
    source: &Source,
    tag: u8,
    field: StringField,
    sorted: bool,
    limit: Option<usize>,
) -> CypherResult<Vec<StrId>> {
    let graph = &source.graph;
    let data = graph.nodedata();
    let mut seen: std::collections::HashSet<StrId> = std::collections::HashSet::new();
    let mut ids: Vec<StrId> = Vec::new();
    for &id in graph.ids_by_tag(tag) {
        ex.tick()?;
        let offset = source.checked_offset(ex, id)?;
        let key = read_string_field(data, offset, field);
        source.check_string(ex, id, key)?;
        if seen.insert(key) {
            ids.push(key);
            // Without ORDER BY, the first k distinct values in scan order suffice.
            if !sorted {
                if let Some(l) = limit {
                    if ids.len() >= l && ex.sources.len() == 1 {
                        break;
                    }
                }
            }
        }
    }
    if sorted {
        ids.sort_unstable();
    }
    Ok(ids)
}

/// Offset of a single-string-id property within a node record, when one exists.
///
/// Only fixed-layout records qualify: the id must sit at a constant offset with no
/// variable-length field in front of it.
pub(crate) fn raw_string_field(tag: u8, property: &str) -> Option<StringField> {
    use graphite_storage::node::*;
    let at = |i: usize| Some(StringField::Fixed(NODE_HEADER_BYTES + i * 4));
    match (tag, property) {
        (TAG_STRING_CONSTANT | TAG_CLASS_CONSTANT, "value") => at(0),
        (TAG_LOCAL_VARIABLE, "name") => at(0),
        (TAG_LOCAL_VARIABLE, "type") => at(1),
        (TAG_FIELD_NODE, "class") => at(0),
        (TAG_FIELD_NODE, "name") => at(1),
        (TAG_FIELD_NODE, "type") => at(2),
        (TAG_ANNOTATION_NODE, "name") => at(0),
        (TAG_ANNOTATION_NODE, "class") => at(1),
        (TAG_ANNOTATION_NODE, "member") => at(2),
        (TAG_RESOURCE_FILE_NODE, "path") => at(0),
        (TAG_RESOURCE_FILE_NODE, "source") => at(1),
        (TAG_RESOURCE_FILE_NODE, "format") => at(2),
        (TAG_CALL_SITE_NODE, p) => CALL_SITE_FIELDS
            .iter()
            .position(|f| *f == p)
            .map(StringField::CallSite),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum StringField {
    /// A string id at a constant byte offset from the record start.
    Fixed(usize),
    /// One of the four CallSite properties, which need the caller's arity to locate.
    CallSite(usize),
}

#[inline]
pub(crate) fn read_string_field(data: &[u8], offset: usize, field: StringField) -> StrId {
    match field {
        StringField::Fixed(delta) => {
            i32::from_be_bytes(data[offset + delta..offset + delta + 4].try_into().unwrap())
                as StrId
        }
        StringField::CallSite(i) => {
            let cs = read_call_site_strings(data, offset);
            [
                cs.caller_class,
                cs.caller_name,
                cs.callee_class,
                cs.callee_name,
            ][i]
        }
    }
}

/// A single unlabelled-or-labelled node pattern with no relationships.
fn single_node_variable(p: &Pattern) -> Option<String> {
    if !p.rels.is_empty() || p.nodes.len() != 1 || p.path_variable.is_some() {
        return None;
    }
    if !p.nodes[0].properties.is_empty() {
        return None;
    }
    p.nodes[0].variable.clone()
}

/// `MATCH` then `RETURN` at the head of the clause list.
#[allow(clippy::type_complexity)]
fn match_shape_prefix(clauses: &[Clause]) -> CypherResult<Option<(Vec<Pattern>, Vec<ReturnItem>)>> {
    let patterns = match clauses.first() {
        Some(Clause::Match {
            patterns,
            optional: false,
            where_clause: None,
        }) => patterns.clone(),
        _ => return Ok(None),
    };
    if patterns.len() != 1 {
        return Ok(None);
    }
    let items = match clauses.get(1) {
        Some(Clause::Return {
            distinct: false,
            items: Some(items),
        }) => items.clone(),
        _ => return Ok(None),
    };
    Ok(Some((patterns, items)))
}

/// Trailing `ORDER BY` and literal `LIMIT`, if the clause list ends with them.
fn trailing_order_and_limit(rest: &[Clause]) -> (Option<&[OrderItem]>, Option<usize>) {
    let mut i = 0;
    let mut order = None;
    if let Some(Clause::OrderBy(items)) = rest.first() {
        order = Some(items.as_slice());
        i += 1;
    }
    let mut limit = None;
    if let Some(Clause::Limit(Expr::Literal(crate::ast::Literal::Int(n)))) = rest.get(i) {
        if *n >= 0 {
            limit = Some(*n as usize);
        }
        i += 1;
    }
    if i != rest.len() {
        return (None, None);
    }
    (order, limit)
}

#[cfg(test)]
#[path = "grouped_count_tests.rs"]
mod grouped_count_tests;

#[cfg(test)]
#[path = "distinct_csr_tests.rs"]
mod distinct_csr_tests;
