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
    let dir = std::env::var_os("GRAPHITE_INDEX_FIXTURE")?;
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
    plan.set_compact_bound(&ex, Some(201));
    let (tree, _) = plan.call_site.as_ref().unwrap();
    let mut source = plan.prepare_callsite_source(&ex, 0, tree).unwrap();
    assert!(source.dense_indexed_or);
    let mut cold = CallSiteStream::new(graph, &source, plan.small_compact_prefix).unwrap();
    assert_eq!(cold.next(&ex).unwrap(), Some(ids[0]));
    assert_eq!(cold.offset, ids.len().min(SWEEP_CHUNK));
    assert!(!graph.call_site_scalars_certified());
    assert!(graph
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());

    let mut warm = CallSiteStream::new(graph, &source, plan.small_compact_prefix).unwrap();
    for &id in &ids[..256] {
        assert_eq!(warm.next(&ex).unwrap(), Some(id));
    }
    assert_eq!(warm.offset, 256);
    assert_eq!(warm.next(&ex).unwrap(), Some(ids[256]));
    assert_eq!(warm.offset, 768);

    for bound in [None, Some(0), Some(257), Some(usize::MAX)] {
        plan.set_compact_bound(&ex, bound);
        let mut full = CallSiteStream::new(graph, &source, plan.small_compact_prefix).unwrap();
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
                plan.set_compact_bound(&budget_ex, requested);
                assert!(!plan.small_compact_prefix);
                let mut stream =
                    CallSiteStream::new(budget_ex.graph(0), &source, plan.small_compact_prefix)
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
    let p = plan();
    let src = p
        .prepare_callsite_source(&ex, 0, &p.call_site.as_ref().unwrap().0)
        .unwrap();
    assert!(src.dense_indexed_or);
    let mut stream = CallSiteStream::new(&graph, &src, true).unwrap();
    assert!(stream.next(&ex).unwrap().is_some());
    assert_eq!(stream.offset, 300);
}
