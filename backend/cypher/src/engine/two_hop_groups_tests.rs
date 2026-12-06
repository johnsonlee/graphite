//! Allocation-path correctness; all performance evidence must use real multi-graph load.
use super::*;
use crate::engine::{CancelToken, Source};
use crate::parser::parse;
use crate::CypherDialect;

const QUERY: &str = "MATCH(a:CallSite)-[:DATAFLOW]->(b)-[:DATAFLOW]->(c) RETURN a.graphId AS graph, count(*) AS paths, count(DISTINCT a) AS starts, count(DISTINCT c) AS destinations ORDER BY paths DESC, graph LIMIT 100";

#[test]
fn proven_forward_aggregation_matches_the_trail_and_physical_edge_multiplicity() {
    let path = std::env::temp_dir().join(format!("graphite-proven-trails-{}", std::process::id()));
    let method = serde_json::json!({"declaringClass":"Owner","name":"run","parameterTypes":[],"returnType":"void"});
    let target = serde_json::json!({"declaringClass":"Target","name":"run","parameterTypes":[],"returnType":"void"});
    let input = serde_json::json!({"version":1,"methods":[method,target],"nodes":[
        {"id":0,"kind":"CallSite","caller":method,"callee":target,"line":1,"receiver":null,"arguments":[]},
        {"id":1,"kind":"IntConstant","value":1},{"id":2,"kind":"IntConstant","value":2},
        {"id":3,"kind":"CallSite","caller":target,"callee":method,"line":2,"receiver":null,"arguments":[]},
        {"id":4,"kind":"CallSite","caller":method,"callee":method,"line":3,"receiver":null,"arguments":[]}],
        "edges":[{"from":0,"to":0,"kind":"ASSIGN"},{"from":0,"to":1,"kind":"ASSIGN"},{"from":1,"to":2,"kind":"ASSIGN"}]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
    let mut graph = graphite_storage::Graph::load(&path).unwrap();
    let assign = graph.forward.labels[0];
    let cast =
        graphite_storage::Edge::v3_kind_label(graphite_storage::EdgeFamily::DataFlow, "CAST")
            .unwrap();
    graph.forward.offsets = vec![0, 5, 7, 7, 7, 7];
    graph.forward.targets = vec![0, 0, 0, 1, 1, 2, 2];
    graph.forward.labels = vec![assign, assign, cast, assign, assign, assign, assign];
    let (graph, owner) =
        crate::engine::CheckedAdjacency::prepare_registration("same", graph, None).unwrap();
    let owner = Arc::new(owner);
    let executor = || {
        Executor::new(
            (0..2)
                .map(|_| Source {
                    id: Arc::from("same"),
                    graph: graph.clone(),
                })
                .collect(),
            true,
        )
        .with_cancel(CancelToken::with_timeout(60_000))
        .with_probe()
    };
    let matched = executor();
    let proven = executor().with_checked_adjacency(vec![owner.clone(), owner.clone()]);
    assert!(proven.proven_outgoing_source(0) && proven.proven_outgoing_source(1));
    let degree = "MATCH (a:CallSite)-[:DATAFLOW]->(b) WITH a.graphId AS graph, a AS source, count(*) AS degree RETURN graph, degree, count(*) AS sources ORDER BY graph, degree LIMIT 100";
    let optional = "MATCH (a:CallSite) OPTIONAL MATCH (a)-[:DATAFLOW]->(b) WITH a.graphId AS graph, a AS source, count(b) AS degree RETURN graph, source, degree";
    let evaluator = Evaluator::new(&proven, &proven.params);
    let matcher = Matcher {
        ex: &proven,
        ev: &evaluator,
    };
    assert!(
        optional_groups::try_proven_seed_scan(&matcher, &parse(optional).unwrap())
            .unwrap()
            .is_some()
    );
    for query in [
        QUERY.to_owned(),
        QUERY.replace("LIMIT 100", "LIMIT 0"),
        degree.to_owned(),
        optional.to_owned(),
    ] {
        let actual = proven.execute(&query, None).unwrap();
        let expected = matched.execute(&query, None).unwrap();
        assert_eq!(actual.columns, expected.columns);
        assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
        assert_eq!(actual.more, expected.more);
        if query == QUERY {
            assert!(matches!(actual.rows[0]["paths"], Value::Int(28)));
            assert!(matches!(actual.rows[0]["starts"], Value::Int(2)));
            assert!(matches!(actual.rows[0]["destinations"], Value::Int(6)));
            assert_eq!(QueryResult::graph_ids(&actual.rows[0]), ["same"]);
        } else if query == degree {
            assert_eq!(actual.rows.len(), 1);
            assert!(matches!(actual.rows[0]["degree"], Value::Int(5)));
            assert!(matches!(actual.rows[0]["sources"], Value::Int(2)));
        } else if query == optional {
            assert_eq!(actual.rows.len(), 6);
            for (row, degree) in actual.rows.iter().zip([5, 0, 0, 5, 0, 0]) {
                assert!(matches!(row["degree"], Value::Int(value) if value == degree));
                assert_eq!(QueryResult::graph_ids(row), ["same"]);
            }
        }
    }
    let classes = "MATCH (n:CallSite) WITH n.graphId AS graph, n.caller_class AS caller, n.callee_class AS target, count(*) AS calls RETURN graph, caller, sum(calls) AS calls, count(*) AS targets ORDER BY calls DESC, graph, caller LIMIT 100";
    assert!(owner.call_site_class_pairs().is_none());
    let expected = matched.execute(classes, None).unwrap();
    for _ in 0..2 {
        let actual = proven.execute(classes, None).unwrap();
        assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
        let counts = owner
            .call_site_class_pairs()
            .expect("framed class-pair scan");
        assert_eq!(
            counts
                .iter()
                .map(|(ids, part)| (graph.str(ids[0]), graph.str(ids[1]), *part))
                .collect::<Vec<_>>(),
            [
                ("Owner", "Target", (0, 1)),
                ("Target", "Owner", (3, 1)),
                ("Owner", "Owner", (4, 1))
            ]
        );
    }

    let distinct_sources = || {
        Executor::new(
            ["z", "a"]
                .into_iter()
                .map(|id| Source {
                    id: Arc::from(id),
                    graph: graph.clone(),
                })
                .collect(),
            true,
        )
        .with_cancel(CancelToken::with_timeout(60_000))
    };
    let original_groups = distinct_sources();
    let direct_groups =
        distinct_sources().with_checked_adjacency(vec![owner.clone(), owner.clone()]);
    let collect = "MATCH (n:CallSite) WITH n.graphId AS graph, n.caller_class AS caller, collect(DISTINCT n.callee_class) AS targets UNWIND targets AS l UNWIND targets AS r WITH graph, caller, l, r WHERE l < r RETURN l, r, count(*) AS pairs, count(DISTINCT graph) AS graphs ORDER BY pairs DESC, l, r LIMIT 100";
    for query in [classes, collect] {
        let clauses = parse(query).unwrap();
        let (plan, consumed) =
            crate::engine::partition::PartitionPlan::build(&direct_groups, &clauses).unwrap();
        assert!(plan
            .try_call_site_class_with(&direct_groups, &clauses[consumed..])
            .unwrap()
            .is_some());
        let actual = direct_groups.execute(query, None).unwrap();
        let expected = original_groups.execute(query, None).unwrap();
        assert!(!actual.rows.is_empty());
        assert_eq!(actual.columns, expected.columns);
        assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
    }
    let ordered = classes.replace("AS calls RETURN", "AS calls ORDER BY target DESC RETURN");
    let clauses = parse(&ordered).unwrap();
    let (plan, consumed) =
        crate::engine::partition::PartitionPlan::build(&direct_groups, &clauses).unwrap();
    assert!(plan
        .try_call_site_class_with(&direct_groups, &clauses[consumed..])
        .unwrap()
        .is_none());
    let actual = direct_groups.execute(&ordered, None).unwrap();
    let expected = original_groups.execute(&ordered, None).unwrap();
    assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
    drop((original_groups, direct_groups));
    drop((proven, matched, graph, owner));
    std::fs::remove_dir_all(&path).unwrap();

    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
    let graph = graphite_storage::Graph::load(&path).unwrap();
    let offset = graph.node_offset(3).unwrap() + 5;
    drop(graph);
    let data_path = path.join("graph.nodedata");
    let mut bytes = std::fs::read(&data_path).unwrap();
    bytes[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(data_path, bytes).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(&path).unwrap();
    let (graph, owner) = crate::engine::CheckedAdjacency::prepare_registration(
        "bad",
        graphite_storage::Graph::load(&path).unwrap(),
        None,
    )
    .unwrap();
    let owner = Arc::new(owner);
    let checked = Executor::new(
        vec![Source {
            id: Arc::from("bad"),
            graph,
        }],
        true,
    )
    .with_cancel(CancelToken::with_timeout(60_000))
    .with_checked_adjacency(vec![owner.clone()]);
    assert!(matches!(
        checked.execute(classes, None),
        Err(crate::CypherError::Integrity { .. })
    ));
    assert!(owner.call_site_class_pairs().is_none());
    drop((checked, owner));
    std::fs::remove_dir_all(path).unwrap();
}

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

fn admitted(ex: &Executor, query: &str) -> bool {
    let clauses = parse(query).unwrap();
    let Clause::Match { patterns, .. } = &clauses[0] else {
        unreachable!()
    };
    let Some(shape) = FusedShape::detect(&clauses) else {
        return false;
    };
    TwoHopGroups::build(
        ex,
        shape.items.as_deref().unwrap(),
        &shape,
        patterns,
        &[Row::new()],
    )
    .is_some()
}

#[test]
fn two_hop_admission_requires_exact_total_counts_and_retains_budget_fallback() {
    let ex = Executor::new(vec![], true);
    assert!(admitted(&ex, QUERY));
    for query in [
        QUERY.replace("count(DISTINCT c)", "count(c)"),
        QUERY.replace("count(DISTINCT a)", "count(DISTINCT b)"),
        QUERY.replace("a.graphId", "c.graphId"),
        QUERY.replace("(c)", "(a)"),
        QUERY.replace("[:DATAFLOW]", "[r:DATAFLOW]"),
        QUERY.replace("[:DATAFLOW]", "[:DATAFLOW*1..2]"),
        QUERY.replace("RETURN a.graphId", "WHERE a.id > 0 RETURN a.graphId"),
        QUERY.replace("ORDER BY paths DESC, graph", "ORDER BY count(*) DESC"),
        QUERY.replace("AS starts", "AS paths"),
    ] {
        assert!(!admitted(&ex, &query), "{query}");
    }
    let parent = CancelToken::child_with_limits(CancelToken::new(), 60_000, 100);
    let ex = ex.with_cancel(Arc::new(CancelToken {
        parent: Some(parent),
        ..CancelToken::default()
    }));
    assert!(!admitted(&ex, QUERY));
}

#[test]
fn source_cache_merges_equal_graph_values_without_collapsing_node_identity() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(QUERY).unwrap();
    let Clause::Match { patterns, .. } = &clauses[0] else {
        unreachable!()
    };
    let shape = FusedShape::detect(&clauses).unwrap();
    let mut groups = TwoHopGroups::build(
        &ex,
        shape.items.as_deref().unwrap(),
        &shape,
        patterns,
        &[Row::new()],
    )
    .unwrap();
    groups.by_source.resize(4, None);
    assert!(groups.groups.is_empty());
    assert_eq!(groups.register_source(2, Value::str("same")), 0);
    assert_eq!(groups.register_source(0, Value::str("same")), 0);
    assert_eq!(groups.register_source(3, Value::str("other")), 1);
    assert_eq!(groups.by_source, [Some(0), None, Some(0), Some(1)]);
    let group = groups.groups.get_index_mut(0).unwrap().1;
    for source in [2, 0, 2] {
        group.paths.add(1);
        if group.starts.insert(NodeRef { source, id: 7 }) {
            group.start_count.add(1);
        }
        if group.destinations.insert(NodeRef { source, id: 9 }) {
            group.destination_count.add(1);
        }
    }
    add_provenance_id(&mut group.provenance, Arc::from("same"));
    let (_, rows) = groups.finish(&ex).unwrap();
    assert_eq!(rows[0]["graph"].as_str(), Some("same"));
    assert!(matches!(rows[0]["paths"], Value::Int(3)));
    assert!(matches!(rows[0]["starts"], Value::Int(2)));
    assert!(matches!(rows[0]["destinations"], Value::Int(2)));
    assert_eq!(QueryResult::graph_ids(&rows[0]), ["same"]);
    assert_eq!(rows[1]["graph"].as_str(), Some("other"));
}

#[test]
fn empty_two_hop_state_and_overflow_finish_without_early_limit_shortcut() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(QUERY).unwrap();
    let Clause::Match { patterns, .. } = &clauses[0] else {
        unreachable!()
    };
    let shape = FusedShape::detect(&clauses).unwrap();
    let make = || {
        TwoHopGroups::build(
            &ex,
            shape.items.as_deref().unwrap(),
            &shape,
            patterns,
            &[Row::new()],
        )
        .unwrap()
    };
    assert!(make().finish(&ex).unwrap().1.is_empty());
    let mut groups = make();
    groups.by_source.resize(1, None);
    groups.register_source(0, Value::Null);
    let count = &mut groups.groups.get_index_mut(0).unwrap().1.paths;
    count.add(i64::MAX);
    count.add(1);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| groups.finish(&ex)));
    if cfg!(debug_assertions) {
        assert!(outcome.is_err());
    } else {
        assert!(matches!(
            outcome.unwrap().unwrap().1[0]["paths"],
            Value::Int(i64::MIN)
        ));
    }
}

#[test]
fn native_two_hop_compact_counts_match_retained_matcher_for_duplicate_graph_ids() {
    let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none());
        return;
    };
    let graph = Arc::new(graphite_storage::Graph::load(std::path::Path::new(&path)).unwrap());
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        for ids in [["z", "a"], ["same", "same"]] {
            let sources = ids
                .iter()
                .map(|id| Source {
                    id: Arc::from(*id),
                    graph: graph.clone(),
                })
                .collect();
            let ex = Executor::new(sources, true)
                .with_dialect(dialect)
                .with_probe();
            for query in [
                QUERY.to_owned(),
                QUERY.replace("LIMIT 100", "SKIP 1 LIMIT 1"),
                QUERY.replace("LIMIT 100", "LIMIT 0"),
            ] {
                let before = HITS.with(|hits| hits.get());
                let actual = ex.execute(&query, None).unwrap();
                assert!(HITS.with(|hits| hits.get()) > before);
                let expected = original(|| ex.execute(&query, None)).unwrap();
                assert_eq!(actual.columns, expected.columns);
                assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
                assert_eq!(actual.more, expected.more);
                if query == QUERY {
                    assert_eq!(actual.rows.len(), if ids[0] == ids[1] { 1 } else { 2 });
                    assert!(actual
                        .rows
                        .iter()
                        .all(|row| matches!(row["paths"], Value::Int(n) if n > 0)));
                    assert!(actual
                        .rows
                        .iter()
                        .all(|row| matches!(row["starts"], Value::Int(n) if n > 0)));
                    assert!(actual
                        .rows
                        .iter()
                        .all(|row| matches!(row["destinations"], Value::Int(n) if n > 0)));
                }
            }
            let token = CancelToken::new();
            token.cancel();
            assert!(matches!(
                ex.with_cancel(token).execute(QUERY, None),
                Err(CypherError::Cancelled)
            ));
        }
    }
}
