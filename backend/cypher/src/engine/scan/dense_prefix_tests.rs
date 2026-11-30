use super::*;
use crate::engine::{CancelToken, Source};
use crate::CypherError;
use std::sync::Arc;

// An empty prefix matches every caller name, so even a small persisted fixture
// chooses its real dense-indexed plan without a dataset-specific search term.
const QUERY: &str =
    "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN n.caller_name, n.callee_name";

fn plan() -> ScanPlan {
    let (patterns, predicate) = super::tests::parse_where(QUERY);
    ScanPlan::build(&patterns, predicate.as_ref()).unwrap()
}

fn executor() -> Option<Executor> {
    let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none());
        return None;
    };
    let graph = Arc::new(Graph::load(std::path::Path::new(&dir)).unwrap());
    Some(
        Executor::new(
            ["first", "second"]
                .map(|id| Source {
                    id: Arc::from(id),
                    graph: graph.clone(),
                })
                .into(),
            true,
        )
        .with_compact()
        .with_probe(),
    )
}

#[test]
fn certified_dense_prefix_refills_in_order_and_keeps_the_original_fallbacks() {
    let Some(ex) = executor() else { return };
    let graph = ex.graph(0);
    let ids = graph.ids_by_tag(TAG_CALL_SITE_NODE);
    assert!(ids.len() > 768);
    let mut plan = plan();
    plan.set_bounded_prefix(&ex, Some(201));
    let (tree, _) = plan.call_site.as_ref().unwrap();
    let mut source = plan.prepare_callsite_source(&ex, 0, tree).unwrap();
    assert!(source.dense_indexed_or);
    let mut cold = CallSiteStream::new(graph, &source, plan.small_bounded_prefix).unwrap();
    assert_eq!(cold.next(&ex).unwrap(), Some(ids[0]));
    assert_eq!(cold.offset, ids.len().min(SWEEP_CHUNK));
    assert!(!graph.call_site_scalars_certified());
    assert!(graph
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());

    let mut warm = CallSiteStream::new(graph, &source, plan.small_bounded_prefix).unwrap();
    for &id in &ids[..256] {
        assert_eq!(warm.next(&ex).unwrap(), Some(id));
    }
    assert_eq!(warm.offset, 256);
    assert_eq!(warm.next(&ex).unwrap(), Some(ids[256]));
    assert_eq!(warm.offset, 768);

    for bound in [None, Some(0), Some(257), Some(usize::MAX)] {
        plan.set_bounded_prefix(&ex, bound);
        let mut full = CallSiteStream::new(graph, &source, plan.small_bounded_prefix).unwrap();
        assert_eq!(full.next(&ex).unwrap(), Some(ids[0]));
        assert_eq!(full.offset, ids.len().min(SWEEP_CHUNK));
    }
    // A full dictionary sweep can also have exact bitsets but has no index cost proof.
    let (tree, preds) = plan.call_site.as_ref().unwrap();
    let fallback = build_sweep_plan(0, graph, preds);
    assert!(!fallback.dense_indexed_or);
    assert!(tree.is_flat_or());
    assert_eq!(
        CallSiteStream::new(graph, &fallback, true).unwrap().want,
        SWEEP_CHUNK
    );
    source.dense_indexed_or = false;
    source.no_prefilter = true;
    assert_eq!(
        CallSiteStream::new(graph, &source, true).unwrap().want,
        SWEEP_CHUNK
    );
}

#[test]
fn bounded_compact_rows_keep_probe_provenance_and_cancellation() {
    let Some(ex) = executor() else { return };
    let query = format!("{QUERY} SKIP 7 LIMIT 200");
    let cold = ex.execute(&query, None).unwrap();
    assert!(!ex.graph(0).call_site_scalars_certified());
    assert!(ex
        .graph(0)
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());
    let warm = ex.execute(&query, None).unwrap();
    assert_eq!(warm.columns, cold.columns);
    assert!(warm.more && cold.more);
    let (a, b) = (cold.compact.unwrap(), warm.compact.unwrap());
    assert_eq!(a.values.len(), 200);
    assert_eq!(a.graph_ids, b.graph_ids);
    assert!(b.graph_ids.iter().all(|id| id.as_ref() == "first"));
    for (left, right) in a.values.iter().zip(&b.values) {
        assert_eq!(
            left.iter().map(Value::as_str).collect::<Vec<_>>(),
            right.iter().map(Value::as_str).collect::<Vec<_>>()
        );
    }
    let plan = plan();
    let graph = ex.graph(0);
    let source = plan
        .prepare_callsite_source(&ex, 0, &plan.call_site.as_ref().unwrap().0)
        .unwrap();
    let mut stream = CallSiteStream::new(graph, &source, true).unwrap();
    for _ in 0..256 {
        assert!(stream.next(&ex).unwrap().is_some());
    }
    ex.cancel.cancel();
    assert!(matches!(stream.next(&ex), Err(CypherError::Cancelled)));
}

#[test]
fn local_and_inherited_work_budgets_keep_full_refill_charges() {
    let Some(ex) = executor() else { return };
    assert!(ex
        .graph(0)
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());
    let plan_template = plan();
    let tree = &plan_template.call_site.as_ref().unwrap().0;
    let source = plan_template.prepare_callsite_source(&ex, 0, tree).unwrap();
    for inherited in [false, true] {
        for limit in [0, 1, 4] {
            let replay = |requested| {
                let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
                let token = if inherited {
                    Arc::new(CancelToken {
                        parent: Some(budget.clone()),
                        ..CancelToken::default()
                    })
                } else {
                    budget.clone()
                };
                let budget_ex = Executor::new(ex.sources.clone(), true).with_cancel(token);
                let mut plan = plan();
                plan.set_bounded_prefix(&budget_ex, requested);
                assert!(!plan.small_bounded_prefix);
                let mut stream =
                    CallSiteStream::new(budget_ex.graph(0), &source, plan.small_bounded_prefix)
                        .unwrap();
                let result = stream.next(&budget_ex);
                (
                    result.map_err(|e| e.to_string()),
                    stream.offset,
                    budget
                        .work
                        .as_ref()
                        .unwrap()
                        .consumed
                        .load(std::sync::atomic::Ordering::Relaxed),
                )
            };
            let expected = replay(None);
            assert_eq!(replay(Some(201)), expected);
            assert_eq!(expected.0.is_err(), limit == 0);
        }
    }
}

struct SavedCalls(std::path::PathBuf);

impl SavedCalls {
    fn new(count: usize) -> Self {
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!(
            "graphite-dense-prefix-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let method = json!({"declaringClass":"Small","name":"small","parameterTypes":[],"returnType":"void"});
        let nodes: Vec<_> = (0..count).map(|id| json!({
            "id":id, "kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]
        })).collect();
        let input = json!({"version":1,"methods":[method],"nodes":nodes,"edges":[]});
        graphite_storage::interchange::import_json(input.to_string().as_bytes(), &dir).unwrap();
        Self(dir)
    }
}

impl Drop for SavedCalls {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn certified_prefix_crosses_the_source_boundary_in_original_order() {
    let Some(original) = executor() else { return };
    let saved = SavedCalls::new(8);
    let mut ex = original;
    ex.sources[0].graph = Arc::new(Graph::load(&saved.0).unwrap());
    let query = format!("{QUERY} LIMIT 200");
    let cold = ex.execute(&query, None).unwrap();
    let plan = plan();
    for (i, source) in ex.sources.iter().enumerate() {
        assert!(!source.graph.call_site_scalars_certified());
        assert!(source
            .graph
            .call_site_scalar_records_valid(|| ex.cancel.check())
            .unwrap());
        let p = plan
            .prepare_callsite_source(&ex, i as SourceIdx, &plan.call_site.as_ref().unwrap().0)
            .unwrap();
        assert!(p.dense_indexed_or);
    }
    let warm = ex.execute(&query, None).unwrap();
    assert_eq!(warm.columns, cold.columns);
    assert!(cold.more && warm.more);
    let (a, b) = (cold.compact.unwrap(), warm.compact.unwrap());
    assert_eq!(a.values.len(), 200);
    assert_eq!(b.values.len(), 200);
    assert_eq!(a.graph_ids, b.graph_ids);
    for (i, ((left, right), origin)) in a.values.iter().zip(&b.values).zip(&b.graph_ids).enumerate()
    {
        assert_eq!(origin.as_ref(), if i < 8 { "first" } else { "second" });
        assert_eq!(
            left.iter().map(Value::as_str).collect::<Vec<_>>(),
            right.iter().map(Value::as_str).collect::<Vec<_>>()
        );
    }
}

#[test]
fn malformed_late_record_keeps_the_original_raw_result_and_refill() {
    let saved = SavedCalls::new(300);
    let offset = {
        let graph = Graph::load(&saved.0).unwrap();
        graph
            .node_offset(*graph.ids_by_tag(TAG_CALL_SITE_NODE).last().unwrap())
            .unwrap()
    };
    // Both signatures have zero parameters. Corrupt only the last record's
    // trailing argument count: the existing four-field scan never reads it.
    let path = saved.0.join("graph.nodedata");
    let mut data = std::fs::read(&path).unwrap();
    let count = offset + 5 + 2 * 16 + 2 * 4;
    assert_eq!(&data[count..count + 4], &0i32.to_be_bytes());
    data[count..count + 4].copy_from_slice(&i32::MAX.to_be_bytes());
    std::fs::write(path, data).unwrap();
    let graph = Arc::new(Graph::load(&saved.0).unwrap());
    let ex = Executor::new(
        vec![Source {
            id: "bad".into(),
            graph: graph.clone(),
        }],
        true,
    )
    .with_compact()
    .with_probe();
    let query = format!("{QUERY} LIMIT 200");
    let old = ex.execute(&query, None).unwrap();
    let distinct = "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT n.caller_name, n.callee_name LIMIT 1";
    let old_distinct = ex.execute(distinct, None).unwrap();
    let complete_query = distinct.strip_suffix(" LIMIT 1").unwrap();
    let complete_cold = ex.execute(complete_query, None).unwrap();
    assert!(!graph
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());
    let negative = ex.execute(&query, None).unwrap();
    assert!(old.more && negative.more);
    let (a, b) = (old.compact.unwrap(), negative.compact.unwrap());
    assert_eq!(a.graph_ids, b.graph_ids);
    assert_eq!(a.values.len(), 200);
    assert_eq!(b.values.len(), 200);
    assert!(a
        .values
        .iter()
        .chain(&b.values)
        .all(|row| row.len() == 2 && row.iter().all(|v| v.as_str() == Some("small"))));
    let (result, access) = observe(|| ex.execute(distinct, None).unwrap());
    assert_eq!(result.columns, old_distinct.columns);
    assert_eq!(
        rows_snapshot(&result.rows),
        rows_snapshot(&old_distinct.rows)
    );
    assert_eq!(result.more, old_distinct.more);
    let complete_negative = ex.execute(complete_query, None).unwrap();
    assert_eq!(complete_negative.columns, complete_cold.columns);
    assert_eq!(
        rows_snapshot(&complete_negative.rows),
        rows_snapshot(&complete_cold.rows)
    );
    assert!(!complete_negative.more && !complete_cold.more);
    assert_eq!(complete_cold.rows.len(), 2);
    assert_eq!(
        complete_cold.rows[0]["n.caller_name"].as_str(),
        Some("small")
    );
    assert_eq!(
        complete_cold.rows[0]["n.callee_name"].as_str(),
        Some("small")
    );
    assert!(matches!(
        complete_cold.rows[1]["n.caller_name"],
        Value::Null
    ));
    assert!(matches!(
        complete_cold.rows[1]["n.callee_name"],
        Value::Null
    ));
    for row in &complete_cold.rows {
        assert_eq!(super::super::pipeline::QueryResult::graph_ids(row), ["bad"]);
    }
    assert_eq!(result.rows.len(), 1);
    // The malformed final node projects nulls in the existing row path,
    // creating a second distinct tuple even though the raw scalar sweep matches.
    assert!(result.more);
    assert!(graph
        .node(*graph.ids_by_tag(TAG_CALL_SITE_NODE).last().unwrap())
        .is_none());
    assert_eq!(result.rows[0]["n.caller_name"].as_str(), Some("small"));
    assert_eq!(result.rows[0]["n.callee_name"].as_str(), Some("small"));
    assert_eq!(
        super::super::pipeline::QueryResult::graph_ids(&result.rows[0]),
        ["bad"]
    );
    assert_eq!(
        access[0],
        Access::Stream {
            source: 0,
            hinted: true,
            want: SWEEP_CHUNK
        }
    );
    assert_eq!(
        access[1],
        Access::Refill {
            source: 0,
            input: 300
        }
    );
    let p = plan();
    let src = p
        .prepare_callsite_source(&ex, 0, &p.call_site.as_ref().unwrap().0)
        .unwrap();
    assert!(src.dense_indexed_or);
    let mut stream = CallSiteStream::new(&graph, &src, true).unwrap();
    assert!(stream.next(&ex).unwrap().is_some());
    assert_eq!(stream.offset, 300);
}

// Capture only this test thread's actual stream construction and input slices
// selected before filtering. Source preparation may run in parallel; consumption remains on the caller.
#[derive(Debug, PartialEq)]
enum Access {
    Stream {
        source: SourceIdx,
        hinted: bool,
        want: usize,
    },
    Refill {
        source: SourceIdx,
        input: usize,
    },
}

thread_local! {
    static ACCESSES: std::cell::RefCell<Option<Vec<Access>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn observe_stream(source: SourceIdx, hinted: bool, want: usize) {
    ACCESSES.with(|events| {
        if let Some(events) = events.borrow_mut().as_mut() {
            events.push(Access::Stream {
                source,
                hinted,
                want,
            });
        }
    });
}

pub(super) fn observe_refill(source: SourceIdx, input: usize) {
    ACCESSES.with(|events| {
        if let Some(events) = events.borrow_mut().as_mut() {
            events.push(Access::Refill { source, input });
        }
    });
}

fn observe<T>(f: impl FnOnce() -> T) -> (T, Vec<Access>) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ACCESSES.with(|events| *events.borrow_mut() = None);
        }
    }
    ACCESSES.with(|events| assert!(events.borrow_mut().replace(Vec::new()).is_none()));
    let _reset = Reset;
    let result = f();
    let events = ACCESSES.with(|events| events.borrow_mut().take().unwrap());
    (result, events)
}

fn rows_snapshot(rows: &[super::super::pipeline::Row]) -> Vec<Vec<(String, serde_json::Value)>> {
    fn scalar(value: &Value) -> serde_json::Value {
        match value {
            Value::Null => serde_json::Value::Null,
            Value::Str(s) => serde_json::Value::String(s.to_string()),
            Value::List(values) => serde_json::Value::Array(values.iter().map(scalar).collect()),
            other => {
                panic!("expected scalar strings/nulls or provenance string list, got {other:?}")
            }
        }
    }
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|(key, value)| (key.clone(), scalar(value)))
                .collect()
        })
        .collect()
}

const DISTINCT_QUERY: &str = "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT n.caller_class AS owner, n.caller_name AS method, n.callee_class, n.callee_name SKIP 1 LIMIT 2";

#[test]
fn bounded_distinct_preserves_complete_rows_and_second_source_provenance() {
    let Some(ex) = executor() else { return };
    let (cold, cold_access) = observe(|| ex.execute(DISTINCT_QUERY, None).unwrap());
    assert_eq!(cold.rows.len(), 2);
    assert!(cold.more);
    assert!(cold.compact.is_none());
    assert!(!ex.graph(0).call_site_scalars_certified());
    assert_eq!(
        cold_access[0],
        Access::Stream {
            source: 0,
            hinted: true,
            want: SWEEP_CHUNK
        }
    );
    assert_eq!(
        cold_access[1],
        Access::Refill {
            source: 0,
            input: ex
                .graph(0)
                .ids_by_tag(TAG_CALL_SITE_NODE)
                .len()
                .min(SWEEP_CHUNK)
        }
    );
    assert!(ex
        .graph(0)
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());
    let (warm, access) = observe(|| ex.execute(DISTINCT_QUERY, None).unwrap());
    assert_eq!(warm.columns, cold.columns);
    assert_eq!(rows_snapshot(&warm.rows), rows_snapshot(&cold.rows));
    assert_eq!(warm.more, cold.more);
    assert!(warm.compact.is_none());
    for row in &warm.rows {
        assert_eq!(
            super::super::pipeline::QueryResult::graph_ids(row),
            ["first", "second"]
        );
    }
    assert_eq!(
        access[0],
        Access::Stream {
            source: 0,
            hinted: true,
            want: MERGE_FIRST_CHUNK
        }
    );
    assert_eq!(
        access[1],
        Access::Refill {
            source: 0,
            input: MERGE_FIRST_CHUNK
        }
    );
    // Reaching source 1 is mandatory provenance work, not the bounded first pass.
    // Both sources' newly built second-pass streams have the hint disabled.
    let streams: Vec<_> = access
        .iter()
        .filter_map(|a| match a {
            Access::Stream { source, hinted, .. } => Some((*source, *hinted)),
            _ => None,
        })
        .collect();
    assert_eq!(streams, [(0, true), (0, false), (1, false)]);

    // The same bounded scalar projection also preserves the non-cross result.
    let local = Executor::new(ex.sources.clone(), false).with_probe();
    let (rows, local_access) = observe(|| local.execute(DISTINCT_QUERY, None).unwrap());
    assert_eq!(rows.columns, warm.columns);
    for (actual, expected) in rows.rows.iter().zip(&warm.rows) {
        let mut expected = expected.clone();
        expected.shift_remove(super::super::pipeline::INTERNAL_PROVENANCE_KEY);
        assert_eq!(
            rows_snapshot(std::slice::from_ref(actual)),
            rows_snapshot(&[expected])
        );
    }
    assert_eq!(rows.rows.len(), warm.rows.len());
    assert_eq!(rows.more, warm.more);
    assert_eq!(
        local_access[0],
        Access::Stream {
            source: 0,
            hinted: true,
            want: MERGE_FIRST_CHUNK
        }
    );
}

#[test]
fn bounded_distinct_keeps_budget_charges_and_cancellation() {
    let Some(ex) = executor() else { return };
    // Establish ordinary predicate/index caches before comparing work charges.
    ex.execute(DISTINCT_QUERY, None).unwrap();
    assert!(!ex.graph(0).call_site_scalars_certified());
    let replay = |inherited, limit| {
        let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
        let token = if inherited {
            Arc::new(CancelToken {
                parent: Some(budget.clone()),
                ..CancelToken::default()
            })
        } else {
            budget.clone()
        };
        let executor = Executor::new(ex.sources.clone(), true)
            .with_probe()
            .with_cancel(token);
        let (result, access) = observe(|| executor.execute(DISTINCT_QUERY, None));
        let consumed = budget
            .work
            .as_ref()
            .unwrap()
            .consumed
            .load(std::sync::atomic::Ordering::Relaxed);
        (result, access, consumed)
    };
    // Compare the full cold path and certified path with the same actual query,
    // including budgets inherited from a parent without a local work counter.
    let limits = [0, 1, 4, 1_000_000];
    let mut cold = Vec::new();
    for inherited in [false, true] {
        for limit in limits {
            cold.push(replay(inherited, limit));
        }
    }
    assert!(cold.iter().any(|(result, _, _)| result.is_ok()));
    assert!(ex
        .graph(0)
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());
    for ((inherited, limit), (expected, _, expected_work)) in [false, true]
        .into_iter()
        .flat_map(|inherited| limits.into_iter().map(move |limit| (inherited, limit)))
        .zip(cold)
    {
        let (actual, access, consumed) = replay(inherited, limit);
        assert_eq!(consumed, expected_work);
        match (actual, expected) {
            (Ok(a), Ok(b)) => {
                assert_eq!(a.columns, b.columns);
                assert_eq!(rows_snapshot(&a.rows), rows_snapshot(&b.rows));
                assert_eq!(a.more, b.more);
            }
            (Err(a), Err(b)) => assert_eq!(a.to_string(), b.to_string()),
            other => panic!("budget result changed: {other:?}"),
        }
        assert!(access
            .iter()
            .all(|event| !matches!(event, Access::Stream { hinted: true, .. })));
    }
    let expired = Executor::new(ex.sources.clone(), true).with_cancel(CancelToken::with_timeout(0));
    assert!(matches!(
        expired.execute(DISTINCT_QUERY, None),
        Err(CypherError::Timeout(_))
    ));
    ex.cancel.cancel();
    let (result, _) = observe(|| ex.execute(DISTINCT_QUERY, None));
    assert!(matches!(result, Err(CypherError::Cancelled)));
}

#[test]
fn distinct_prefix_does_not_extend_to_order_aggregates_expressions_or_with() {
    let Some(ex) = executor() else { return };
    assert!(ex
        .graph(0)
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());
    for query in [
        "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT n.caller_name ORDER BY n.caller_name LIMIT 2",
        "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT count(n) LIMIT 2",
        "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT toLower(n.caller_name) LIMIT 2",
        "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT n.caller_name LIMIT 257",
        "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' WITH DISTINCT n.caller_name AS name LIMIT 2 RETURN name",
    ] {
        let (result, access) = observe(|| ex.execute(query, None).unwrap());
        assert!(!result.rows.is_empty() || result.compact.is_some(), "{query}");
        assert!(access.iter().all(|event| !matches!(event, Access::Stream { hinted: true, .. })), "{query}: {access:?}");
    }
}
