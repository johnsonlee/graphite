//! Deterministic correctness fixtures only, never performance measurements.
use super::*;
use crate::engine::{CancelToken, Source};
use crate::parser::parse;
use crate::property_graph::PropertyGraph;
use crate::CypherDialect;
use std::sync::atomic::Ordering as AtomicOrdering;

const WITH: &str =
    "OPTIONAL MATCH (a)-[:DATAFLOW]->(b) WITH a.graphId AS graph, a AS source, count(b) AS degree";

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

fn fixture(dialect: CypherDialect) -> Executor {
    let ex = Executor::property_graph(Arc::new(PropertyGraph::new())).with_dialect(dialect);
    ex.execute(
        "CREATE (a:CallSite {graphId:'g'}), (b:CallSite {graphId:'g'}),
        (c:CallSite {graphId:'g'}), (d:CallSite {graphId:'g'}),
        (a)-[:DATAFLOW]->(b), (a)-[:DATAFLOW]->(b), (a)-[:DATAFLOW]->(c),
        (b)-[:DATAFLOW]->(b), (d)-[:CALL]->(a)",
        None,
    )
    .unwrap();
    ex
}

fn same(actual: &QueryResult, expected: &QueryResult) {
    assert_eq!(actual.columns, expected.columns);
    assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
    assert_eq!(actual.more, expected.more);
    assert!(actual.compact.is_none());
}

fn compare(ex: &Executor, query: &str, admitted: bool) -> QueryResult {
    let before = HITS.with(|hits| hits.get());
    let actual = ex.execute(query, None).unwrap();
    assert_eq!(HITS.with(|hits| hits.get()) > before, admitted, "{query}");
    same(&actual, &original(|| ex.execute(query, None)).unwrap());
    actual
}

#[test]
fn optional_counts_keep_parallel_edges_self_loops_and_zero_degree_nodes() {
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        let ex = fixture(dialect);
        let result = compare(
            &ex,
            &format!("MATCH(a:CallSite) {WITH} RETURN graph, source, degree"),
            true,
        );
        assert_eq!(result.rows.len(), 4);
        let degree: Vec<_> = result
            .rows
            .iter()
            .map(|row| {
                assert_eq!(row["graph"].as_str(), Some("g"));
                let Value::Int(n) = row["degree"] else {
                    panic!("count must be integer")
                };
                n
            })
            .collect();
        assert_eq!(degree, [3, 1, 0, 0]);
        let query = format!("MATCH(a:CallSite) {WITH} RETURN graph, count(*) AS sources, sum(degree) AS edges, sum(CASE WHEN degree = 0 THEN 1 ELSE 0 END) AS sinks");
        let result = compare(&ex, &query, true);
        assert_eq!(result.rows.len(), 1);
        assert!(matches!(result.rows[0]["sources"], Value::Int(4)));
        match dialect {
            CypherDialect::Graphite => {
                assert!(matches!(result.rows[0]["edges"], Value::Float(4.0)));
                assert!(matches!(result.rows[0]["sinks"], Value::Float(2.0)));
            }
            CypherDialect::OpenCypherM23 => {
                assert!(matches!(result.rows[0]["edges"], Value::Int(4)));
                assert!(matches!(result.rows[0]["sinks"], Value::Int(2)));
            }
        }
        let result = compare(&ex, "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH count(*) AS rows, count(b) AS edges RETURN rows, edges", true);
        assert!(matches!(result.rows[0]["rows"], Value::Int(6)));
        assert!(matches!(result.rows[0]["edges"], Value::Int(4)));
    }
}

#[test]
fn empty_input_aliases_order_probe_and_downstream_clauses_keep_original_results() {
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        let ex = fixture(dialect).with_probe();
        let query =
            format!("MATCH(a:CallSite) {WITH} ORDER BY degree DESC RETURN graph, degree LIMIT 2");
        let result = compare(&ex, &query, true);
        assert_eq!(result.rows.len(), 2);
        assert!(result.more);
        assert!(matches!(result.rows[0]["degree"], Value::Int(3)));
        compare(
            &ex,
            &format!("MATCH(a:CallSite) {WITH} RETURN degree LIMIT 0"),
            true,
        );
        let result = compare(&ex, "MATCH(a:CallSite) WHERE false OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH count(*) AS n RETURN n", true);
        assert!(matches!(result.rows[0]["n"], Value::Int(0)));
        let result = compare(
            &ex,
            &format!("MATCH(a:CallSite) WHERE false {WITH} RETURN degree"),
            true,
        );
        assert!(result.rows.is_empty());
        let result = compare(&ex, "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH a AS b, count(b) AS a RETURN a ORDER BY a DESC", true);
        assert!(matches!(result.rows[0]["a"], Value::Int(3)));
    }
}

#[test]
fn unsafe_shapes_and_late_errors_keep_original_clause_boundaries() {
    let ex = fixture(CypherDialect::Graphite);
    for query in [
        "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WHERE false WITH a, count(b) AS n RETURN n",
        "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH a, count(b) AS n WHERE n > 0 RETURN n",
        "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b:CallSite) WITH a, count(b) AS n RETURN n",
        "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:CALL]->(b) WITH a, count(b) AS n RETURN n",
        "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH a, count(DISTINCT b) AS n RETURN n",
        "MATCH(a:CallSite), (b:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH a, count(b) AS n RETURN n",
        "WITH null AS a OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH a, count(b) AS n RETURN n",
    ] { compare(&ex, query, false); }
    for query in [
        "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH a, count(1 / 0) AS n RETURN n LIMIT 0",
        "MATCH(a:CallSite) OPTIONAL MATCH(a)-[:DATAFLOW]->(b) WITH a, count(b) AS n RETURN 1 / 0 AS error LIMIT 0",
    ] {
        let actual = ex.execute(query, None);
        let expected = original(|| ex.execute(query, None));
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        assert!(actual.is_err());
    }
}

#[test]
fn duplicated_seeds_and_provenance_are_not_deduplicated_before_aggregation() {
    let ex = fixture(CypherDialect::OpenCypherM23);
    let nodes = ex
        .execute("MATCH(a:CallSite) RETURN a LIMIT 1", None)
        .unwrap();
    let mut first = nodes.rows[0].clone();
    first.insert(
        INTERNAL_PROVENANCE_KEY.into(),
        Value::list(vec![Value::str("z")]),
    );
    let mut second = first.clone();
    second.insert(
        INTERNAL_PROVENANCE_KEY.into(),
        Value::list(vec![Value::str("a")]),
    );
    let clauses = parse(&format!("{WITH} RETURN graph, degree")).unwrap();
    let before = HITS.with(|hits| hits.get());
    let actual = ex
        .run_segment_seeded(&clauses, vec![first.clone(), second.clone()])
        .unwrap();
    assert!(HITS.with(|hits| hits.get()) > before);
    let expected = original(|| ex.run_segment_seeded(&clauses, vec![first, second])).unwrap();
    same(&actual, &expected);
    assert_eq!(actual.rows.len(), 1);
    assert!(matches!(actual.rows[0]["degree"], Value::Int(6)));
    assert_eq!(QueryResult::graph_ids(&actual.rows[0]), ["a", "z"]);
}

#[test]
fn parent_budgets_and_cancellation_keep_general_behavior() {
    let query = format!("MATCH(a:CallSite) {WITH} RETURN degree");
    for budget in [1, 10, 100_000] {
        let parent = || CancelToken::child_with_limits(CancelToken::new(), 60_000, budget);
        let fast_parent = parent();
        let slow_parent = parent();
        let executor = |parent| {
            fixture(CypherDialect::Graphite).with_cancel(Arc::new(CancelToken {
                parent: Some(parent),
                ..CancelToken::default()
            }))
        };
        let fast = executor(fast_parent.clone());
        let slow = executor(slow_parent.clone());
        let before = HITS.with(|hits| hits.get());
        let actual = fast.execute(&query, None);
        let expected = original(|| slow.execute(&query, None));
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        assert_eq!(HITS.with(|hits| hits.get()), before);
        assert_eq!(
            fast_parent
                .work
                .as_ref()
                .unwrap()
                .consumed
                .load(AtomicOrdering::Relaxed),
            slow_parent
                .work
                .as_ref()
                .unwrap()
                .consumed
                .load(AtomicOrdering::Relaxed)
        );
    }
    let token = CancelToken::new();
    token.cancel();
    let ex = fixture(CypherDialect::Graphite).with_cancel(token);
    assert!(matches!(
        ex.execute(&query, None),
        Err(CypherError::Cancelled)
    ));
}

#[test]
fn native_optional_counts_preserve_multi_source_identity_and_provenance() {
    let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none());
        return;
    };
    let graph = Arc::new(graphite_storage::Graph::load(std::path::Path::new(&path)).unwrap());
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        let ex = Executor::new(
            ["z", "a"]
                .into_iter()
                .map(|id| Source {
                    id: Arc::from(id),
                    graph: graph.clone(),
                })
                .collect(),
            true,
        )
        .with_dialect(dialect);
        // Bound only the correctness fixture; the benchmark catalog has no such limit.
        let rows: Vec<_> = ["z", "a"]
            .into_iter()
            .flat_map(|id| {
                ex.execute(
                    &format!("MATCH(a:CallSite) WHERE a.graphId = '{id}' RETURN a LIMIT 4"),
                    None,
                )
                .unwrap()
                .rows
            })
            .collect();
        for suffix in ["", " ORDER BY graph", " ORDER BY graph DESC SKIP 1 LIMIT 1"] {
            let query = format!("{WITH} RETURN graph, sum(degree) AS total, count(*) AS n{suffix}");
            let plan = parse(&query).unwrap();
            let before = REDUCED.with(|n| n.get());
            let result = ex.run_segment_seeded(&plan, rows.clone()).unwrap();
            assert_eq!(REDUCED.with(|n| n.get()), before + 1);
            same(
                &result,
                &original(|| ex.run_segment_seeded(&plan, rows.clone())).unwrap(),
            );
        }
        let clauses = parse(&format!("{WITH} RETURN graph, source, degree")).unwrap();
        assert!(
            Plan::build(&clauses)
                .unwrap()
                .total_inputs(&ex, &rows)
                .unwrap(),
            "rows={rows:?}"
        );
        let before = HITS.with(|hits| hits.get());
        let compact_before = COMPACT_HITS.with(|hits| hits.get());
        let actual = ex.run_segment_seeded(&clauses, rows.clone()).unwrap();
        assert!(HITS.with(|hits| hits.get()) > before);
        assert!(COMPACT_HITS.with(|hits| hits.get()) > compact_before);
        same(
            &actual,
            &streamed(|| ex.run_segment_seeded(&clauses, rows.clone())).unwrap(),
        );
        let expected = original(|| ex.run_segment_seeded(&clauses, rows)).unwrap();
        same(&actual, &expected);
        assert_eq!(actual.rows.len(), 8);
        for row in actual.rows {
            assert_eq!(
                QueryResult::graph_ids(&row),
                [row["graph"].as_str().unwrap()]
            );
        }
    }
}

fn streamed<T>(run: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            COMPACT_DISABLED.with(|flag| flag.set(self.0));
        }
    }
    let _reset = Reset(COMPACT_DISABLED.with(|flag| flag.replace(true)));
    run()
}

#[test]
fn compact_native_counts_keep_sinks_duplicates_source_identity_and_provenance() {
    // Tiny persisted graph solely for semantic parity; never a timing fixture.
    let path = std::env::temp_dir().join(format!(
        "graphite-optional-compact-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let data = br#"{"version":1,"methods":[],"nodes":[
        {"id":0,"kind":"IntConstant","value":0},
        {"id":1,"kind":"IntConstant","value":1},
        {"id":2,"kind":"IntConstant","value":2}],"edges":[
        {"from":0,"to":0,"kind":"ASSIGN"},
        {"from":0,"to":1,"kind":"ASSIGN"},
        {"from":1,"to":2,"kind":"ASSIGN"}]}"#;
    graphite_storage::interchange::import_json(&data[..], &path).unwrap();
    let mut graph = graphite_storage::Graph::load(&path).unwrap();
    // Persisted legacy adjacency can contain duplicate entries, whereas the
    // importer normalizes them. Preserve that multiplicity in the original walk.
    let end = graph.forward.offsets[1] as usize;
    let label = graph.forward.labels[end - 1];
    graph.forward.targets.insert(end, 1);
    graph.forward.labels.insert(end, label);
    for offset in &mut graph.forward.offsets[1..] {
        *offset += 1;
    }
    let graph = Arc::new(graph);
    for dialect in [CypherDialect::Graphite, CypherDialect::OpenCypherM23] {
        let ex = Executor::new(
            (0..2)
                .map(|_| Source {
                    id: Arc::from("same"),
                    graph: graph.clone(),
                })
                .collect(),
            true,
        )
        .with_dialect(dialect);
        let seed = |source, id, provenance: Option<&str>| {
            let mut row = Row::from([("a".into(), Value::Node(NodeRef { source, id }))]);
            if let Some(id) = provenance {
                add_provenance_id(&mut row, Arc::from(id));
            }
            row
        };
        let seeds = vec![
            seed(1, 0, Some("z")),
            seed(0, 0, None),
            seed(1, 0, Some("a")),
            seed(1, 2, None),
            seed(1, 2, None),
        ];
        // Bound isolated nodes do not tick the native edge matcher. Exercise
        // more than two seed-poll intervals, including a nonempty remainder,
        // without using time or thread scheduling as a correctness oracle.
        let sinks: Vec<_> = (0..2051)
            .map(|index| seed((index % 2) as _, 2, Some("sink")))
            .collect();
        let sink_clauses = parse(&format!("{WITH} RETURN graph, source, degree")).unwrap();
        let before = COMPACT_HITS.with(|hits| hits.get());
        let sink_result = ex.run_segment_seeded(&sink_clauses, sinks.clone()).unwrap();
        assert!(COMPACT_HITS.with(|hits| hits.get()) > before);
        same(
            &sink_result,
            &streamed(|| ex.run_segment_seeded(&sink_clauses, sinks.clone())).unwrap(),
        );
        same(
            &sink_result,
            &original(|| ex.run_segment_seeded(&sink_clauses, sinks)).unwrap(),
        );
        assert_eq!(sink_result.rows.len(), 2);
        for (index, row) in sink_result.rows.iter().enumerate() {
            assert_eq!(row["graph"].as_str(), Some("same"));
            assert!(
                matches!(row["source"], Value::Node(node) if node.source as usize == index && node.id == 2)
            );
            assert!(matches!(row["degree"], Value::Int(0)));
            assert_eq!(QueryResult::graph_ids(row), ["sink"]);
        }
        for (tail, reduced) in [
            ("RETURN graph, count(*) AS sources, sum(degree) AS edges, sum(CASE WHEN degree = 0 THEN 1 ELSE 0 END) AS sinks ORDER BY graph LIMIT 100", true),
            ("RETURN graph AS g, sum(degree) AS total ORDER BY total DESC LIMIT 0", true),
            ("RETURN graph, collect(degree) AS degrees", false),
            ("RETURN DISTINCT graph, count(*) AS n", false),
            ("RETURN source, count(*) AS n", false),
            ("RETURN graph, degree", false),
            ("RETURN *", false),
            ("LIMIT 1 RETURN graph, count(*) AS n", false),
        ] {
            let clauses = parse(&format!("{WITH} {tail}")).unwrap();
            for input in [seeds.clone(), vec![]] {
                let before = REDUCED.with(|n| n.get());
                let actual = ex.run_segment_seeded(&clauses, input.clone()).unwrap();
                let expected = original(|| ex.run_segment_seeded(&clauses, input)).unwrap();
                same(&actual, &expected);
                assert_eq!(REDUCED.with(|n| n.get()) - before, usize::from(reduced), "{tail}");
            }
        }
        let query = format!("{WITH} RETURN graph, source, degree");
        let clauses = parse(&query).unwrap();
        let before = COMPACT_HITS.with(|hits| hits.get());
        let result = ex.run_segment_seeded(&clauses, seeds.clone()).unwrap();
        assert!(COMPACT_HITS.with(|hits| hits.get()) > before);
        same(
            &result,
            &streamed(|| ex.run_segment_seeded(&clauses, seeds.clone())).unwrap(),
        );
        same(
            &result,
            &original(|| ex.run_segment_seeded(&clauses, seeds.clone())).unwrap(),
        );
        assert_eq!(result.rows.len(), 3);
        for (row, (source, id, degree)) in result.rows.iter().zip([(1, 0, 6), (0, 0, 3), (1, 2, 0)])
        {
            assert_eq!(row["graph"].as_str(), Some("same"));
            assert!(
                matches!(row["source"], Value::Node(node) if node.source == source && node.id == id)
            );
            assert!(matches!(row["degree"], Value::Int(n) if n == degree));
        }
        assert_eq!(QueryResult::graph_ids(&result.rows[0]), ["a", "same", "z"]);
        assert_eq!(QueryResult::graph_ids(&result.rows[1]), ["same"]);
        assert!(!result.rows[2].contains_key(INTERNAL_PROVENANCE_KEY));
        for tail in [
            "RETURN degree LIMIT 0",
            "RETURN graph, source, degree ORDER BY degree DESC LIMIT 1",
        ] {
            let clauses = parse(&format!("{WITH} {tail}")).unwrap();
            let actual = ex.run_segment_seeded(&clauses, seeds.clone()).unwrap();
            same(
                &actual,
                &original(|| ex.run_segment_seeded(&clauses, seeds.clone())).unwrap(),
            );
        }
        let clauses = parse(&format!("{WITH} RETURN degree")).unwrap();
        let actual = ex.run_segment_seeded(&clauses, vec![]).unwrap();
        assert!(actual.rows.is_empty());
        same(
            &actual,
            &original(|| ex.run_segment_seeded(&clauses, vec![])).unwrap(),
        );
        let aliases = WITH
            .replace("AS graph", "AS a")
            .replace("AS source", "AS b");
        let clauses = parse(&format!("{aliases} RETURN a, b, degree")).unwrap();
        let actual = ex.run_segment_seeded(&clauses, seeds.clone()).unwrap();
        same(
            &actual,
            &original(|| ex.run_segment_seeded(&clauses, seeds.clone())).unwrap(),
        );
        let error = parse(&format!("{WITH} RETURN graph, sum(1 / 0) AS n LIMIT 0")).unwrap();
        let actual = ex.run_segment_seeded(&error, seeds.clone());
        let expected = original(|| ex.run_segment_seeded(&error, seeds.clone()));
        assert!(actual.is_err());
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        let rollup = parse(&format!("{WITH} RETURN graph, count(*) AS n")).unwrap();
        for clauses in [&clauses, &rollup] {
            for limit in [1, 1000] {
                let token = || CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
                let fast_token = token();
                let slow_token = token();
                let bounded = |parent| {
                    Executor::new(
                        (0..2)
                            .map(|_| Source {
                                id: Arc::from("same"),
                                graph: graph.clone(),
                            })
                            .collect(),
                        true,
                    )
                    .with_dialect(dialect)
                    .with_cancel(Arc::new(CancelToken {
                        parent: Some(parent),
                        ..CancelToken::default()
                    }))
                };
                let before = COMPACT_HITS.with(|hits| hits.get());
                let actual = bounded(fast_token.clone()).run_segment_seeded(clauses, seeds.clone());
                let expected = original(|| {
                    bounded(slow_token.clone()).run_segment_seeded(clauses, seeds.clone())
                });
                assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
                assert_eq!(COMPACT_HITS.with(|hits| hits.get()), before);
                assert_eq!(
                    fast_token
                        .work
                        .as_ref()
                        .unwrap()
                        .consumed
                        .load(AtomicOrdering::Relaxed),
                    slow_token
                        .work
                        .as_ref()
                        .unwrap()
                        .consumed
                        .load(AtomicOrdering::Relaxed)
                );
            }
        }
        let token = CancelToken::new();
        token.cancel();
        assert!(matches!(
            ex.with_cancel(token).run_segment_seeded(&clauses, seeds),
            Err(CypherError::Cancelled)
        ));
    }
    drop(graph);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn a_short_row_answers_a_lookup_as_the_map_does() {
    // Every length on both sides of the bound, every position of the key, and a key that is
    // absent, a prefix of a present one, or present only with another spelling.
    for len in 0..=SHORT_ROW + 2 {
        let row: Row = (0..len)
            .map(|at| (format!("k{at}"), Value::Int(at as i64)))
            .collect();
        for at in 0..len {
            let key = format!("k{at}");
            assert!(matches!(short_get(&row, &key), Some(Value::Int(n)) if *n == at as i64));
        }
        for absent in [
            "",
            "k",
            "K0",
            "k00",
            INTERNAL_WEIGHT_KEY,
            &format!("k{len}"),
        ] {
            assert_eq!(
                short_get(&row, absent).is_some(),
                row.get(absent).is_some(),
                "{len} {absent:?}"
            );
            assert!(short_get(&row, absent).is_none(), "{len} {absent:?}");
        }
    }
}

#[test]
fn compact_counts_read_rows_of_any_width_and_decline_what_the_original_declines() {
    // Tiny persisted graph solely for semantic parity; never a timing fixture.
    let path = std::env::temp_dir().join(format!(
        "graphite-optional-wide-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let data = br#"{"version":1,"methods":[],"nodes":[
        {"id":0,"kind":"IntConstant","value":0},
        {"id":1,"kind":"IntConstant","value":1},
        {"id":2,"kind":"IntConstant","value":2}],"edges":[
        {"from":0,"to":1,"kind":"ASSIGN"},
        {"from":0,"to":2,"kind":"ASSIGN"},
        {"from":1,"to":2,"kind":"ASSIGN"}]}"#;
    graphite_storage::interchange::import_json(&data[..], &path).unwrap();
    let graph = Arc::new(graphite_storage::Graph::load(&path).unwrap());
    let ex = Executor::new(
        ["one", "two"]
            .into_iter()
            .map(|id| Source {
                id: Arc::from(id),
                graph: graph.clone(),
            })
            .collect(),
        true,
    );
    // A seed with `extra` bindings around its source: the source first, last or in between,
    // with and without provenance, so the short and the hashed lookup both find every key.
    let seed = |source: u32, id: u32, extra: usize, at: usize, provenance: bool| {
        let mut row = Row::new();
        for slot in 0..=extra {
            if slot == at.min(extra) {
                row.insert("a".into(), Value::Node(NodeRef { source, id }));
            } else {
                row.insert(format!("x{slot}"), Value::Int(slot as i64));
            }
        }
        if provenance {
            add_provenance_id(&mut row, ex.sources[source as usize].id.clone());
        }
        row
    };
    let clauses = parse(&format!("{WITH} RETURN graph, source, degree")).unwrap();
    for extra in 0..=SHORT_ROW + 2 {
        for at in [0, extra / 2, extra] {
            let seeds = vec![
                seed(0, 0, extra, at, true),
                seed(1, 2, extra, at, true),
                seed(0, 2, extra, at, false),
                seed(1, 0, extra, at, false),
                seed(0, 0, extra, at, false),
                seed(1, 2, extra, at, true),
                seed(0, 1, extra, at, true),
            ];
            let before = COMPACT_HITS.with(|hits| hits.get());
            let actual = ex.run_segment_seeded(&clauses, seeds.clone()).unwrap();
            assert!(
                COMPACT_HITS.with(|hits| hits.get()) > before,
                "{extra} {at}"
            );
            same(
                &actual,
                &streamed(|| ex.run_segment_seeded(&clauses, seeds.clone())).unwrap(),
            );
            same(
                &actual,
                &original(|| ex.run_segment_seeded(&clauses, seeds.clone())).unwrap(),
            );
            let degrees: Vec<_> = actual
                .rows
                .iter()
                .map(|row| {
                    let (Value::Node(node), Value::Int(degree)) = (&row["source"], &row["degree"])
                    else {
                        panic!("{row:?}")
                    };
                    // The finished row is the three columns, then the provenance if a seed of
                    // the group had one or the matcher added the graph of a target it reached:
                    // nothing of the seed's other bindings.
                    let keys: Vec<_> = row.keys().map(String::as_str).collect();
                    let traced = row.contains_key(INTERNAL_PROVENANCE_KEY);
                    assert_eq!(
                        keys,
                        [
                            &["graph", "source", "degree"][..],
                            &[INTERNAL_PROVENANCE_KEY][..]
                        ]
                        .concat()[..3 + traced as usize]
                    );
                    (node.source, node.id, *degree, traced)
                })
                .collect();
            assert_eq!(
                degrees,
                [
                    (0, 0, 4, true),
                    (1, 2, 0, true),
                    (0, 2, 0, false),
                    (1, 0, 2, true),
                    (0, 1, 1, true)
                ],
                "{extra} {at}"
            );
            // A seed that already binds the target, or carries a weight, is not this path's:
            // wherever the key sits in the row, the plan declines it as the map lookup did.
            for key in ["b", INTERNAL_WEIGHT_KEY] {
                for (which, position) in [(3, 0), (0, 1), (6, seeds[6].len())] {
                    let mut bound = seeds.clone();
                    bound[which].shift_insert(position, key.into(), Value::Int(1));
                    assert!(
                        !Plan::build(&clauses)
                            .unwrap()
                            .total_inputs(&ex, &bound)
                            .unwrap(),
                        "{extra} {at} {key:?} {which} {position}"
                    );
                }
            }
        }
    }
    drop(ex);
    drop(graph);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn compact_admission_preserves_other_streamed_optional_shapes() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(&format!("{WITH} RETURN degree")).unwrap();
    assert!(CompactGroups::build(&ex, &Plan::build(&clauses).unwrap()).is_some());
    for query in [
        WITH.replace("count(b)", "count(*)"),
        WITH.replace(
            "a.graphId AS graph, a AS source",
            "a AS source, a.graphId AS graph",
        ),
        format!("{WITH} ORDER BY degree"),
        WITH.replace("a.graphId AS graph, ", ""),
    ] {
        let clauses = parse(&query).unwrap();
        let plan = Plan::build(&clauses).unwrap();
        assert!(CompactGroups::build(&ex, &plan).is_none(), "{query}");
    }
    let ex = fixture(CypherDialect::Graphite);
    assert!(CompactGroups::build(&ex, &Plan::build(&clauses).unwrap()).is_none());
}

#[test]
fn compact_optional_finalizes_zero_and_overflow_groups_and_checks_cancellation() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(&format!("{WITH} RETURN degree LIMIT 0")).unwrap();
    let plan = Plan::build(&clauses).unwrap();
    let mut groups = CompactGroups::build(&ex, &plan).unwrap();
    let mut count = DeferredCount::default();
    count.add(i64::MAX);
    count.add(1);
    groups.groups.insert(
        NodeRef { source: 0, id: 0 },
        CompactGroup {
            graph: Value::str("g"),
            count: DeferredCount::default(),
            provenance: Row::new(),
        },
    );
    groups.groups.insert(
        NodeRef { source: 0, id: 1 },
        CompactGroup {
            graph: Value::str("g"),
            count,
            provenance: Row::new(),
        },
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| groups.finish(&ex)));
    if cfg!(debug_assertions) {
        assert!(result.is_err());
    } else {
        let rows = result.unwrap().unwrap().1;
        assert!(matches!(rows[0]["degree"], Value::Int(0)));
        assert!(matches!(rows[1]["degree"], Value::Int(i64::MIN)));
    }
    let token = CancelToken::new();
    token.cancel();
    let cancelled = Executor::new(vec![], true).with_cancel(token);
    let groups = CompactGroups::build(&cancelled, &plan).unwrap();
    assert!(matches!(
        groups.finish(&cancelled),
        Err(CypherError::Cancelled)
    ));
}

#[test]
fn admission_observes_cancel_and_deadline_for_empty_and_short_inputs() {
    let clauses = parse(WITH).unwrap();
    let plan = Plan::build(&clauses).unwrap();
    for size in [0, 1, 17] {
        let ex = fixture(CypherDialect::Graphite);
        let rows = ex.execute("MATCH(a:CallSite) RETURN a", None).unwrap().rows;
        let seeds = vec![rows[0].clone(); size];
        let token = CancelToken::new();
        token.cancel();
        let cancelled = ex.with_cancel(token);
        assert!(matches!(
            plan.total_inputs(&cancelled, &seeds),
            Err(CypherError::Cancelled)
        ));
        // A zero deadline is already expired; no sleep or race is required.
        let expired = fixture(CypherDialect::Graphite).with_cancel(CancelToken::with_timeout(0));
        assert!(matches!(
            plan.total_inputs(&expired, &seeds),
            Err(CypherError::Timeout(0))
        ));
    }
}

#[test]
fn finish_bounds_key_capacity_and_wide_rows_without_changing_provenance() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(&format!("{WITH} RETURN degree")).unwrap();
    let plan = Plan::build(&clauses).unwrap();
    let mut groups = CompactGroups::build(&ex, &plan).unwrap();
    let mut key_slots = Vec::new();
    for (id, capacity) in [3, 7, 128, 3].into_iter().enumerate() {
        let mut provenance = Row::with_capacity(capacity);
        if id != 3 {
            let value = if id == 0 {
                Value::Null
            } else {
                Value::list(vec![Value::str("g")])
            };
            provenance.insert(INTERNAL_PROVENANCE_KEY.into(), value);
            key_slots.push(std::ptr::from_ref(provenance.first().unwrap().0));
        }
        groups.groups.insert(
            NodeRef {
                source: 0,
                id: id as u32,
            },
            CompactGroup {
                graph: Value::str("g"),
                count: DeferredCount::default(),
                provenance,
            },
        );
    }
    let (_, rows) = groups.finish(&ex).unwrap();
    assert_eq!(rows.len(), 4);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row.len(), if i == 3 { 3 } else { 4 });
        assert_eq!(row.first().unwrap().0, "graph");
        assert_eq!(row["graph"].as_str(), Some("g"));
        assert!(matches!(row["source"], Value::Node(n) if n.id == i as u32));
        assert!(matches!(row["degree"], Value::Int(0)));
        match i {
            0 => assert!(matches!(row[INTERNAL_PROVENANCE_KEY], Value::Null)),
            3 => assert!(!row.contains_key(INTERNAL_PROVENANCE_KEY)),
            _ => assert!(
                matches!(&row[INTERNAL_PROVENANCE_KEY], Value::List(ids) if ids[0].as_str() == Some("g"))
            ),
        }
        assert_eq!(row.first().unwrap().0.capacity(), "graph".len());
        if i == 1 {
            // Enough capacity for all four columns: retain the entry storage.
            assert_eq!(std::ptr::from_ref(row.first().unwrap().0), key_slots[i]);
        }
        assert!(row.capacity() <= 7);
    }
}

#[test]
fn finish_reuses_a_suitably_sized_first_key_without_reordering_columns() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(&format!("{WITH} RETURN degree")).unwrap();
    let plan = Plan::build(&clauses).unwrap();
    let mut groups = CompactGroups::build(&ex, &plan).unwrap();
    groups.columns[0] = "graphName".into();
    let provenance = Row::from([(INTERNAL_PROVENANCE_KEY.into(), Value::Null)]);
    let ptr = provenance.first().unwrap().0.as_ptr();
    groups.groups.insert(
        NodeRef { source: 0, id: 0 },
        CompactGroup {
            graph: Value::str("g"),
            count: DeferredCount::default(),
            provenance,
        },
    );
    let (columns, rows) = groups.finish(&ex).unwrap();
    assert_eq!(columns, ["graphName", "source", "degree"]);
    assert_eq!(
        rows[0].keys().map(String::as_str).collect::<Vec<_>>(),
        ["graphName", "source", "degree", INTERNAL_PROVENANCE_KEY]
    );
    assert_eq!(rows[0].first().unwrap().0.as_ptr(), ptr);
    assert_eq!(rows[0]["graphName"].as_str(), Some("g"));
    assert!(matches!(rows[0][INTERNAL_PROVENANCE_KEY], Value::Null));
}

#[test]
fn compact_return_observes_overflow_before_return_errors_and_empty_cancellation() {
    let ex = Executor::new(vec![], true);
    let clauses = parse(&format!("{WITH} RETURN graph, sum(1 / 0) AS n LIMIT 0")).unwrap();
    let plan = Plan::build(&clauses).unwrap();
    let Clause::Return {
        items: Some(items), ..
    } = &clauses[2]
    else {
        unreachable!()
    };
    let mut groups = CompactGroups::build(&ex, &plan).unwrap();
    for id in [0, 1] {
        let mut count = DeferredCount::default();
        if id == 1 {
            count.add(i64::MAX);
            count.add(1);
        }
        groups.groups.insert(
            NodeRef { source: 0, id },
            CompactGroup {
                graph: Value::str("g"),
                count,
                provenance: Row::new(),
            },
        );
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        groups.reduce(&ex, &Evaluator::new(&ex, &ex.params), items, None)
    }));
    if cfg!(debug_assertions) {
        assert!(result.is_err());
    } else {
        assert!(result.unwrap().is_err());
    }
    let token = CancelToken::new();
    token.cancel();
    let cancelled = ex.with_cancel(token);
    let empty = CompactGroups::build(&cancelled, &plan).unwrap();
    assert!(matches!(
        empty.reduce(
            &cancelled,
            &Evaluator::new(&cancelled, &cancelled.params),
            items,
            None
        ),
        Err(CypherError::Cancelled)
    ));
}
