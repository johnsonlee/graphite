use super::*;
use crate::ast::Clause;
use crate::engine::{CancelToken, Source};
use crate::eval::Evaluator;
use crate::materialize::materialize;
use crate::parser::parse;
use crate::CypherError;
use graphite_storage::node::{
    TAG_BOOLEAN_CONSTANT, TAG_CALL_SITE_NODE, TAG_COUNT, TAG_INT_CONSTANT,
};
use graphite_storage::Graph;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn fixture() -> Option<(PathBuf, Arc<Graph>)> {
    let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping real ID candidate tests");
        return None;
    };
    let path = PathBuf::from(dir);
    Some((path.clone(), Arc::new(Graph::load(&path).unwrap())))
}

fn plain_match_where(clauses: &[Clause]) -> (&[Pattern], &Expr) {
    let [Clause::Match {
        patterns,
        optional: false,
        where_clause: None,
    }, Clause::Where(predicate), tail @ ..] = clauses
    else {
        panic!("plain MATCH must parse as non-optional Match without inline predicate followed by a separate Where: {clauses:?}")
    };
    assert!(
        matches!(tail.first(), Some(Clause::Return { .. })),
        "RETURN must follow the standalone WHERE"
    );
    assert_eq!(
        clauses
            .iter()
            .filter(|clause| matches!(clause, Clause::Where(_)))
            .count(),
        1
    );
    (patterns, predicate)
}

fn eligible(query: &str, seed: &Row) -> Option<u32> {
    plan_for(query, seed).map(|(wanted, _, _)| wanted)
}

/// `(wanted, graph, tags)` of the plan a query gets, with or without a standalone WHERE.
fn plan_for(query: &str, seed: &Row) -> Option<(u32, Option<String>, Vec<u8>)> {
    let clauses = parse(query).unwrap();
    let (patterns, predicate) = match &clauses[..] {
        [Clause::Match {
            patterns,
            optional: false,
            where_clause: None,
        }, Clause::Where(predicate), ..] => (patterns.as_slice(), Some(predicate)),
        [Clause::Match {
            patterns,
            optional: false,
            where_clause: None,
        }, ..] => (patterns.as_slice(), None),
        other => panic!("plain MATCH expected: {other:?}"),
    };
    IdCandidatePlan::build(patterns, predicate, seed)
        .map(|plan| (plan.wanted, plan.graph.map(str::to_owned), plan.tags))
}

// `(predicate) = true` deliberately disables the exact-equality plan without changing
// values, short-circuit errors or provenance: the plan reads the top-level conjuncts,
// and the equality is now an operand of one. The old matcher remains the executor oracle.
fn compare_generic(ex: &Executor, query: &str, limit: Option<usize>) -> super::super::QueryResult {
    let clauses = parse(query).unwrap();
    let (_, original_predicate) = plain_match_where(&clauses);
    let mut generic = clauses.clone();
    let Clause::Where(clause) = &mut generic[1] else {
        panic!("standalone WHERE expected")
    };
    *clause = Expr::Comparison {
        op: CmpOp::Eq,
        left: Box::new(clause.clone()),
        right: Box::new(Expr::Literal(Literal::Bool(true))),
    };
    let (patterns, predicate) = plain_match_where(&generic);
    let Expr::Comparison {
        op: CmpOp::Eq,
        left,
        right,
    } = predicate
    else {
        panic!("oracle predicate must be an equality")
    };
    assert_eq!(left.as_ref(), original_predicate);
    assert_eq!(right.as_ref(), &Expr::Literal(Literal::Bool(true)));
    assert_eq!(generic[0], clauses[0]);
    assert_eq!(generic[2..], clauses[2..]);
    assert!(
        IdCandidatePlan::build(patterns, Some(predicate), &Row::new()).is_none(),
        "oracle must use the original generic candidate enumerator"
    );
    let actual = ex.execute_clauses(&clauses, limit).unwrap();
    let expected = ex.execute_clauses(&generic, limit).unwrap();
    assert_eq!(
        format!("{actual:?}"),
        format!("{expected:?}"),
        "complete typed rows, provenance and probe: {query}"
    );
    let bodies = |result: &super::super::QueryResult| {
        result
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|(key, value)| (key.clone(), materialize(value, ex)))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        bodies(&actual),
        bodies(&expected),
        "all materialized node fields: {query}"
    );
    actual
}

// `{id: k}` becomes `{id: k + 0}` on the anchoring node, which neither this plan nor
// the scan reads, so the generic matcher evaluates exactly the same constraint.
fn compare_map_generic(
    ex: &Executor,
    query: &str,
    limit: Option<usize>,
) -> super::super::QueryResult {
    let clauses = parse(query).unwrap();
    let mut generic = clauses.clone();
    let Clause::Match { patterns, .. } = &mut generic[0] else {
        panic!("MATCH expected")
    };
    for (key, value) in &mut patterns[0].nodes[0].properties {
        if key == "id" {
            *value = Expr::Binary {
                op: crate::ast::BinOp::Add,
                left: Box::new(value.clone()),
                right: Box::new(Expr::Literal(Literal::Int(0))),
            };
        }
    }
    let where_clause = match clauses.get(1) {
        Some(Clause::Where(w)) => Some(w),
        _ => None,
    };
    let Clause::Match { patterns, .. } = &clauses[0] else {
        panic!("MATCH expected")
    };
    assert!(IdCandidatePlan::build(patterns, where_clause, &Row::new()).is_some());
    let Clause::Match { patterns, .. } = &generic[0] else {
        panic!("MATCH expected")
    };
    assert!(
        IdCandidatePlan::build(patterns, where_clause, &Row::new()).is_none(),
        "oracle must use the original generic candidate enumerator"
    );
    let actual = ex.execute_clauses(&clauses, limit).unwrap();
    let expected = ex.execute_clauses(&generic, limit).unwrap();
    // A literal map may take the compact projection where the rewritten one does not:
    // compare the rows the two representations carry, in order, with their provenance.
    assert_eq!(
        flattened(&actual),
        flattened(&expected),
        "complete typed rows, provenance and probe: {query}"
    );
    actual
}

type Flat = (Vec<String>, Vec<(Vec<String>, Vec<String>)>, bool);

fn flattened(result: &super::super::QueryResult) -> Flat {
    let rows = match &result.compact {
        Some(compact) => compact
            .values
            .iter()
            .zip(&compact.graph_ids)
            .map(|(values, graph)| {
                (
                    values.iter().map(|v| format!("{v:?}")).collect(),
                    vec![graph.to_string()],
                )
            })
            .collect(),
        None => result
            .rows
            .iter()
            .map(|row| {
                (
                    result
                        .columns
                        .iter()
                        .map(|c| format!("{:?}", row[c.as_str()]))
                        .collect(),
                    super::super::QueryResult::graph_ids(row),
                )
            })
            .collect(),
    };
    (result.columns.clone(), rows, result.more)
}

fn multi(graph: Arc<Graph>) -> Executor {
    Executor::new(
        vec![
            Source {
                id: Arc::from("a"),
                graph: graph.clone(),
            },
            Source {
                id: Arc::from("z"),
                graph,
            },
        ],
        true,
    )
    .with_probe()
    .with_compact()
}

#[test]
fn id_candidates_accept_only_exact_literal_function_equality() {
    let clauses = parse("MATCH (n) WHERE id(n) = 4101 RETURN n").unwrap();
    let (patterns, predicate) = plain_match_where(&clauses);
    assert_eq!(patterns.len(), 1);
    assert_eq!(patterns[0].nodes[0].variable.as_deref(), Some("n"));
    assert_eq!(
        predicate,
        &Expr::Comparison {
            op: CmpOp::Eq,
            left: Box::new(Expr::FunctionCall {
                name: "id".into(),
                distinct: false,
                args: vec![Expr::Variable("n".into())]
            }),
            right: Box::new(Expr::Literal(Literal::Int(4101))),
        }
    );
    for (predicate, wanted) in [
        ("id(n) = 0", 0),
        ("4294967295 = ID(n)", u32::MAX),
        ("id(n) = 4101", 4101),
    ] {
        assert_eq!(
            eligible(
                &format!("MATCH (n) WHERE {predicate} RETURN n"),
                &Row::new()
            ),
            Some(wanted)
        );
    }
    // A top-level conjunct holds on every row: the equality may be one of several.
    for predicate in [
        "id(n) = 1 AND true",
        "true AND id(n) = 1",
        "n.id = 1",
        "1 = n.id",
        "n.id = 1 AND n.graphId = 'g' AND unknown()",
    ] {
        assert_eq!(
            eligible(
                &format!("MATCH (n) WHERE {predicate} RETURN n"),
                &Row::new()
            ),
            Some(1),
            "{predicate}"
        );
    }
    for predicate in [
        "id(n) = -1",
        "id(n) = 4294967296",
        "id(n) = 1.0",
        "id(n) = '1'",
        "id(n) = $id",
        "id(n, unknown()) = 1",
        "id(DISTINCT n) = 1",
        "id(n) = 1 OR true",
        "(id(n) = 1) = true",
        "id(other) = 1",
        "id(n) <> 1",
        "n.ID = 1",
        "other.id = 1",
        "n.id = 1 + 0",
    ] {
        assert_eq!(
            eligible(
                &format!("MATCH (n) WHERE {predicate} RETURN n"),
                &Row::new()
            ),
            None,
            "{predicate}"
        );
    }
    // Labels, maps, paths, relationships and further patterns are matched from the
    // node the id names; only the first node of the first pattern anchors.
    for pattern in [
        "(n:CallSite)",
        "(n {id: 1})",
        "p = (n)",
        "(n)-[]->(m)",
        "(n)-[*1..3]-(m {id: 2})",
        "(n), (m)",
        "(n), (m {id: 2})",
    ] {
        assert_eq!(
            eligible(
                &format!("MATCH {pattern} WHERE id(n) = 1 RETURN n"),
                &Row::new()
            ),
            Some(1),
            "{pattern}"
        );
    }
    for pattern in [
        "(n:Method)",
        "(n:NoSuchLabel)",
        "(m)-[]->(n)",
        "(m), (n)",
        "()-[]->(n)",
    ] {
        assert_eq!(
            eligible(
                &format!("MATCH {pattern} WHERE id(n) = 1 RETURN n"),
                &Row::new()
            ),
            None,
            "{pattern}"
        );
    }
    // Another first node anchors on its own map, whatever the clause says of `n`.
    assert_eq!(
        eligible(
            "MATCH (m {id: 3})-[]->(n) WHERE id(n) = 1 RETURN n",
            &Row::new()
        ),
        Some(3)
    );
    // The map's id is read first; the clause's must hold too, so no row can match.
    assert_eq!(
        eligible("MATCH (n {id: 2}) WHERE id(n) = 1 RETURN n", &Row::new()),
        Some(2)
    );
    let mut seed = Row::new();
    seed.insert("earlier".into(), Value::Int(1));
    assert_eq!(eligible("MATCH (n) WHERE id(n) = 1 RETURN n", &seed), None);
}

#[test]
fn id_candidates_read_the_property_map_and_the_pinned_graph() {
    let all: Vec<u8> = (0..TAG_COUNT as u8).collect();
    let call_sites = crate::engine::props::label_tags("CallSite").unwrap();
    for (query, expected) in [
        ("MATCH (n {id: 7}) RETURN n", Some((7, None, all.clone()))),
        (
            "MATCH (n {graphId: 'g', id: 7})-[r]-(m) RETURN type(r), m.id LIMIT 50",
            Some((7, Some("g".to_owned()), all.clone())),
        ),
        (
            "MATCH (n:CallSite {id: 7, graphId: 'g'}) RETURN n",
            Some((7, Some("g".to_owned()), call_sites.clone())),
        ),
        (
            "MATCH (n {id: 7}) WHERE n.graphId = 'g' RETURN n",
            Some((7, Some("g".to_owned()), all.clone())),
        ),
        (
            "MATCH (n {graphId: 'g'}) WHERE id(n) = 7 RETURN n",
            Some((7, Some("g".to_owned()), all.clone())),
        ),
        (
            "MATCH (n {graphId: 'g'}) WHERE 'h' = n.graphId AND n.id = 7 RETURN n",
            Some((7, Some("g".to_owned()), all.clone())),
        ),
        // The parser keeps a repeated key's last value, as a map literal does.
        (
            "MATCH (n {id: 7, id: 8}) RETURN n",
            Some((8, None, all.clone())),
        ),
        ("MATCH (n {id: 7.0}) RETURN n", None),
        ("MATCH (n {id: -1}) RETURN n", None),
        ("MATCH (n {id: 4294967296}) RETURN n", None),
        ("MATCH (n {id: $id}) RETURN n", None),
        ("MATCH (n {id: 7 + 0}) RETURN n", None),
        ("MATCH (n {graphId: 'g'}) RETURN n", None),
        (
            "MATCH (n {graphId: 7, id: 7}) RETURN n",
            Some((7, None, all.clone())),
        ),
        ("MATCH ({id: 7}) RETURN 1", None),
        ("MATCH (n:Method {id: 7}) RETURN n", None),
        ("MATCH (n:NoSuchLabel {id: 7}) RETURN n", None),
    ] {
        assert_eq!(plan_for(query, &Row::new()), expected, "{query}");
    }
}

#[test]
fn id_candidates_real_multigraph_rows_provenance_and_probe_match_generic() {
    let Some((_, graph)) = fixture() else { return };
    let wanted = graph.ids_by_tag(TAG_CALL_SITE_NODE)[0];
    let ex = multi(graph);
    for predicate in [format!("id(n) = {wanted}"), format!("{wanted} = id(n)")] {
        for suffix in [
            "RETURN n",
            "RETURN DISTINCT n",
            "RETURN n, n.graphId, id(n)",
            "RETURN n SKIP 1 LIMIT 1",
            "RETURN n LIMIT 0",
            "RETURN n LIMIT 1",
        ] {
            compare_generic(&ex, &format!("MATCH (n) WHERE {predicate} {suffix}"), None);
        }
    }
    let query = format!("MATCH (n) WHERE id(n) = {wanted} RETURN n");
    let full = compare_generic(&ex, &query, None);
    assert_eq!(full.rows.len(), 2);
    assert!(!full.more);
    for (source, row) in full.rows.iter().enumerate() {
        assert!(
            matches!(row["n"], Value::Node(NodeRef { source: s, id }) if s == source as SourceIdx && id == wanted)
        );
        let body = materialize(&row["n"], &ex);
        let gid = if source == 0 { "a" } else { "z" };
        assert_eq!(body["graphId"], gid);
        assert_eq!(body["elementId"], format!("{gid}:{wanted}"));
        assert_eq!(body["qualifiedId"], format!("{gid}:{wanted}"));
        assert_eq!(
            row[super::super::INTERNAL_PROVENANCE_KEY]
                .as_list()
                .unwrap()[0]
                .as_str(),
            Some(gid)
        );
    }
    let limited = compare_generic(&ex, &query, Some(1));
    assert_eq!(limited.rows.len(), 1);
    assert!(limited.more); // HTTP total is therefore {value:2, relation:"gte"}.
    let empty = compare_generic(&ex, &query, Some(0));
    assert!(empty.rows.is_empty());
    assert!(empty.more);
}

struct Variant(PathBuf);
impl Drop for Variant {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn variant(dir: &Path, lists: &[(u8, Vec<u32>)]) -> (Variant, Arc<Graph>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let variant = Variant(std::env::temp_dir().join(format!(
        "graphite-id-filter-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    std::fs::create_dir(&variant.0).unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        // A copy that rewrites a file is a graph written before manifests.
        if entry.file_type().unwrap().is_file() && entry.file_name() != "graph.manifest" {
            std::fs::copy(entry.path(), variant.0.join(entry.file_name())).unwrap();
        }
    }
    let original = std::fs::read(dir.join("graph.typeindex")).unwrap();
    let mut bytes = original[..4].to_vec();
    bytes.extend_from_slice(&(lists.len() as i32).to_be_bytes());
    let mut offset = 8 + lists.len() * 13;
    for (tag, ids) in lists {
        bytes.push(*tag);
        bytes.extend_from_slice(&(ids.len() as i32).to_be_bytes());
        bytes.extend_from_slice(&(offset as i64).to_be_bytes());
        offset += ids.len() * 4;
    }
    for (_, ids) in lists {
        for id in ids {
            bytes.extend_from_slice(&id.to_be_bytes());
        }
    }
    std::fs::write(variant.0.join("graph.typeindex"), bytes).unwrap();
    let graph = Arc::new(Graph::load(&variant.0).unwrap());
    (variant, graph)
}

#[test]
fn id_candidates_preserve_unsorted_duplicates_phantoms_and_omissions() {
    let Some((dir, original)) = fixture() else {
        return;
    };
    let wanted = original.ids_by_tag(TAG_CALL_SITE_NODE)[0];
    assert!(wanted < u32::MAX - 2);
    let lists = [
        (
            TAG_INT_CONSTANT,
            vec![wanted + 2, wanted, u32::MAX, wanted, 0],
        ),
        (
            TAG_BOOLEAN_CONSTANT,
            vec![wanted, wanted + 1, u32::MAX, wanted],
        ),
    ];
    let (_copy, graph) = variant(&dir, &lists);
    let ex = multi(graph);
    for (id, per_graph) in [(wanted, 4), (u32::MAX, 2)] {
        let query = format!("MATCH (n) WHERE id(n) = {id} RETURN n");
        let full = compare_generic(&ex, &query, None);
        assert_eq!(full.rows.len(), per_graph * 2);
        for limit in [0, 1, per_graph, per_graph + 1] {
            compare_generic(&ex, &query, Some(limit));
        }
    }
    // The property map and `n.id` read the record: a phantom has none, so neither
    // matches it, planned or walked, and projecting its id gives null either way.
    // (`MATCH (n {id: k}) RETURN n.id` alone is the scan's compact projection, which
    // reads the id raw off the type index and is not this plan's.)
    for id in [wanted, u32::MAX] {
        compare_map_generic(&ex, &format!("MATCH (n {{id: {id}}}) RETURN n"), None);
        compare_map_generic(
            &ex,
            &format!("MATCH (n {{id: {id}}})-[r]-(m) RETURN n.id, m.id"),
            None,
        );
        compare_map_generic(
            &ex,
            &format!("MATCH (n {{id: {id}}}), (m) RETURN n.id LIMIT 3"),
            None,
        );
        compare_generic(&ex, &format!("MATCH (n) WHERE n.id = {id} RETURN n"), None);
        compare_generic(
            &ex,
            &format!("MATCH (n) WHERE id(n) = {id} RETURN n.id, n.graphId"),
            None,
        );
    }
    assert!(ex
        .execute(&format!("MATCH (n {{id: {}}}) RETURN n", u32::MAX), None)
        .unwrap()
        .rows
        .is_empty());
    let projected = ex
        .execute(
            &format!("MATCH (n) WHERE id(n) = {} RETURN n.id", u32::MAX),
            None,
        )
        .unwrap();
    assert_eq!(projected.rows.len(), 4);
    assert!(projected
        .rows
        .iter()
        .all(|row| matches!(row["n.id"], Value::Null)));
    let omitted = (0..original.node_capacity() as u32)
        .find(|id| original.has_node(*id) && lists.iter().all(|(_, ids)| !ids.contains(id)))
        .unwrap();
    let missing = compare_generic(
        &ex,
        &format!("MATCH (n) WHERE id(n) = {omitted} RETURN n"),
        None,
    );
    assert!(missing.rows.is_empty());
    assert!(!missing.more);
    let mixed = Executor::new(
        vec![
            Source {
                id: Arc::from("a"),
                graph: ex.sources[0].graph.clone(),
            },
            Source {
                id: Arc::from("z"),
                graph: original,
            },
        ],
        true,
    )
    .with_probe();
    let one = compare_generic(
        &mixed,
        &format!("MATCH (n) WHERE id(n) = {omitted} RETURN n"),
        None,
    );
    assert_eq!(one.rows.len(), 1);
    assert!(matches!(one.rows[0]["n"], Value::Node(NodeRef { source: 1, id }) if id == omitted));
}

#[test]
fn id_candidates_filter_before_row_construction_and_keep_polling_and_stop() {
    let Some((dir, original)) = fixture() else {
        return;
    };
    let wanted = original.ids_by_tag(TAG_CALL_SITE_NODE)[0];
    let (_copy, graph) = variant(
        &dir,
        &[(
            TAG_INT_CONSTANT,
            vec![wanted + 1, wanted, wanted + 2, wanted],
        )],
    );
    let ex = multi(graph);
    let plan = IdCandidatePlan {
        wanted,
        graph: None,
        tags: (0..TAG_COUNT as u8).collect(),
    };
    let mut row_constructor_inputs = Vec::new();
    assert!(plan
        .candidates(&ex, &mut |source, id| {
            row_constructor_inputs.push((source, id));
            Ok(true)
        })
        .unwrap());
    assert_eq!(
        row_constructor_inputs,
        [(0, wanted), (0, wanted), (1, wanted), (1, wanted)]
    );
    assert_eq!(
        ex.poll.load(Ordering::Relaxed),
        8,
        "every ID is polled, including all four rejected candidates"
    );
    let before = ex.poll.load(Ordering::Relaxed);
    let mut emitted = 0;
    let ev = Evaluator::new(&ex, &ex.params);
    let matcher = Matcher { ex: &ex, ev: &ev };
    let patterns = match parse("MATCH (n) RETURN n").unwrap().remove(0) {
        Clause::Match { patterns, .. } => patterns,
        other => panic!("{other:?}"),
    };
    assert!(!plan
        .run(&ex, &matcher, &patterns, &mut |_| {
            emitted += 1;
            Ok(false)
        })
        .unwrap());
    assert_eq!(emitted, 1);
    assert_eq!(
        ex.poll.load(Ordering::Relaxed) - before,
        2,
        "downstream stop prevents further work"
    );
    let mid = multi(ex.sources[0].graph.clone());
    let mut seen = Vec::new();
    assert_eq!(
        plan.candidates(&mid, &mut |source, id| {
            seen.push((source, id));
            mid.cancel.cancel();
            Ok(true)
        }),
        Err(CypherError::Cancelled)
    );
    assert!(!seen.is_empty());
    assert!(
        seen.iter().all(|(source, _)| *source == 0),
        "the next graph checks cancellation before emitting"
    );
    ex.cancel.cancel();
    assert_eq!(
        plan.candidates(&ex, &mut |_, _| panic!("cancelled before candidates")),
        Err(CypherError::Cancelled)
    );
    // A pinned graph: the other source is not walked at all across graphs, and is
    // walked as usual when the executor holds one graph without a graphId.
    let pinned = IdCandidatePlan {
        wanted,
        graph: Some("z"),
        tags: vec![TAG_INT_CONSTANT],
    };
    let cross = multi(mid.sources[0].graph.clone());
    let mut seen = Vec::new();
    assert!(pinned
        .candidates(&cross, &mut |source, id| {
            seen.push((source, id));
            Ok(true)
        })
        .unwrap());
    assert_eq!(seen, [(1, wanted), (1, wanted)]);
    assert_eq!(cross.poll.load(Ordering::Relaxed), 4);
    let single = Executor::new(
        vec![Source {
            id: Arc::from("a"),
            graph: cross.sources[0].graph.clone(),
        }],
        false,
    );
    let mut seen = Vec::new();
    assert!(pinned
        .candidates(&single, &mut |source, id| {
            seen.push((source, id));
            Ok(true)
        })
        .unwrap());
    assert_eq!(seen, [(0, wanted), (0, wanted)]);
}

#[test]
fn id_candidates_fallback_errors_parameters_and_deadline_remain_observable() {
    let Some((_, graph)) = fixture() else { return };
    let wanted = graph.ids_by_tag(TAG_CALL_SITE_NODE)[0];
    let ex = multi(graph.clone()).with_params(
        [
            ("id".into(), Value::Int(wanted as i64)),
            ("step".into(), Value::Int(0)),
        ]
        .into(),
    );
    for predicate in [
        format!("id(n) = {wanted}.0"),
        "id(n) = $id".into(),
        "id(n) = -1".into(),
        format!("id(DISTINCT n) = {wanted}"),
        format!("id(n) = {wanted} OR false"),
    ] {
        compare_generic(&ex, &format!("MATCH (n) WHERE {predicate} RETURN n"), None);
    }
    for query in [
        format!("MATCH (n) WHERE id(head(range(0, 1, $step))) = {wanted} RETURN n"),
        format!("MATCH (n) WHERE id(n) = {wanted} AND size(range(0, 1, $step)) > 0 RETURN n"),
        format!("MATCH (n) WHERE id(n) = {wanted} RETURN head(range(0, 1, $step))"),
    ] {
        assert_eq!(
            ex.execute(&query, None).unwrap_err(),
            CypherError::Runtime("Step cannot be zero in range()".into()),
            "{query}"
        );
    }
    let standard = multi(graph.clone()).with_dialect(crate::CypherDialect::OpenCypherM23);
    for (expression, expected) in [
        ("id(n, unknown())", "InvalidNumberOfArguments"),
        ("unknown()", "UnknownFunction"),
    ] {
        let query = format!("MATCH (n) WHERE id(n) = {wanted} RETURN {expression}");
        let error = standard
            .execute(&query, None)
            .unwrap_err()
            .diagnostic()
            .unwrap();
        assert_eq!(
            (error.error_type, error.phase, error.detail),
            ("SyntaxError", "compile time", expected)
        );
    }
    let cancel = CancelToken::new();
    cancel.timeout(7);
    let timed = multi(graph).with_cancel(cancel);
    assert!(matches!(
        timed.execute(&format!("MATCH (n) WHERE id(n) = {wanted} RETURN n"), None),
        Err(CypherError::Timeout(7))
    ));
}

#[test]
fn id_candidates_expand_the_node_the_explorer_names() {
    let Some((_, graph)) = fixture() else { return };
    let wanted = graph.ids_by_tag(TAG_CALL_SITE_NODE)[0];
    let ex = multi(graph.clone());
    // The Explorer's neighbourhood request: the one node, both directions, a LIMIT.
    let explorer = format!(
        "MATCH (n {{graphId: 'z', id: {wanted}}})-[r]-(m) \
         RETURN type(r), m.graphId, m.id, m.type, m.path, m.class, m.name, m.value LIMIT 50"
    );
    let before = ex.poll.load(Ordering::Relaxed);
    let rows = ex.execute(&explorer, None).unwrap();
    let planned = ex.poll.load(Ordering::Relaxed) - before;
    assert!(!rows.rows.is_empty());
    assert!(rows
        .rows
        .iter()
        .all(|row| matches!(&row["m.graphId"], Value::Str(g) if &**g == "z")));
    let result = compare_map_generic(&ex, &explorer, None);
    assert_eq!(format!("{result:?}"), format!("{rows:?}"));
    let generic = ex.poll.load(Ordering::Relaxed) - before - planned;
    assert!(
        planned * 2 < generic,
        "the pinned graph alone is walked: {planned} ticks against {generic}"
    );
    for query in [
        format!("MATCH (n {{id: {wanted}}})-[r]-(m) RETURN n, type(r), m"),
        format!("MATCH (n:CallSite {{id: {wanted}}})-[r]->(m) RETURN n, r, m"),
        format!("MATCH (n:CallSite {{id: {wanted}, graphId: 'a'}})<-[r]-(m) RETURN m.id"),
        format!("MATCH p = (n {{id: {wanted}}})-[r:DATAFLOW]-(m) RETURN p"),
        format!("MATCH (n {{id: {wanted}}})-[*1..2]-(m) RETURN DISTINCT m.id ORDER BY m.id"),
        format!("MATCH (n {{id: {wanted}}})-[r]-(m) WHERE n.graphId = 'a' AND m.id <> {wanted} RETURN r"),
        format!("MATCH (n {{id: {wanted}}}), (m {{id: {wanted}}}) RETURN n, m"),
        format!("MATCH (n {{id: {wanted}}}) RETURN n"),
        format!("MATCH (n {{id: {wanted}, graphId: 'nowhere'}}) RETURN n"),
        format!("MATCH (n {{id: {wanted}}})-[r]-(m) RETURN count(*)"),
    ] {
        compare_map_generic(&ex, &query, None);
        compare_map_generic(&ex, &query, Some(1));
    }
    // Alone, a graph has no graphId: the map's cannot hold, pinned or not.
    let single = Executor::new(
        vec![Source {
            id: Arc::from("a"),
            graph,
        }],
        false,
    )
    .with_probe();
    for g in ["a", "z"] {
        let query = format!("MATCH (n {{graphId: '{g}', id: {wanted}}})-[r]-(m) RETURN m.id");
        assert!(compare_map_generic(&single, &query, None).rows.is_empty());
    }
    let unpinned = format!("MATCH (n {{id: {wanted}}})-[r]-(m) RETURN m.id");
    assert!(!compare_map_generic(&single, &unpinned, None)
        .rows
        .is_empty());
}

#[test]
fn strict_type_order_distinguishes_duplicate_runs_from_inversions() {
    let Some((dir, _)) = fixture() else {
        return;
    };
    for (ids, sorted, strict) in [
        (vec![], true, true),
        (vec![u32::MAX], true, true),
        (vec![0, 1, u32::MAX], true, true),
        (vec![0, 1, 1], true, false),
        (vec![1, 0, 1], false, false),
        (vec![1, 1, 0], false, false),
    ] {
        let (_copy, graph) = variant(&dir, &[(TAG_INT_CONSTANT, ids.clone())]);
        assert_eq!(graph.ids_by_tag(TAG_INT_CONSTANT), ids);
        assert_eq!(graph.ids_by_tag_sorted(TAG_INT_CONSTANT), sorted);
        assert_eq!(
            graph.ids_by_tag_strictly_increasing(TAG_INT_CONSTANT),
            strict
        );
        assert!(graph.ids_by_tag_strictly_increasing(TAG_BOOLEAN_CONSTANT));
        assert!(graph.ids_by_tag_strictly_increasing(u8::MAX));
    }
    let (_copy, graph) = variant(
        &dir,
        &[
            (TAG_INT_CONSTANT, vec![2, 1]),
            (TAG_INT_CONSTANT, vec![1, 2]),
        ],
    );
    assert_eq!(graph.ids_by_tag(TAG_INT_CONSTANT), &[1, 2]);
    assert!(!graph.ids_by_tag_sorted(TAG_INT_CONSTANT));
    assert!(graph.ids_by_tag_strictly_increasing(TAG_INT_CONSTANT));
}

#[test]
fn id_candidates_search_sorted_lists_and_walk_unsorted_ones() {
    let Some((dir, original)) = fixture() else {
        return;
    };
    // A built graph writes every type list in id order, and the plan then probes each
    // list instead of walking it: two sources, one tick per non-empty list plus one
    // per hit.
    assert!((0..TAG_COUNT as u8).all(|tag| original.ids_by_tag_sorted(tag)));
    let wanted = original.ids_by_tag(TAG_CALL_SITE_NODE)[0];
    let ex = multi(original.clone());
    let rows = compare_generic(
        &ex,
        &format!("MATCH (n) WHERE id(n) = {wanted} RETURN n"),
        None,
    );
    assert_eq!(rows.rows.len(), 2);
    let plan = IdCandidatePlan {
        wanted,
        graph: None,
        tags: (0..TAG_COUNT as u8).collect(),
    };
    let probed = multi(original.clone());
    let mut seen = Vec::new();
    assert!(plan
        .candidates(&probed, &mut |source, id| {
            seen.push((source, id));
            Ok(true)
        })
        .unwrap());
    assert_eq!(seen, [(0, wanted), (1, wanted)]);
    let lists = (0..TAG_COUNT as u8)
        .filter(|&tag| !original.ids_by_tag(tag).is_empty())
        .count() as u64;
    assert!(lists > 1 && original.node_count() as u64 > 100 * lists);
    assert_eq!(probed.poll.load(Ordering::Relaxed), 2 * (lists + 1));
    // Sorted lists with duplicates and a phantom: the search finds the whole run, so
    // the domain is the walk's.
    let (_sorted, graph) = variant(
        &dir,
        &[
            (TAG_INT_CONSTANT, vec![0, wanted, wanted, u32::MAX]),
            (TAG_BOOLEAN_CONSTANT, vec![wanted, u32::MAX, u32::MAX]),
        ],
    );
    assert!(graph.ids_by_tag_sorted(TAG_INT_CONSTANT));
    assert!(graph.ids_by_tag_sorted(TAG_BOOLEAN_CONSTANT));
    assert!(
        graph.ids_by_tag_sorted(TAG_CALL_SITE_NODE),
        "an empty list is sorted"
    );
    let ex = multi(graph);
    for (id, per_graph) in [(wanted, 3), (u32::MAX, 3), (0, 1), (wanted + 1, 0)] {
        let query = format!("MATCH (n) WHERE id(n) = {id} RETURN n");
        assert_eq!(compare_generic(&ex, &query, None).rows.len(), per_graph * 2);
        for limit in [0, 1, per_graph, per_graph + 1] {
            compare_generic(&ex, &query, Some(limit));
        }
        compare_map_generic(&ex, &format!("MATCH (n {{id: {id}}}) RETURN n"), None);
    }
    // One list out of order is walked; the others are still searched.
    let (_mixed, graph) = variant(
        &dir,
        &[
            (TAG_INT_CONSTANT, vec![wanted, 0, wanted]),
            (TAG_BOOLEAN_CONSTANT, vec![0, wanted, u32::MAX]),
        ],
    );
    assert!(!graph.ids_by_tag_sorted(TAG_INT_CONSTANT));
    assert!(graph.ids_by_tag_sorted(TAG_BOOLEAN_CONSTANT));
    let ex = multi(graph);
    let query = format!("MATCH (n) WHERE id(n) = {wanted} RETURN n");
    assert_eq!(compare_generic(&ex, &query, None).rows.len(), 6);
    let probed = multi(ex.sources[0].graph.clone());
    let plan = IdCandidatePlan {
        wanted,
        graph: Some("a"),
        tags: vec![TAG_INT_CONSTANT, TAG_BOOLEAN_CONSTANT],
    };
    let mut seen = Vec::new();
    assert!(plan
        .candidates(&probed, &mut |source, id| {
            seen.push((source, id));
            Ok(true)
        })
        .unwrap());
    assert_eq!(seen, [(0, wanted), (0, wanted), (0, wanted)]);
    assert_eq!(
        probed.poll.load(Ordering::Relaxed),
        3 + 2,
        "three ticks walking the unsorted list, one probing the sorted one plus its hit"
    );
}
