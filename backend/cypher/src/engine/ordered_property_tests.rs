use super::*;
use crate::engine::{CancelToken, Source};
use crate::parser::parse;
use crate::CypherError;
use graphite_storage::Graph;
use std::sync::Arc;

fn admitted(query: &str) -> bool {
    OrderedPropertyPlan::build(&parse(query).unwrap()).is_some()
}

#[test]
fn admission_resolves_aliases_directions_and_literal_bounds() {
    for key in CALL_SITE_PROPERTY_NAMES {
        for direction in ["ASC", "DESC"] {
            let query = format!("MATCH (n:cAlLsItE:CallSiteNode) RETURN n.{key} AS value, n.id AS id, n.graphId AS graph ORDER BY value {direction} SKIP 3 LIMIT 20");
            let clauses = parse(&query).unwrap();
            let plan = OrderedPropertyPlan::build(&clauses).unwrap();
            assert_eq!(
                plan.property,
                CALL_SITE_PROPERTY_NAMES
                    .iter()
                    .position(|p| *p == key)
                    .unwrap()
            );
            assert_eq!(plan.descending, direction == "DESC");
            assert_eq!(plan.columns, ["value", "id", "graph"]);
            assert_eq!(plan.projections, [key, "id", "graphId"]);
            assert_eq!((plan.skip, plan.limit), (3, 20));
        }
    }
    assert!(admitted(
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT 0"
    ));
    assert!(admitted(
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT 65536"
    ));
    for query in [
        "MATCH (n:CallSite:Field) RETURN n.caller_class ORDER BY n.caller_class LIMIT 1",
        "MATCH (n:CallSite {id: 1}) RETURN n.caller_class ORDER BY n.caller_class LIMIT 1",
        "MATCH (n:CallSite) WHERE true RETURN n.caller_class ORDER BY n.caller_class LIMIT 1",
        "MATCH (n:CallSite) RETURN DISTINCT n.caller_class ORDER BY n.caller_class LIMIT 1",
        "MATCH (n:CallSite) RETURN * ORDER BY n.caller_class LIMIT 1",
        "MATCH (n:CallSite) RETURN n.caller_class AS x, n.id AS x ORDER BY x LIMIT 1",
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT -1",
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT $limit",
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class SKIP -1 LIMIT 1",
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class SKIP 1 LIMIT 65536",
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class, n.id LIMIT 1",
        "MATCH (n:CallSite) RETURN unknown() ORDER BY n.caller_class LIMIT 1",
        "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_signature LIMIT 1",
        "MATCH (n:CallSite) RETURN n.caller_class WITH n ORDER BY n.caller_class LIMIT 1",
        "OPTIONAL MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT 1",
        "MATCH (n:CallSite)-[]->(m) RETURN n.caller_class ORDER BY n.caller_class LIMIT 1",
    ] {
        assert!(!admitted(query), "{query}");
    }
}

#[test]
fn heap_keeps_utf16_and_source_encounter_ties_in_both_directions() {
    for descending in [false, true] {
        let values = ["\u{e000}", "\u{10000}", "a", "a", "a"];
        let mut heap = BinaryHeap::new();
        for (i, value) in values.iter().enumerate() {
            heap.push(Head {
                cursor: i,
                source: if i == 4 { 0 } else { 1 },
                node: i as u32,
                value,
                descending,
            });
        }
        let actual: Vec<_> = std::iter::from_fn(|| heap.pop())
            .map(|h| (h.value, h.source, h.node))
            .collect();
        let mut expected: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, value)| (*value, if i == 4 { 0 } else { 1 }, i as u32))
            .collect();
        expected.sort_by(|a, b| {
            let value = compare_utf16(a.0, b.0);
            (if descending { value.reverse() } else { value })
                .then(a.1.cmp(&b.1))
                .then(a.2.cmp(&b.2))
        });
        assert_eq!(actual, expected);
        let equal: Vec<_> = actual
            .iter()
            .filter(|r| r.0 == "a")
            .map(|r| (r.1, r.2))
            .collect();
        assert_eq!(equal, [(0, 4), (1, 2), (1, 3)]);
    }
}

fn fixture() -> Option<Arc<Graph>> {
    let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none());
        return None;
    };
    Some(Arc::new(Graph::load(std::path::Path::new(&path)).unwrap()))
}

fn compare(ex: &Executor, query: &str) -> QueryResult {
    let clauses = parse(query).unwrap();
    assert!(OrderedPropertyPlan::build(&clauses)
        .unwrap()
        .run(ex)
        .unwrap()
        .is_some());
    let actual = ex.execute(query, None).unwrap();
    let mut oracle = clauses.clone();
    oracle.insert(1, Clause::Where(Expr::Literal(Literal::Bool(true))));
    assert!(OrderedPropertyPlan::build(&oracle).is_none());
    let expected = ex.execute_clauses(&oracle, None).unwrap();
    assert_eq!(actual.columns, expected.columns, "{query}");
    assert_eq!(
        format!("{:?}", actual.rows),
        format!("{:?}", expected.rows),
        "{query}"
    );
    assert_eq!(actual.more, expected.more, "{query}");
    actual
}

#[test]
fn real_multigraph_ordered_rows_ties_provenance_and_probe_match_full_scan() {
    let Some(graph) = fixture() else { return };
    let sources = vec![
        Source {
            id: Arc::from("z-first"),
            graph: graph.clone(),
        },
        Source {
            id: Arc::from("a-second"),
            graph: graph.clone(),
        },
    ];
    for cross in [false, true] {
        let ex = Executor::new(
            if cross {
                sources.clone()
            } else {
                vec![sources[0].clone()]
            },
            cross,
        )
        .with_probe();
        for key in CALL_SITE_PROPERTY_NAMES {
            for direction in ["ASC", "DESC"] {
                let query = format!("MATCH (n:CallSite) RETURN n.{key} AS value, n.id AS id, n.graphId AS graph, n.line AS line, n.ordinal AS ordinal ORDER BY value {direction} SKIP 2 LIMIT 13");
                let result = compare(&ex, &query);
                assert_eq!(result.rows.len(), 13);
                assert!(result.more);
                assert!(result.rows.iter().all(|row| if cross {
                    !QueryResult::graph_ids(row).is_empty()
                } else {
                    QueryResult::graph_ids(row).is_empty() && row["graph"].is_null()
                }));
            }
        }
        let empty = compare(
            &ex,
            "MATCH (n:CallSite) RETURN n.callee_name ORDER BY n.callee_name LIMIT 0",
        );
        assert!(empty.rows.is_empty());
        assert!(empty.more); // The route's probe still consumes one extra row.
    }
    let cancel = CancelToken::new();
    cancel.cancel();
    let ex = Executor::new(sources, true).with_cancel(cancel);
    assert!(matches!(
        ex.execute(
            "MATCH (n:CallSite) RETURN n.caller_class ORDER BY n.caller_class LIMIT 1",
            None
        ),
        Err(CypherError::Cancelled)
    ));
}

/// Optional full-source correctness gate. It intentionally records no timings and
/// supplies no performance evidence; local acceptance runs retain its receipt.
#[test]
fn real64_ordered_sources_match_global_generic_sort() {
    let Some(manifest) = std::env::var_os("GRAPHITE_ORDERED_REAL64_MANIFEST") else {
        return;
    };
    let manifest = std::path::Path::new(&manifest);
    let text = std::fs::read_to_string(manifest).unwrap();
    let mut sources = Vec::new();
    let mut paths = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    let mut fingerprints = std::collections::BTreeSet::new();
    for line in text
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 6);
        let path = std::path::Path::new(fields[1]);
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            manifest.parent().unwrap().join(path)
        }
        .canonicalize()
        .unwrap();
        assert!(
            paths.insert(path.clone()),
            "each source must be a distinct persisted graph"
        );
        assert!(ids.insert(fields[0].to_owned()));
        assert!(fingerprints.insert(fields[5].to_owned()));
        let graph = Arc::new(Graph::load(&path).unwrap());
        assert!(graph.count_by_tag(TAG_CALL_SITE_NODE) > 0);
        sources.push(Source {
            id: Arc::from(fields[0]),
            graph,
        });
        if sources.len() % 16 == 0 {
            eprintln!(
                "ordered correctness: loaded {}/64 real sources",
                sources.len()
            );
        }
    }
    assert_eq!(sources.len(), 64);
    let ex = Executor::new(sources, true).with_probe();
    let mut cases = Vec::new();
    for (property, direction) in [(0, "ASC"), (3, "DESC")] {
        let key = CALL_SITE_PROPERTY_NAMES[property];
        eprintln!("ordered correctness: proving all 64 {key} sources");
        for source in &ex.sources {
            assert!(
                source
                    .graph
                    .validated_ordered_call_site(property, || ex.cancel.check())
                    .unwrap()
                    .is_some(),
                "{} must admit the ordered source proof",
                source.id
            );
        }
        eprintln!(
            "ordered correctness: {key} proofs complete; comparing full indexed/generic results"
        );
        let query = format!("MATCH (n:CallSite) RETURN n.{key} AS value, n.id AS id, n.graphId AS graph, n.line AS line, n.ordinal AS ordinal ORDER BY value {direction} SKIP 3 LIMIT 200");
        // compare requires the actual plan to return Some, then independently
        // compares complete typed rows against a WHERE-true generic scan/sort.
        let result = compare(&ex, &query);
        eprintln!("ordered correctness: {key} {direction} typed results match");
        assert_eq!(result.rows.len(), 200);
        assert!(result.more);
        cases.push(serde_json::json!({
            "query": query,
            "columns": result.columns,
            "rowCount": result.rows.len(),
            "more": result.more,
            "validatedOrderedSources": 64,
            "typedRows": format!("{:?}", result.rows),
            "rowGraphIds": result.rows.iter().map(QueryResult::graph_ids).collect::<Vec<_>>(),
            "matchesGenericTypedRowsAndProvenance": true,
        }));
    }
    let receipt = serde_json::json!({
        "correctnessOnly": true,
        "performanceSamplesCollected": false,
        "manifest": manifest,
        "sourceIds": ids,
        "distinctGraphPaths": paths,
        "distinctWorkloadFingerprints": fingerprints.len(),
        "cases": cases,
    });
    if let Some(output) = std::env::var_os("GRAPHITE_ORDERED_SMOKE_OUTPUT") {
        std::fs::write(output, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
    }
    eprintln!("64 distinct real sources admitted ordered proofs; both complete global results match the generic oracle");
}

#[test]
fn reordered_later_source_preserves_rows_but_inconsistent_occurrences_fail() {
    let Some(graph) = fixture() else { return };
    let source = std::path::Path::new(&graph.dir);
    let ids = graph.ids_by_tag(TAG_CALL_SITE_NODE);
    let mut duplicate = ids.to_vec();
    duplicate.insert(0, ids[0]);
    let mut phantom = ids.to_vec();
    *phantom.last_mut().unwrap() = u32::MAX;
    let mut omitted = ids.to_vec();
    omitted.pop();
    let mut unsorted = ids.to_vec();
    unsorted.reverse();
    for (variant, changed) in [duplicate, phantom, omitted, unsorted, vec![]]
        .into_iter()
        .enumerate()
    {
        let directory = std::env::temp_dir().join(format!(
            "graphite-ordered-fallback-{}-{variant}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        for entry in std::fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file()
                && entry.file_name() != "graph.typeindex"
                // A copy that rewrites a file is a graph written before manifests.
                && entry.file_name() != "graph.manifest"
            {
                std::fs::hard_link(entry.path(), directory.join(entry.file_name())).unwrap();
            }
        }
        let original = std::fs::read(source.join("graph.typeindex")).unwrap();
        let mut bytes = original[..4].to_vec();
        bytes.extend(1i32.to_be_bytes());
        bytes.push(TAG_CALL_SITE_NODE);
        bytes.extend((changed.len() as i32).to_be_bytes());
        bytes.extend(21i64.to_be_bytes());
        for id in changed {
            bytes.extend(id.to_be_bytes());
        }
        std::fs::write(directory.join("graph.typeindex"), bytes).unwrap();
        let malformed = Arc::new(Graph::load(&directory).unwrap());
        let ex = Executor::new(
            vec![
                Source {
                    id: Arc::from("first-valid"),
                    graph: graph.clone(),
                },
                Source {
                    id: Arc::from("later-malformed"),
                    graph: malformed,
                },
            ],
            true,
        )
        .with_probe();
        let query = "MATCH (n:CallSite) RETURN n.caller_class AS value, n.id AS id, n.graphId AS graph ORDER BY value LIMIT 7";
        let clauses = parse(query).unwrap();
        let ordered = OrderedPropertyPlan::build(&clauses).unwrap().run(&ex);
        if variant == 3 {
            assert!(ordered.unwrap().is_none());
        } else {
            assert!(
                matches!(ordered, Err(CypherError::Integrity { graph, .. }) if graph == "later-malformed")
            );
        }
        let mut oracle = clauses;
        oracle.insert(1, Clause::Where(Expr::Literal(Literal::Bool(true))));
        if variant == 3 {
            // Reordering the complete occurrence list is legal legacy input.
            let actual = ex.execute(query, None).unwrap();
            let expected = ex.execute_clauses(&oracle, None).unwrap();
            assert_eq!(format!("{:?}", actual.rows), format!("{:?}", expected.rows));
            assert_eq!(actual.more, expected.more);
            assert_eq!(actual.rows.len(), 7);
        } else {
            // Added/omitted occurrences and nonexistent IDs contradict the unchanged
            // physical history. Genuine writer-produced repeats are covered separately.
            let actual = ex.execute(query, None).unwrap_err();
            let expected = ex.execute_clauses(&oracle, None).unwrap_err();
            assert!(
                matches!(&actual, CypherError::Integrity { graph, .. } if graph == "later-malformed"),
                "variant {variant}: {actual}"
            );
            assert_eq!(actual, expected);
        }
        drop(ex);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn late_invalid_extra_projection_id_reports_same_integrity_error_as_generic() {
    let Some(graph) = fixture() else { return };
    let directory = std::env::temp_dir().join(format!(
        "graphite-ordered-invalid-sid-{}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).unwrap();
    for entry in std::fs::read_dir(&graph.dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file()
                && entry.file_name() != "graph.nodedata"
                // A copy that rewrites a file is a graph written before manifests.
                && entry.file_name() != "graph.manifest"
        {
            std::fs::hard_link(entry.path(), directory.join(entry.file_name())).unwrap();
        }
    }
    let id = *graph.ids_by_tag(TAG_CALL_SITE_NODE).last().unwrap();
    let offset = graph.node_offset(id).unwrap();
    let mut bytes = graph.nodedata().to_vec();
    bytes[offset + graphite_storage::node::NODE_HEADER_BYTES + 4
        ..offset + graphite_storage::node::NODE_HEADER_BYTES + 8]
        .copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(directory.join("graph.nodedata"), bytes).unwrap();
    let bad = Arc::new(Graph::load(&directory).unwrap());
    let ex = Executor::new(
        vec![
            Source {
                id: Arc::from("first-valid"),
                graph,
            },
            Source {
                id: Arc::from("later-invalid"),
                graph: bad,
            },
        ],
        true,
    );
    let query = "MATCH (n:CallSite) RETURN n.caller_class AS key, n.caller_name AS name ORDER BY key LIMIT 1";
    let clauses = parse(query).unwrap();
    assert!(OrderedPropertyPlan::build(&clauses)
        .unwrap()
        .run(&ex)
        .unwrap()
        .is_none());
    let actual = ex.execute(query, None).unwrap_err();
    let mut oracle = clauses;
    oracle.insert(1, Clause::Where(Expr::Literal(Literal::Bool(true))));
    let expected = ex.execute_clauses(&oracle, None).unwrap_err();
    assert_eq!(actual, expected);
    assert!(
        matches!(actual, CypherError::Integrity { graph, node: Some(node), reason }
        if graph == "later-invalid" && node == id && reason.contains("4294967295"))
    );
    drop(ex);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn ordered_limit_rejects_a_malformed_losing_call_site() {
    let directory = std::env::temp_dir().join(format!(
        "graphite-ordered-crossing-frame-{}",
        std::process::id()
    ));
    let method = |class| {
        serde_json::json!({
            "declaringClass": class, "name": "m", "parameterTypes": [], "returnType": "void"
        })
    };
    let site = |class, arguments| {
        serde_json::json!({
            "kind": "CallSite", "caller": method(class), "callee": method(class),
            "line": 1, "receiver": null, "arguments": arguments
        })
    };
    for (description, arguments, word_before_next_frame, expected_word, corrupt_word, framing) in [
        (
            "argument count crosses frame",
            vec![],
            1,
            Some(0u32),
            1u32,
            true,
        ),
        (
            "argument count leaves trailing bytes",
            vec![2],
            2,
            Some(1),
            0,
            true,
        ),
        ("missing argument target", vec![2], 1, Some(2), 42, false),
        ("invalid return type", vec![], 4, None, u32::MAX, false),
    ] {
        std::fs::create_dir(&directory).unwrap();
        crate::engine::legacy_fixture::write(
            &directory,
            &[
                (0, site("a.First", vec![])),
                (1, site("z.Last", arguments)),
                (2, serde_json::json!({"kind": "IntConstant", "value": 1})),
            ],
        );
        let graph = Graph::load(&directory).unwrap();
        let next_frame = graph.node_offset(2).unwrap();
        let query = "MATCH (n:CallSite) RETURN n.caller_class AS key ORDER BY key LIMIT 1";
        let control = Executor::single("broken", Arc::new(graph))
            .execute(query, None)
            .unwrap();
        let data_path = directory.join("graph.nodedata");
        let mut data = std::fs::read(&data_path).unwrap();
        let start = next_frame - 4 * word_before_next_frame;
        let word = &mut data[start..start + 4];
        if let Some(expected_word) = expected_word {
            assert_eq!(word, &expected_word.to_be_bytes(), "{description}");
        }
        word.copy_from_slice(&corrupt_word.to_be_bytes());
        std::fs::write(data_path, data).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&directory).unwrap();

        let broken = Arc::new(Graph::load(&directory).unwrap());
        let ex = Executor::single("broken", Arc::clone(&broken));
        let actual = ex.execute(query, None);
        let mut oracle = parse(query).unwrap();
        oracle.insert(1, Clause::Where(Expr::Literal(Literal::Bool(true))));
        let expected = ex.execute_clauses(&oracle, None);
        let scalar_valid = broken.call_site_scalar_records_valid(|| Ok::<_, ()>(()));
        drop(ex);
        drop(broken);
        std::fs::remove_dir_all(&directory).unwrap();

        if framing {
            let expected = expected.expect_err(description);
            assert!(matches!(expected, CypherError::Integrity { .. }));
            assert_eq!(actual.expect_err(description), expected, "{description}");
        } else {
            for result in [actual, expected] {
                let result = result.expect(description);
                assert_eq!(format!("{:?}", result.rows), format!("{:?}", control.rows));
                assert_eq!(result.more, control.more);
            }
        }
        assert_eq!(scalar_valid, Ok(false), "{description}");
    }
}

#[test]
fn ordered_handoff_preserves_direct_and_inherited_work_budget_checkpoints() {
    let Some(control) = fixture() else { return };
    assert!(control.strings().canonical_dictionary());
    assert!(control.count_by_tag(TAG_CALL_SITE_NODE) > 1024);
    let mut cold_polls = 0;
    control
        .query_ordered_call_site(
            2,
            || {
                cold_polls += 1;
                Ok::<_, ()>(())
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();
    let checkpoint = cold_polls / 2;
    assert!(checkpoint > 1 && checkpoint + 2 < cold_polls);
    for mode in ["unbudgeted", "direct", "inherited"] {
        let Some(graph) = fixture() else { return };
        assert!(graph.strings().canonical_dictionary());
        let limit = (checkpoint + 1) as u64;
        let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
        let token = match mode {
            "direct" => budget.clone(),
            "inherited" => Arc::new(CancelToken {
                parent: Some(budget.clone()),
                ..CancelToken::default()
            }),
            _ => CancelToken::new(),
        };
        let ex = Executor::new(
            vec![Source {
                id: Arc::from("fixture"),
                graph: graph.clone(),
            }],
            true,
        )
        .with_cancel(token);
        let mut polls = 0;
        let poll = || {
            polls += 1;
            ex.cancel.check()?;
            if polls == checkpoint {
                graph
                    .query_ordered_call_site(2, || Ok::<_, ()>(()), || Ok(()))
                    .unwrap()
                    .unwrap();
            }
            Ok(())
        };
        let result = ex.validated_ordered_call_site(&graph, 2, poll);
        if mode == "unbudgeted" {
            assert!(result.unwrap().is_some());
            assert_eq!(polls, cold_polls);
        } else {
            assert!(matches!(result, Err(CypherError::BudgetExceeded(n)) if n == limit));
            assert_eq!(polls, checkpoint + 2);
        }
    }
}
