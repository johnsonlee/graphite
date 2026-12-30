//! Synthetic states are correctness checks only; persisted fixture parity exercises traversal.
use super::*;
use crate::engine::{CancelToken, Source};
use crate::parser::parse;
use crate::CypherDialect;

const QUERY: &str = "MATCH (a:CallSite)-[:DATAFLOW]->(b) WITH a.graphId AS graph, a AS source, count(*) AS degree RETURN graph, degree, count(*) AS sources ORDER BY graph, degree LIMIT 100";

fn original<T>(run: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            DISABLED.with(|flag| flag.set(self.0));
        }
    }
    let _reset = Reset(DISABLED.with(|flag| flag.replace(true)));
    run()
}

fn admits(ex: &Executor, query: &str, seeds: &[Row]) -> bool {
    let clauses = parse(query).unwrap();
    let Clause::Match { patterns, .. } = &clauses[0] else {
        panic!("match")
    };
    let Some((shape, _, _)) = FusedShape::detect_with(&clauses) else {
        return false;
    };
    DegreeGroups::build(ex, shape.items.as_deref().unwrap(), &shape, patterns, seeds).is_some()
}

#[test]
fn degree_shape_declines_unproved_aggregate_binding_filter_and_budget() {
    let ex = Executor::new(vec![], true);
    assert!(admits(&ex, QUERY, &[Row::new()]));
    for query in [
        QUERY.replace("count(*) AS degree", "count(b) AS degree"),
        QUERY.replace("a.graphId", "b.graphId"),
        QUERY.replace("a AS source", "b AS source"),
        QUERY.replace("(b)", "(a)"),
        QUERY.replace(":DATAFLOW", ":CALL"),
        QUERY.replace("[:DATAFLOW]", "[r:DATAFLOW]"),
        QUERY.replace("[:DATAFLOW]", "[:DATAFLOW*1..2]"),
        QUERY.replace("WITH a.graphId", "WHERE a.id > 0 WITH a.graphId"),
        QUERY.replace("a AS source", "a AS graph"),
    ] {
        assert!(!admits(&ex, &query, &[Row::new()]), "{query}");
    }
    assert!(!admits(
        &ex,
        QUERY,
        &[Row::from([("x".into(), Value::Int(1))])]
    ));
    let parent = CancelToken::child_with_limits(CancelToken::new(), 60_000, 100);
    let ex = ex.with_cancel(Arc::new(CancelToken {
        parent: Some(parent),
        ..CancelToken::default()
    }));
    assert!(!admits(&ex, QUERY, &[Row::new()]));
}

#[test]
fn degree_states_keep_node_identity_order_counts_and_provenance() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(QUERY).unwrap();
    let Clause::Match { patterns, .. } = &clauses[0] else {
        unreachable!()
    };
    let (shape, _, _) = FusedShape::detect_with(&clauses).unwrap();
    let mut groups = DegreeGroups::build(
        &ex,
        shape.items.as_deref().unwrap(),
        &shape,
        patterns,
        &[Row::new()],
    )
    .unwrap();
    for (source, count) in [(1, 3), (0, 2)] {
        let mut provenance = Row::new();
        add_provenance_id(&mut provenance, Arc::from("same-external-id"));
        let mut state = DeferredCount::default();
        state.add(count);
        groups.groups.insert(
            NodeRef { source, id: 7 },
            DegreeGroup {
                graph: Value::str("same-external-id"),
                count: state,
                provenance: provenance.swap_remove(INTERNAL_PROVENANCE_KEY),
            },
        );
    }
    let (columns, rows) = groups.finish(&ex).unwrap();
    assert_eq!(columns, ["graph", "source", "degree"]);
    assert_eq!(rows.len(), 2);
    for (row, (source, count)) in rows.iter().zip([(1, 3), (0, 2)]) {
        assert!(
            matches!(row["source"], Value::Node(node) if node.source == source && node.id == 7)
        );
        assert!(matches!(row["degree"], Value::Int(value) if value == count));
        assert_eq!(QueryResult::graph_ids(row), ["same-external-id"]);
    }
}

#[test]
fn call_site_histogram_ticks_during_both_degree_passes() {
    let clauses = parse(QUERY).unwrap();
    let Clause::Match { patterns, .. } = &clauses[0] else {
        unreachable!()
    };
    let Clause::Return {
        items: Some(items), ..
    } = &clauses[2]
    else {
        unreachable!()
    };
    let (shape, _, _) = FusedShape::detect_with(&clauses).unwrap();
    // 1,536 distinct sources share a degree. The first tick boundary is
    // inside WITH finalization, the second inside the single RETURN group.
    for tick in [1024, 2048] {
        let mut ex = Executor::new(vec![], true);
        ex.cancel_at_tick = Some(tick);
        let mut groups = DegreeGroups::build(
            &ex,
            shape.items.as_deref().unwrap(),
            &shape,
            patterns,
            &[Row::new()],
        )
        .unwrap();
        for id in 0..1536 {
            let mut count = DeferredCount::default();
            count.add(1);
            groups.groups.insert(
                NodeRef { source: 0, id },
                DegreeGroup {
                    graph: Value::str("graph"),
                    count,
                    provenance: None,
                },
            );
        }
        let result = groups.project(&ex, &Evaluator::new(&ex, &ex.params), items, None);
        assert!(matches!(result, Err(CypherError::Cancelled)), "tick {tick}");
    }
}

#[test]
fn degree_finalization_retains_overflow_and_cancellation_boundaries() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(QUERY).unwrap();
    let Clause::Match { patterns, .. } = &clauses[0] else {
        unreachable!()
    };
    let (shape, _, _) = FusedShape::detect_with(&clauses).unwrap();
    let make = || {
        let mut groups = DegreeGroups::build(
            &ex,
            shape.items.as_deref().unwrap(),
            &shape,
            patterns,
            &[Row::new()],
        )
        .unwrap();
        let mut count = DeferredCount::default();
        count.add(i64::MAX);
        count.add(1);
        groups.groups.insert(
            NodeRef { source: 0, id: 1 },
            DegreeGroup {
                graph: Value::Null,
                count,
                provenance: None,
            },
        );
        groups
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make().finish(&ex)));
    if cfg!(debug_assertions) {
        assert!(result.is_err());
    } else {
        assert!(matches!(
            result.unwrap().unwrap().1[0]["degree"],
            Value::Int(i64::MIN)
        ));
    }
    let Clause::Return {
        items: Some(items), ..
    } = &clauses[2]
    else {
        panic!("return")
    };
    let histogram =
        |ex: &Executor| make().project(ex, &Evaluator::new(ex, &ex.params), items, None);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| histogram(&ex)));
    if cfg!(debug_assertions) {
        assert!(result.is_err());
    } else {
        assert!(matches!(
            result.unwrap().unwrap().1[0]["degree"],
            Value::Int(i64::MIN)
        ));
    }
    let cancel = CancelToken::new();
    cancel.cancel();
    let cancelled = Executor::new(vec![], true).with_cancel(cancel);
    assert!(matches!(histogram(&cancelled), Err(CypherError::Cancelled)));
    assert!(matches!(
        make().finish(&cancelled),
        Err(CypherError::Cancelled)
    ));
}

#[test]
fn native_multi_source_degree_histogram_matches_retained_streaming() {
    let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none());
        return;
    };
    let graph = Arc::new(graphite_storage::Graph::load(std::path::Path::new(&path)).unwrap());
    let peak = graph
        .ids_by_tag(graphite_storage::node::TAG_STRING_CONSTANT)
        .iter()
        .map(|&id| {
            graph
                .outgoing(id)
                .filter(|edge| edge.family() == graphite_storage::EdgeFamily::DataFlow)
                .count()
        })
        .max()
        .unwrap();
    assert!(peak > 0);
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        for cross in [false, true] {
            let sources = ["z", "a"]
                .into_iter()
                .map(|id| Source {
                    id: Arc::from(id),
                    graph: graph.clone(),
                })
                .collect();
            let ex = Executor::new(sources, cross).with_dialect(dialect);
            for query in [
                MAX_DEGREE.to_owned(),
                MAX_DEGREE.replace("StringConstant", "Field"),
                MAX_DEGREE.replace("StringConstant", "Constant"),
                MAX_DEGREE.replace("StringConstant", "local"),
                QUERY.replace("CallSite", "StringConstant"),
                QUERY.replace("CallSite", "FieldNode"),
                QUERY.replace("CallSite", "ConstantNode"),
                QUERY.replace("CallSite", "Parameter"),
                MAX_DEGREE.replace("LIMIT 100", "LIMIT 0"),
                MAX_DEGREE.replace("LIMIT 100", "SKIP 1 LIMIT 1"),
                MAX_DEGREE.replace(
                    "graph, max(degree) AS fanout ORDER BY graph",
                    "graph AS g, MAX(degree) AS m ORDER BY m DESC, g",
                ),
                QUERY.to_owned(),
                QUERY.replace(
                    "graph, degree, count(*) AS sources ORDER BY graph, degree LIMIT 100",
                    "graph AS g, degree AS n, count(*) AS total ORDER BY g, n",
                ),
                QUERY.replace(
                    "ORDER BY graph, degree LIMIT 100",
                    "ORDER BY sources DESC, graph, degree",
                ),
                QUERY.replace(" AS source,", " AS firstNode,"),
                QUERY.replace("LIMIT 100", "LIMIT 0"),
                QUERY.replace("LIMIT 100", "SKIP 1 LIMIT 2"),
            ] {
                let before = HISTOGRAMS.with(|hits| hits.get());
                let actual = ex.execute(&query, None).unwrap();
                assert!(
                    HISTOGRAMS.with(|hits| hits.get()) > before,
                    "compact degree path not exercised"
                );
                let expected = original(|| ex.execute(&query, None)).unwrap();
                assert_eq!(actual.columns, expected.columns);
                assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
                assert_eq!(actual.more, expected.more);
                if query == MAX_DEGREE {
                    assert_eq!(actual.rows.len(), if cross { 2 } else { 1 });
                    for (row, expected_id) in actual.rows.iter().zip(["a", "z"]) {
                        if cross {
                            assert_eq!(row["graph"].as_str(), Some(expected_id));
                            assert_eq!(QueryResult::graph_ids(row), [expected_id]);
                        } else {
                            assert!(matches!(row["graph"], Value::Null));
                        }
                        assert!(matches!(row["fanout"], Value::Int(n) if n == peak as i64));
                    }
                }
                if query == QUERY {
                    assert!(
                        !actual.rows.is_empty(),
                        "fixture must contain DATAFLOW edges"
                    );
                    assert!(actual
                        .rows
                        .iter()
                        .all(|row| matches!(row["degree"], Value::Int(n) if n > 0)));
                    assert!(actual
                        .rows
                        .iter()
                        .all(|row| matches!(row["sources"], Value::Int(n) if n > 0)));
                }
            }
            let make = || {
                Executor::new(
                    ["z", "a"]
                        .into_iter()
                        .map(|id| Source {
                            id: Arc::from(id),
                            graph: graph.clone(),
                        })
                        .collect(),
                    cross,
                )
                .with_dialect(dialect)
            };
            for query in [
                QUERY.to_owned(),
                MAX_DEGREE.to_owned(),
                MAX_DEGREE.replace("StringConstant", "Field"),
                QUERY.replace("CallSite", "StringConstant"),
            ] {
                let page = || {
                    make()
                        .with_compact()
                        .with_probe()
                        .execute(&query, Some(1))
                        .unwrap()
                };
                let actual = page();
                assert_eq!(format!("{actual:?}"), format!("{:?}", original(page)));
                if query == MAX_DEGREE {
                    assert_eq!(actual.more, cross);
                }
                let limited = || {
                    make()
                        .with_cancel(CancelToken::child_with_limits(
                            CancelToken::new(),
                            60_000,
                            1,
                        ))
                        .execute(&query, None)
                };
                let before = HISTOGRAMS.with(|hits| hits.get());
                assert_eq!(limited().unwrap_err(), CypherError::BudgetExceeded(1));
                assert_eq!(HISTOGRAMS.with(|hits| hits.get()), before);
                let mut interrupted = make();
                interrupted.cancel_at_tick = Some(1);
                assert!(matches!(
                    interrupted.execute(&query, None),
                    Err(CypherError::Cancelled)
                ));
            }
            let cancel = CancelToken::new();
            cancel.cancel();
            assert!(matches!(
                ex.with_cancel(cancel).execute(QUERY, None),
                Err(CypherError::Cancelled)
            ));
        }
    }
}

#[test]
fn only_adjacent_degree_counts_borrow_rows() {
    let ex = Executor::new(vec![], true);
    for (query, admitted) in [
        (QUERY.to_owned(), true),
        (QUERY.replace("CallSite", "StringConstant"), true),
        (QUERY.replace("CallSite", "FieldNode"), true),
        (QUERY.replace("CallSite", "Method"), false),
        (QUERY.replace("CallSite", "UnknownNode"), false),
        (QUERY.replace("CallSite", "Constant:StringConstant"), false),
        (QUERY.replace(":CallSite", ""), false),
        (
            QUERY.replace("RETURN graph", "RETURN DISTINCT graph"),
            false,
        ),
        (
            QUERY.replace("RETURN graph", "WHERE degree > 1 RETURN graph"),
            false,
        ),
        (QUERY.replace("RETURN graph", "LIMIT 3 RETURN graph"), false),
        (
            QUERY.replace("RETURN graph, degree,", "RETURN degree, graph,"),
            false,
        ),
        (
            QUERY.replace("RETURN graph, degree,", "RETURN graph, source,"),
            false,
        ),
        (
            QUERY.replace("count(*) AS sources", "count(source) AS sources"),
            false,
        ),
    ] {
        let before = HISTOGRAMS.with(|h| h.get());
        let actual = ex.execute(&query, None).unwrap();
        assert_eq!(HISTOGRAMS.with(|h| h.get()) > before, admitted, "{query}");
        let expected = original(|| ex.execute(&query, None)).unwrap();
        assert_eq!(actual.columns, expected.columns);
        assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
    }
    let before = HISTOGRAMS.with(|h| h.get());
    let parent = CancelToken::child_with_limits(CancelToken::new(), 60000, 100);
    let guarded = ex.with_cancel(Arc::new(CancelToken {
        parent: Some(parent),
        ..CancelToken::default()
    }));
    guarded.execute(QUERY, None).unwrap();
    assert_eq!(HISTOGRAMS.with(|h| h.get()), before);
}

const MAX_DEGREE: &str = "MATCH (a:StringConstant)-[:DATAFLOW]->(b) WITH a.graphId AS graph, a AS source, count(*) AS degree RETURN graph, max(degree) AS fanout ORDER BY graph LIMIT 100";

#[test]
fn maximum_degree_guard_preserves_unsupported_shapes() {
    let ex = Executor::new(vec![], true);
    for (query, admitted) in [
        (MAX_DEGREE.to_owned(), true),
        (MAX_DEGREE.replace("StringConstant", "CallSite"), true),
        (MAX_DEGREE.replace("StringConstant", "Field"), true),
        (MAX_DEGREE.replace("StringConstant", "Method"), false),
        (MAX_DEGREE.replace("StringConstant", "UnknownNode"), false),
        (
            MAX_DEGREE.replace("StringConstant", "Constant:StringConstant"),
            false,
        ),
        (MAX_DEGREE.replace(":StringConstant", ""), false),
        (MAX_DEGREE.replace("max(", "MAX("), true),
        (MAX_DEGREE.replace("max(degree)", "max(source)"), false),
        (
            MAX_DEGREE.replace("max(degree)", "max(DISTINCT degree)"),
            false,
        ),
        (
            MAX_DEGREE.replace("RETURN graph", "RETURN DISTINCT graph"),
            false,
        ),
        (MAX_DEGREE.replace("RETURN graph", "RETURN source"), false),
        (
            MAX_DEGREE.replace("RETURN graph", "WHERE degree > 1 RETURN graph"),
            false,
        ),
        (
            MAX_DEGREE.replace("RETURN graph", "LIMIT 2 RETURN graph"),
            false,
        ),
        (MAX_DEGREE.replace("count(*)", "count(b)"), false),
        (MAX_DEGREE.replace("a.graphId", "b.graphId"), false),
        (MAX_DEGREE.replace("a AS source", "b AS source"), false),
        (MAX_DEGREE.replace("[:DATAFLOW]", "[r:DATAFLOW]"), false),
        (MAX_DEGREE.replace("[:DATAFLOW]", "[:DATAFLOW*1..3]"), false),
    ] {
        let before = HISTOGRAMS.with(|h| h.get());
        let actual = ex.execute(&query, None);
        assert_eq!(HISTOGRAMS.with(|h| h.get()) > before, admitted, "{query}");
        let expected = original(|| ex.execute(&query, None));
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"), "{query}");
    }
}

#[test]
fn maximum_degree_obeys_budget_and_cancellation() {
    let ex = Executor::new(vec![], true).with_cancel(CancelToken::child_with_limits(
        CancelToken::new(),
        60_000,
        1,
    ));
    let before = HISTOGRAMS.with(|h| h.get());
    let actual = ex.execute(MAX_DEGREE, None);
    assert_eq!(HISTOGRAMS.with(|h| h.get()), before);
    let token = CancelToken::new();
    token.cancel();
    let cancelled = Executor::new(vec![], true).with_cancel(token);
    assert!(matches!(
        cancelled.execute(MAX_DEGREE, None),
        Err(CypherError::Cancelled)
    ));
    let reference = original(|| {
        Executor::new(vec![], true)
            .with_cancel(CancelToken::child_with_limits(
                CancelToken::new(),
                60_000,
                1,
            ))
            .execute(MAX_DEGREE, None)
    });
    assert_eq!(format!("{actual:?}"), format!("{reference:?}"));
}

#[test]
fn degree_provenance_owns_one_value_and_merges_like_rows() {
    let shared = Value::list(vec![Value::str("b")]);
    let mut group = DegreeGroup {
        graph: Value::Null,
        count: DeferredCount::default(),
        provenance: Some(shared.clone()),
    };
    let mut expected = Row::from([(INTERNAL_PROVENANCE_KEY.to_owned(), shared.clone())]);
    for ids in [vec!["b"], vec!["c", "a", "b"], vec![]] {
        let incoming = Row::from([(
            INTERNAL_PROVENANCE_KEY.to_owned(),
            Value::list(ids.into_iter().map(Value::str).collect()),
        )]);
        group.merge_ids(&incoming);
        merge_provenance(&mut expected, &incoming);
        let Some(Value::List(actual)) = &group.provenance else {
            panic!("lost provenance")
        };
        assert_eq!(
            actual
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>(),
            QueryResult::graph_ids(&expected)
        );
        let Value::List(original) = &shared else {
            unreachable!()
        };
        assert_eq!(original.len(), 1);
        assert_eq!(Arc::ptr_eq(original, actual), actual.len() == 1);
    }
    group.provenance = None;
    group.merge_ids(&Row::new());
    assert!(group.provenance.is_none());
    group.merge_ids(&expected);
    let Some(Value::List(ids)) = group.provenance else {
        panic!("missing ids")
    };
    assert_eq!(
        ids.iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
}
