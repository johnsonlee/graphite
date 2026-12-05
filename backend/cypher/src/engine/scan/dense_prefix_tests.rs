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
fn absent_fixed_fields_skip_ordered_index_proofs_but_reject_a_bad_required_string() {
    let saved = SavedCalls::new(1);
    let path = &saved.0;
    let queries = [false, true].map(|lower| {
        let literal = if lower { "missing-42" } else { "absent" };
        let filter = CALL_SITE_PROPS
            .map(|property| {
                let expr = if lower {
                    format!("toLower(coalesce(n.{property}, ''))")
                } else {
                    format!("n.{property}")
                };
                format!("{expr} CONTAINS '{literal}'")
            })
            .join(" OR ");
        format!("MATCH (n:CallSite) WHERE {filter} RETURN n.caller_class LIMIT 200")
    });
    let poll = || Ok::<_, ()>(());
    let mut graph = Graph::load(path).unwrap();
    assert!(graph.check_dense_outgoing_registration(poll, poll).unwrap());
    let graph = Arc::new(graph);
    for query in &queries {
        let result = Executor::single("source", graph.clone())
            .execute(query, None)
            .unwrap();
        assert!(result.rows.is_empty());
        assert!((0..4).all(|field| !graph.query_ordered_call_site_proven(field)));
    }
    let matching = queries[1].replace("missing-42", "small");
    let result = Executor::single("source", graph.clone())
        .execute(&matching, None)
        .unwrap();
    assert_eq!(result.rows.len(), 1);
    let offset = graph.node_offset(0).unwrap() + 5;
    drop(graph);
    let data_path = path.join("graph.nodedata");
    let mut data = std::fs::read(&data_path).unwrap();
    data[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(&data_path, data).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(path).unwrap();
    let mut damaged = Graph::load(path).unwrap();
    assert!(damaged
        .check_dense_outgoing_registration(poll, poll)
        .unwrap());
    let executor = Executor::single("source", Arc::new(damaged));
    for query in &queries {
        let result = executor.execute(query, None);
        assert!(
            matches!(result, Err(CypherError::Integrity { .. })),
            "{result:?}"
        );
    }
}

#[test]
fn certified_dense_prefix_refills_in_order_and_keeps_the_original_fallbacks() {
    let Some(ex) = executor() else { return };
    let graph = ex.graph(0);
    let ids = graph.ids_by_tag(TAG_CALL_SITE_NODE);
    assert!(ids.len() > 768);
    let mut plan = plan();
    plan.set_bounded_prefix(&ex, Some(201));
    let cold_plan = plan
        .prepare_checked_source(&ex, 0)
        .unwrap()
        .cs_plan
        .unwrap();
    let mut cold = CallSiteStream::new(graph, &cold_plan, plan.small_bounded_prefix).unwrap();
    assert_eq!(cold.next(&ex).unwrap(), Some(ids[0]));
    assert!(cold_plan.dense_indexed_or);
    assert_eq!(cold.offset, MERGE_FIRST_CHUNK);
    assert!(!graph.call_site_scalars_certified());
    // The alternate source replan has not certified selected columns itself.
    // Its raw filtering keeps the original full-chunk prerequisite.
    let unchecked_plan = plan.prepare_source(&ex, 0).unwrap().cs_plan.unwrap();
    assert!(!unchecked_plan.dense_indexed_or);
    let mut unchecked = CallSiteStream::new(graph, &unchecked_plan, true).unwrap();
    assert_eq!(unchecked.next(&ex).unwrap(), Some(ids[0]));
    assert_eq!(unchecked.offset, ids.len().min(SWEEP_CHUNK));
    assert!(graph
        .call_site_scalar_records_valid(|| ex.cancel.check())
        .unwrap());

    let mut source = plan
        .prepare_checked_source(&ex, 0)
        .unwrap()
        .cs_plan
        .unwrap();
    assert!(source.dense_indexed_or);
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
    let TagPlan::CallSite(tree) = &plan.tag_plans[TAG_CALL_SITE_NODE as usize] else {
        panic!("expected a CallSite predicate")
    };
    let mut predicates = Vec::new();
    tree.leaves(&mut predicates);
    let fallback = build_sweep_plan(0, graph, &predicates);
    assert!(!fallback.dense_indexed_or);
    assert!(tree.is_flat_or());
    assert_eq!(
        CallSiteStream::new(graph, &fallback, true).unwrap().want,
        SWEEP_CHUNK
    );
    source.dense_indexed_or = false;
    source.no_prefilter = true;
    source.call_site_candidates = Some(Candidates::Nodes(ids.to_vec()));
    assert_eq!(
        CallSiteStream::new(graph, &source, true).unwrap().want,
        SWEEP_CHUNK
    );
    source.call_site_candidates = None;
    let mut raw = CallSiteStream::new(graph, &source, true).unwrap();
    assert_eq!(raw.want, MERGE_FIRST_CHUNK);
    for &id in &ids[..MERGE_FIRST_CHUNK] {
        assert_eq!(raw.next(&ex).unwrap(), Some(id));
    }
    assert_eq!(raw.offset, MERGE_FIRST_CHUNK);
    assert_eq!(raw.next(&ex).unwrap(), Some(ids[MERGE_FIRST_CHUNK]));
    assert_eq!(raw.offset, MERGE_FIRST_CHUNK * 3);
    for bound in [None, Some(0), Some(MERGE_FIRST_CHUNK + 1), Some(usize::MAX)] {
        plan.set_bounded_prefix(&ex, bound);
        assert!(!plan.small_bounded_prefix);
        assert_eq!(
            CallSiteStream::new(graph, &source, plan.small_bounded_prefix)
                .unwrap()
                .want,
            SWEEP_CHUNK
        );
    }
    plan.relaxed = true;
    plan.set_bounded_prefix(&ex, Some(1));
    assert!(!plan.small_bounded_prefix);
    assert_eq!(
        CallSiteStream::new(graph, &source, plan.small_bounded_prefix)
            .unwrap()
            .want,
        SWEEP_CHUNK
    );
    plan.relaxed = false;
    for inherited in [false, true] {
        let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, 100);
        let token = if inherited {
            Arc::new(CancelToken {
                parent: Some(budget),
                ..CancelToken::default()
            })
        } else {
            budget
        };
        let budgeted = Executor::single("budgeted", ex.sources[0].graph.clone()).with_cancel(token);
        plan.set_bounded_prefix(&budgeted, Some(1));
        assert!(!plan.small_bounded_prefix);
        assert_eq!(
            CallSiteStream::new(graph, &source, plan.small_bounded_prefix)
                .unwrap()
                .want,
            SWEEP_CHUNK
        );
    }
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
        .prepare_checked_source(&ex, 0)
        .unwrap()
        .cs_plan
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
    let source = plan_template
        .prepare_checked_source(&ex, 0)
        .unwrap()
        .cs_plan
        .unwrap();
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
        Self::with_first_string(count, false)
    }

    fn with_first_string(count: usize, first_string: bool) -> Self {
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
        let nodes: Vec<_> = (0..count).map(|id| if first_string && id == 0 { json!({"id":id,"kind":"StringConstant","value":"first"}) } else {json!({
            "id":id, "kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]
        })}).collect();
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
            .prepare_checked_source(&ex, i as SourceIdx)
            .unwrap()
            .cs_plan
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
fn malformed_tail_fails_required_distinct_probe_and_full_scan_but_not_raw_prefix_or_count() {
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
    let distinct = "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT n.caller_name, n.callee_name LIMIT 1";
    // A compact prefix and its one-row probe consume at most the first 201
    // matching records. The malformed argc on id299 cannot affect that answer.
    let prefix = ex.execute(&format!("{QUERY} LIMIT 200"), None).unwrap();
    assert!(prefix.more);
    assert_eq!(prefix.compact.unwrap().values.len(), 200);
    let total = ex
        .execute("MATCH(n:CallSite) RETURN count(*) AS c", None)
        .unwrap();
    assert!(matches!(total.rows[0]["c"], Value::Int(300)));
    for query in [
        "MATCH(n:CallSite) WHERE id(n) = 299 RETURN n",
        "MATCH(n:CallSite) WHERE n.caller_name STARTS WITH 'Small' RETURN n",
        "RETURN 1 AS x UNION ALL MATCH (n:CallSite) RETURN n AS x",
        distinct.strip_suffix(" LIMIT 1").unwrap(),
    ] {
        assert!(
            matches!(ex.execute(query, None),
            Err(CypherError::Integrity { graph, node: Some(299), .. }) if graph == "bad"),
            "{query}"
        );
    }
    let none = ex
        .execute("MATCH(n:CallSite) RETURN n LIMIT 0", None)
        .unwrap();
    assert!(none.rows.is_empty() && none.more);
    // Even a one-key DISTINCT needs its suffix here: the probe has to establish
    // whether a second key exists.
    assert!(matches!(
        ex.execute(distinct, None),
        Err(CypherError::Integrity { .. })
    ));
    // Neither a pure expression nor the independent virtual Method inventory
    // acquires a legacy CallSite domain merely because the same graph is selected.
    assert!(matches!(
        ex.execute("RETURN 7 AS value", None).unwrap().rows[0]["value"],
        Value::Int(7)
    ));
    assert!(ex.execute("MATCH (m:Method) RETURN m.name", None).is_ok());
}

/// Execute the physical operator directly so request-wide admission cannot mask
/// whether a raw candidate beyond the consumer's stop boundary was validated.
fn corrupt_raw_graph(count: usize, first_string: bool) -> (SavedCalls, Arc<Graph>) {
    let saved = SavedCalls::with_first_string(count, first_string);
    let offset = Graph::load(&saved.0)
        .unwrap()
        .node_offset((count - 1) as u32)
        .unwrap();
    let path = saved.0.join("graph.nodedata");
    let mut data = std::fs::read(&path).unwrap();
    let argc = offset + 45;
    assert_eq!(&data[argc..argc + 4], &0i32.to_be_bytes());
    data[argc..argc + 4].copy_from_slice(&i32::MAX.to_be_bytes());
    std::fs::write(path, data).unwrap();
    let graph = Arc::new(Graph::load(&saved.0).unwrap());
    assert!(usable_index(&graph).is_none());
    (saved, graph)
}

fn scan_ids(ex: &Executor, query: &str, keep: usize) -> CypherResult<Vec<u32>> {
    let (patterns, predicate) = super::tests::parse_where(query);
    let plan = ScanPlan::build(&patterns, predicate.as_ref()).unwrap();
    let ev = Evaluator::new(ex, &ex.params);
    let mut out = Vec::new();
    plan.run_ids(ex, &ev, predicate.as_ref(), &mut |node| {
        out.push(node.id);
        Ok(out.len() < keep)
    })?;
    Ok(out)
}

#[test]
fn public_prefix_checks_posting_membership_but_only_consumed_lookups() {
    let saved = SavedCalls::new(4);
    let slots = saved.0.join("graph.nodeoffsets");
    let mut offsets = std::fs::read(&slots).unwrap();
    offsets[24..32].fill(0); // id2 remains a real occurrence, with no current lookup.
    std::fs::write(slots, offsets).unwrap();
    let graph = Arc::new(Graph::load(&saved.0).unwrap());
    let query = "MATCH(n:CallSite) WHERE n.caller_name STARTS WITH 'sm' RETURN id(n) AS id LIMIT 2";
    let ex = Executor::single("tail-hole", graph.clone());
    let prefix = ex.execute(query, None).unwrap();
    assert_eq!(prefix.rows.len(), 2);
    assert!(matches!(prefix.rows[0]["id"], Value::Int(0)));
    assert!(matches!(prefix.rows[1]["id"], Value::Int(1)));
    assert!(
        matches!(Executor::single("tail-hole", graph).with_probe().execute(query, None),
        Err(CypherError::Integrity { graph, node: Some(2), .. }) if graph == "tail-hole")
    );
}

#[test]
fn public_filtered_prefix_cannot_hide_an_omitted_first_occurrence_but_exact_hit_can_stop() {
    let saved = SavedCalls::new(4);
    let path = saved.0.join("graph.typeindex");
    let mut bytes = std::fs::read(&path).unwrap();
    let entry = 8 + TAG_CALL_SITE_NODE as usize * 13;
    assert_eq!(bytes[entry], TAG_CALL_SITE_NODE);
    assert_eq!(&bytes[entry + 1..entry + 5], &4i32.to_be_bytes());
    let start = i64::from_be_bytes(bytes[entry + 5..entry + 13].try_into().unwrap());
    bytes[entry + 1..entry + 5].copy_from_slice(&3i32.to_be_bytes());
    bytes[entry + 5..entry + 13].copy_from_slice(&(start + 4).to_be_bytes());
    std::fs::write(path, bytes).unwrap();
    let ex = Executor::single("omitted-first", Arc::new(Graph::load(&saved.0).unwrap()));
    for query in [
        "MATCH(n:CallSite) WHERE n.caller_name STARTS WITH 'sm' RETURN id(n) LIMIT 1",
        "MATCH(n:CallSite) WHERE id(n) = 0 RETURN n LIMIT 1",
        "MATCH(n:CallSite) WHERE id(n) = 1 RETURN count(*)",
    ] {
        assert!(
            matches!(ex.execute(query, None), Err(CypherError::Integrity { graph, reason, .. })
            if graph == "omitted-first" && reason == "physical occurrence missing from type index"),
            "{query}"
        );
    }
    let first = ex
        .execute(
            "MATCH(n:CallSite) WHERE id(n) = 1 RETURN id(n) AS id LIMIT 1",
            None,
        )
        .unwrap();
    assert_eq!(first.rows.len(), 1);
    assert!(matches!(first.rows[0]["id"], Value::Int(1)));
}

#[test]
fn dictionary_worker_cancellation_returns_no_partial_checked_fields() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let saved = SavedCalls::new(1);
    let dir = saved.0.join("dictionary");
    let names: Vec<_> = (0..8200).map(|i| format!("type{i:04}")).collect();
    let data = serde_json::json!({
        "version": 1, "methods": [{"declaringClass":"Small","name":"small",
            "parameterTypes":names,"returnType":"void"}], "nodes":[], "edges":[]
    });
    graphite_storage::interchange::import_json(data.to_string().as_bytes(), &dir).unwrap();
    let graph = Graph::load(&dir).unwrap();
    assert!(graph.strings().len() > 8192);
    let (patterns, predicate) =
        super::tests::parse_where("MATCH(n:CallSite) WHERE n.caller_name CONTAINS 'type' RETURN n");
    let plan = ScanPlan::build(&patterns, predicate.as_ref()).unwrap();
    let mut leaves = Vec::new();
    plan.tree.leaves(&mut leaves);
    let token = CancelToken::new();
    let chunks = AtomicUsize::new(0);
    let result = sweep_field_sets(&graph, &leaves, false, || {
        // This test is called from a libtest thread. Only the chunk scan runs
        // inside the Rayon pool; preparation and the final fold run outside.
        if rayon::current_thread_index().is_some() && chunks.fetch_add(1, Ordering::SeqCst) == 1 {
            token.cancel();
        }
        token.integrity_checkpoint()
    });
    assert!(matches!(result, Err(CypherError::Cancelled)));
    assert!(chunks.load(Ordering::SeqCst) >= 2);
}

#[test]
fn checked_stream_applies_each_wrapped_and_selected_value_conjunct_to_consumed_records() {
    let (_saved, graph) = corrupt_raw_graph(4, true);
    let ex = Executor::single("mixed", graph);
    let wrapped = "(toLower(coalesce(n.caller_name, '')) CONTAINS 'mall' OR toLower(coalesce(n.callee_name, '')) CONTAINS 'mall')";
    for (selected, expected) in [("Small", true), ("absent", false)] {
        let query = format!("MATCH (n) WHERE {wrapped} AND (n.caller_class = '{selected}' OR n.caller_class = 'other') RETURN n");
        let (patterns, predicate) = super::tests::parse_where(&query);
        let mut plan = ScanPlan::build(&patterns, predicate.as_ref()).unwrap();
        plan.set_bounded_prefix(&ex, Some(1));
        let mut emitted = Vec::new();
        let result = plan.run_inner(&ex, &Row::new(), &mut |value, _, verified| {
            let Value::Node(node) = value else {
                panic!("expected node")
            };
            emitted.push((node.id, verified));
            Ok(false)
        });
        if expected {
            // StringConstant 0 cannot match. The first CallSite satisfies both
            // groups; even the evaluator recheck is unnecessary for this row.
            assert!(!result.unwrap());
            assert_eq!(emitted, [(1, true)]);
        } else {
            // Empty dictionary hits do not excuse the reached malformed id3.
            assert!(emitted.is_empty());
            assert!(matches!(
                result,
                Err(CypherError::Integrity { node: Some(3), .. })
            ));
        }
    }
}

#[test]
fn raw_operator_checks_the_consumed_prefix_and_the_first_rejected_corrupt_candidate() {
    let (_saved, graph) = corrupt_raw_graph(300, false);
    let ex = Executor::single("calls", graph);
    let (prefix, checked) = observed_raw_ids(|| scan_ids(&ex, QUERY, 201));
    let expected = (0..201).collect::<Vec<_>>();
    assert_eq!(prefix.unwrap(), expected);
    assert_eq!(checked, expected);
    let q = "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH 'Small' RETURN n";
    // Caller names are 'small'. The class name 'Small' is present in the
    // dictionary, but none of the records can be discarded before its read.
    let (rejected, checked) = observed_raw_ids(|| scan_ids(&ex, q, 1));
    assert_eq!(checked, (0..300).collect::<Vec<_>>());
    assert!(matches!(
        rejected,
        Err(CypherError::Integrity {
            node: Some(299),
            ..
        })
    ));
    let (patterns, filter) = super::tests::parse_where(QUERY);
    let plan = ScanPlan::build(&patterns, filter.as_ref()).unwrap();
    let ev = Evaluator::new(&ex, &ex.params);
    let mut emitted = 0;
    let result = plan.run_nodes(
        &ex,
        &ev,
        filter.as_ref(),
        &["caller_name".into()],
        &mut |row, g| {
            assert_eq!(g.as_ref(), "calls");
            assert_eq!(row[0].as_str(), Some("small"));
            emitted += 1;
            Ok(true)
        },
    );
    assert_eq!(emitted, 299);
    assert!(matches!(
        result,
        Err(CypherError::Integrity {
            node: Some(299),
            ..
        })
    ));
}

#[test]
fn raw_operator_reports_missing_offset_only_when_its_type_posting_is_consumed() {
    let saved = SavedCalls::new(4);
    let path = saved.0.join("graph.nodeoffsets");
    let mut offsets = std::fs::read(&path).unwrap();
    let slot = &mut offsets[8 + 2 * 8..8 + 3 * 8];
    assert_ne!(slot, &[0u8; 8]);
    slot.fill(0);
    std::fs::write(path, offsets).unwrap();

    let graph = Arc::new(Graph::load(&saved.0).unwrap());
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), &[0, 1, 2, 3]);
    assert!(graph.node_offset(2).is_none());
    assert!(graph.node_offset(3).is_some());
    assert!(usable_index(&graph).is_none());
    let ex = Executor::single("missing-offset", graph);
    let (prefix, checked) = observed_raw_ids(|| scan_ids(&ex, QUERY, 2));
    assert_eq!(prefix.unwrap(), vec![0, 1]);
    assert_eq!(checked, vec![0, 1]);

    let (continued, checked) = observed_raw_ids(|| scan_ids(&ex, QUERY, 3));
    assert_eq!(checked, vec![0, 1, 2]);
    assert!(
        matches!(continued, Err(CypherError::Integrity { graph, node: Some(2), .. }) if graph == "missing-offset")
    );
}

#[test]
fn raw_operator_merge_selects_low_other_type_before_corrupt_call_site_head() {
    let (_saved, graph) = corrupt_raw_graph(2, true);
    let ex = Executor::single("mixed", graph);
    let q = "MATCH (n) WHERE n.value STARTS WITH 'first' OR n.caller_name STARTS WITH '' RETURN n";
    let (prefix, events) = observe(|| scan_ids(&ex, q, 1));
    assert_eq!(prefix.unwrap(), vec![0]);
    // The bad CallSite ID was buffered while seeding the multi-type merge.
    assert!(events.contains(&Access::Refill {
        source: 0,
        input: 1
    }));
    assert!(raw_ids(&events).is_empty());
    let (continued, checked) = observed_raw_ids(|| scan_ids(&ex, q, 2));
    assert_eq!(checked, vec![1]);
    assert!(matches!(
        continued,
        Err(CypherError::Integrity { node: Some(1), .. })
    ));
}

#[test]
fn raw_operator_preserves_cancellation_deadline_and_existing_work_budget() {
    let (_saved, graph) = corrupt_raw_graph(8, false);
    let ex = Executor::single("calls", graph.clone());
    assert_eq!(scan_ids(&ex, QUERY, 1).unwrap(), vec![0]);
    let expired = CancelToken::child_with_limits(CancelToken::with_timeout(0), 60_000, 100);
    let ex = Executor::single("calls", graph.clone()).with_cancel(expired);
    assert!(matches!(
        scan_ids(&ex, QUERY, 1),
        Err(CypherError::Timeout(0))
    ));
    let exhausted = CancelToken::child_with_limits(CancelToken::new(), 60_000, 0);
    let bounded = Executor::single("calls", graph.clone()).with_cancel(exhausted);
    assert!(matches!(
        scan_ids(&bounded, QUERY, 1),
        Err(CypherError::BudgetExceeded(0))
    ));
    let parent = CancelToken::new();
    let child = CancelToken::child_with_limits(parent.clone(), 60_000, 100);
    parent.cancel();
    let ex = Executor::single("calls", graph).with_cancel(child);
    assert!(matches!(
        scan_ids(&ex, QUERY, 1),
        Err(CypherError::Cancelled)
    ));
}

// Capture only this test thread's actual stream construction and input slices
// selected before filtering. Source preparation may run in parallel; consumption remains on the caller.
#[derive(Debug, PartialEq)]
enum Access {
    RawCandidate {
        source: SourceIdx,
        id: u32,
    },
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

pub(super) fn observe_raw_candidate(source: SourceIdx, id: u32) {
    ACCESSES.with(|events| {
        if let Some(events) = events.borrow_mut().as_mut() {
            events.push(Access::RawCandidate { source, id });
        }
    });
}

fn raw_ids(events: &[Access]) -> Vec<u32> {
    events
        .iter()
        .filter_map(|event| match event {
            Access::RawCandidate { source: 0, id } => Some(*id),
            _ => None,
        })
        .collect()
}

pub(in crate::engine) fn observed_raw_ids<T>(f: impl FnOnce() -> T) -> (T, Vec<u32>) {
    let (result, events) = observe(f);
    (result, raw_ids(&events))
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

#[test]
fn distinct_prefix_completes_provenance_when_its_first_column_is_not_text() {
    use crate::semantics::value_key;
    let Some(ex) = executor() else { return };
    for key in ["unrecorded_property", "id"] {
        let projection = format!("MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT n.{key} AS value, n.callee_name");
        let full = ex.execute(&projection, None).unwrap();
        let limited = ex.execute(&format!("{projection} LIMIT 1"), None).unwrap();
        assert_eq!(limited.rows.len(), 1);
        let row = &limited.rows[0];
        let expected = full
            .rows
            .iter()
            .find(|candidate| {
                value_key(&candidate["value"]) == value_key(&row["value"])
                    && candidate["n.callee_name"].as_str() == row["n.callee_name"].as_str()
            })
            .expect("limited row is one of the complete results");
        assert_eq!(
            super::super::pipeline::QueryResult::graph_ids(expected),
            ["first", "second"]
        );
        assert_eq!(
            super::super::pipeline::QueryResult::graph_ids(&limited.rows[0]),
            ["first", "second"],
            "{key}"
        );
    }
}

#[test]
fn shared_distinct_projection_checks_only_selected_strings_in_projection_order() {
    let saved = SavedCalls::new(2);
    let offset = Graph::load(&saved.0).unwrap().node_offset(0).unwrap();
    let path = saved.0.join("graph.nodedata");
    let mut bytes = std::fs::read(&path).unwrap();
    for (field, sid) in [(21, u32::MAX), (25, u32::MAX - 1)] {
        bytes[offset + field..offset + field + 4].copy_from_slice(&sid.to_be_bytes());
    }
    std::fs::write(path, bytes).unwrap();
    let graph = Arc::new(Graph::load(&saved.0).unwrap());
    let ex = Executor::new(
        ["first", "second"]
            .map(|id| Source {
                id: Arc::from(id),
                graph: graph.clone(),
            })
            .into(),
        true,
    );
    let run = |projection| {
        ex.execute(
            &format!("MATCH (n:CallSite) WHERE n.caller_name STARTS WITH 'sm' RETURN DISTINCT {projection} LIMIT 1"),
            None,
        )
    };
    let result = run("n.caller_class AS owner, n.caller_name AS method").unwrap();
    assert_eq!(result.rows[0]["owner"].as_str(), Some("Small"));
    assert_eq!(result.rows[0]["method"].as_str(), Some("small"));
    assert_eq!(
        crate::engine::QueryResult::graph_ids(&result.rows[0]),
        ["first", "second"]
    );
    for (projection, sid) in [
        ("n.callee_name, n.callee_class", u32::MAX - 1),
        ("n.callee_class, n.callee_name", u32::MAX),
    ] {
        let error = run(projection).expect_err("selected malformed string");
        assert!(matches!(
            error,
            CypherError::Integrity { node: Some(0), reason, .. } if reason == format!("invalid string ID {sid}")
        ));
    }
}

#[test]
fn limited_distinct_uses_the_projection_that_owns_the_duplicate_alias() {
    let saved = SavedCalls::new(2);
    let graph = Arc::new(Graph::load(&saved.0).unwrap());
    let ex = Executor::new(
        ["first", "second"]
            .map(|id| Source {
                id: Arc::from(id),
                graph: graph.clone(),
            })
            .into(),
        true,
    );
    for effective in ["n.callee_name", "toLower(n.callee_name)"] {
        let query = format!(
            "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH 'sm' RETURN DISTINCT n.caller_class AS shared, {effective} AS shared"
        );
        let full = ex.execute(&query, None).unwrap();
        let limited = ex.execute(&format!("{query} LIMIT 1"), None).unwrap();
        assert_eq!(limited.columns, full.columns);
        assert_eq!(limited.rows.len(), 1);
        assert_eq!(limited.rows[0]["shared"].as_str(), Some("small"));
        assert_eq!(rows_snapshot(&limited.rows), rows_snapshot(&full.rows));
        assert_eq!(
            crate::engine::QueryResult::graph_ids(&limited.rows[0]),
            ["first", "second"]
        );
    }
}

const DISTINCT_QUERY: &str = "MATCH (n:CallSite) WHERE n.caller_name STARTS WITH '' RETURN DISTINCT n.caller_class AS owner, n.caller_name AS method, n.callee_class, n.callee_name SKIP 1 LIMIT 2";

#[test]
fn bounded_distinct_preserves_complete_rows_and_second_source_provenance() {
    let Some(ex) = executor() else { return };
    assert!(!ex.graph(0).call_site_scalars_certified());
    let (cold, cold_access) = observe(|| ex.execute(DISTINCT_QUERY, None).unwrap());
    assert_eq!(cold.rows.len(), 2);
    assert!(cold.more);
    assert!(cold.compact.is_none());
    // Selected-column proofs never publish the stronger all-scalar certificate;
    // provenance replay still intersects WHERE with the selected caller classes.
    assert!(!ex.graph(0).call_site_scalars_certified());
    assert_eq!(
        cold_access[0],
        Access::Stream {
            source: 0,
            hinted: false,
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
            hinted: false,
            want: SWEEP_CHUNK
        }
    );
    assert_eq!(
        access[1],
        Access::Refill {
            source: 0,
            input: ex
                .graph(0)
                .ids_by_tag(TAG_CALL_SITE_NODE)
                .len()
                .min(SWEEP_CHUNK)
        }
    );
    // Reaching source 1 is mandatory provenance work, not the bounded first pass.
    // Neither first-pass nor second-pass DISTINCT streams use the compact hint.
    let streams: Vec<_> = access
        .iter()
        .filter_map(|a| match a {
            Access::Stream { source, hinted, .. } => Some((*source, *hinted)),
            _ => None,
        })
        .collect();
    assert_eq!(streams, [(0, false), (0, false), (1, false)]);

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
            hinted: false,
            want: SWEEP_CHUNK
        }
    );
}

#[test]
fn bounded_distinct_keeps_budget_charges_and_cancellation() {
    let Some(ex) = executor() else { return };
    let replay = |inherited, limit, warm| {
        // Both source aliases share this fresh graph. A previous provenance pass
        // must not warm the cold arm or a later budget case.
        let fresh = executor().expect("fixture available");
        assert!(!fresh.graph(0).call_site_scalars_certified());
        if warm {
            assert!(fresh
                .graph(0)
                .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
                .unwrap());
        }
        let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
        let token = if inherited {
            Arc::new(CancelToken {
                parent: Some(budget.clone()),
                ..CancelToken::default()
            })
        } else {
            budget.clone()
        };
        let executor = Executor::new(fresh.sources.clone(), true)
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
            cold.push(replay(inherited, limit, false));
        }
    }
    assert!(cold.iter().any(|(result, _, _)| result.is_ok()));
    for ((inherited, limit), (expected, _, expected_work)) in [false, true]
        .into_iter()
        .flat_map(|inherited| limits.into_iter().map(move |limit| (inherited, limit)))
        .zip(cold)
    {
        let (actual, access, consumed) = replay(inherited, limit, true);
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

fn prepared_postings(tag: u8) -> Prepared {
    Prepared {
        source: 0,
        cs_plan: None,
        streams: vec![PreparedStream::Whole {
            tag,
            verified: true,
        }],
    }
}

#[test]
fn prepared_scan_cadence_checks_empty_early_and_exhausted_results_before_success() {
    let Some(ex) = executor() else { return };
    let tag = (0..graphite_storage::node::TAG_COUNT as u8)
        .filter(|&tag| !ex.graph(0).ids_by_tag(tag).is_empty())
        .min_by_key(|&tag| ex.graph(0).ids_by_tag(tag).len())
        .unwrap();
    let count = ex.graph(0).ids_by_tag(tag).len();
    let source = ex.sources[0].clone();
    let plan = plan();
    for stop_early in [false, true] {
        let parent = CancelToken::new();
        let child = CancelToken::child_with_limits(parent.clone(), 60_000, u64::MAX);
        let ex = Executor::single("first", source.graph.clone()).with_cancel(child);
        let mut seen = 0;
        let result =
            plan.sweep_prepared(&ex, &Row::new(), prepared_postings(tag), &mut |_, _, _| {
                seen += 1;
                if stop_early || seen == count {
                    parent.timeout(42);
                }
                Ok(!stop_early)
            });
        assert!(matches!(result, Err(CypherError::Timeout(42))));
        assert_eq!(seen, if stop_early { 1 } else { count });
    }
    let ex = ex.with_cancel(CancelToken::with_timeout(0));
    let empty = Prepared {
        source: 0,
        cs_plan: None,
        streams: vec![],
    };
    assert!(matches!(
        plan.sweep_prepared(&ex, &Row::new(), empty, &mut |_, _, _| panic!(
            "empty scan emitted a row"
        )),
        Err(CypherError::Timeout(0))
    ));
}

#[test]
fn prepared_scan_cadence_keeps_cold_and_proven_prefix_work_units_and_order() {
    let Some(ex) = executor() else { return };
    let graph = &ex.sources[0].graph;
    let ids = &graph.ids_by_tag(TAG_CALL_SITE_NODE)[..3];
    let plan = plan();
    // Each candidate costs one tick; the first tick also performs its original poll.
    for limit in [4, 4, 3] {
        let token = CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
        let ex = Executor::single("first", graph.clone()).with_cancel(token);
        let mut rows = Vec::new();
        let result = plan.sweep_prepared(
            &ex,
            &Row::new(),
            prepared_postings(TAG_CALL_SITE_NODE),
            &mut |value, _, _| {
                let Value::Node(node) = value else {
                    panic!("expected node")
                };
                rows.push(node.id);
                Ok(rows.len() < 3)
            },
        );
        if limit == 4 {
            assert!(!result.unwrap());
            assert_eq!(rows, ids);
        } else {
            assert!(matches!(result, Err(CypherError::BudgetExceeded(3))));
            assert_eq!(rows, &ids[..2]);
        }
    }
}

const WHOLE_SKIP_QUERY: &str =
    "MATCH (n) WHERE n.caller_name STARTS WITH 'sm' RETURN n.caller_name AS name";

#[test]
fn checked_posting_sweep_skips_only_completed_sources_and_preserves_results_on_reload() {
    use graphite_storage::node::TAG_STRING_CONSTANT;
    let saved = SavedCalls::with_first_string(3, true);
    let ex = Executor::single("first", Arc::new(Graph::load(&saved.0).unwrap()));
    let (patterns, filter) = super::tests::parse_where(WHOLE_SKIP_QUERY);
    let plan = ScanPlan::build(&patterns, filter.as_ref()).unwrap();
    let has_string = |ex: &Executor| {
        plan.prepare_checked_source(ex, 0)
            .unwrap()
            .streams
            .iter()
            .any(|stream| {
                matches!(
                    stream,
                    PreparedStream::Whole {
                        tag: TAG_STRING_CONSTANT,
                        ..
                    }
                )
            })
    };
    assert!(has_string(&ex));
    assert_eq!(scan_ids(&ex, WHOLE_SKIP_QUERY, 1).unwrap(), [1]);
    // Exact dense tag ownership already proves String cannot expose caller_name.
    assert!(!has_string(&ex));
    assert_eq!(scan_ids(&ex, WHOLE_SKIP_QUERY, usize::MAX).unwrap(), [1, 2]);
    assert!(!has_string(&ex));
    assert_eq!(scan_ids(&ex, WHOLE_SKIP_QUERY, usize::MAX).unwrap(), [1, 2]);

    let cross = Executor::new(
        ["first", "second"]
            .map(|id| Source {
                id: id.into(),
                graph: ex.sources[0].graph.clone(),
            })
            .into(),
        true,
    )
    .with_compact()
    .with_probe();
    let result = cross
        .execute(&format!("{WHOLE_SKIP_QUERY} LIMIT 3"), None)
        .unwrap();
    assert!(result.more);
    let rows = result.compact.unwrap();
    assert_eq!(
        rows.graph_ids
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>(),
        ["first", "first", "second"]
    );
    assert_eq!(
        rows.values
            .iter()
            .map(|row| row[0].as_str())
            .collect::<Vec<_>>(),
        [Some("small"); 3]
    );

    // Same pathname and source name, but String 0 now looks up the CallSite at 1.
    let path = saved.0.join("graph.nodeoffsets");
    let mut offsets = std::fs::read(&path).unwrap();
    offsets.copy_within(16..24, 8);
    let staged = saved.0.join("offsets.new");
    std::fs::write(&staged, offsets).unwrap();
    std::fs::rename(staged, path).unwrap();
    let next = Executor::single("first", Arc::new(Graph::load(&saved.0).unwrap()));
    for _ in 0..2 {
        assert!(has_string(&next));
        assert_eq!(
            scan_ids(&next, WHOLE_SKIP_QUERY, usize::MAX).unwrap(),
            [0, 1, 2]
        );
    }
    assert!(!has_string(&ex));
}

#[test]
fn checked_posting_sweep_keeps_failed_sources_unproved_and_honors_warm_cancellation() {
    use graphite_storage::node::TAG_STRING_CONSTANT;
    let (_dir, graph) = corrupt_raw_graph(4, true);
    let ex = Executor::single("bad-tail", graph);
    assert_eq!(scan_ids(&ex, WHOLE_SKIP_QUERY, 1).unwrap(), [1]);
    assert!(!ex.graph(0).postings_retain_kind(TAG_STRING_CONSTANT));
    assert!(matches!(
        scan_ids(&ex, WHOLE_SKIP_QUERY, usize::MAX),
        Err(CypherError::Integrity { node: Some(3), .. })
    ));
    assert!(!ex.graph(0).postings_retain_kind(TAG_STRING_CONSTANT));
    let good = SavedCalls::with_first_string(4, true);
    let ex = Executor::single("good", Arc::new(Graph::load(&good.0).unwrap()));
    assert_eq!(
        scan_ids(&ex, WHOLE_SKIP_QUERY, usize::MAX).unwrap(),
        [1, 2, 3]
    );
    assert!(ex.graph(0).proven_dense_posting_tags().is_some());
    ex.cancel.cancel();
    assert!(matches!(
        scan_ids(&ex, WHOLE_SKIP_QUERY, usize::MAX),
        Err(CypherError::Cancelled)
    ));
}

#[test]
fn checked_posting_sweep_preserves_cold_and_warm_work_charges_with_parent_budgets() {
    use graphite_storage::node::TAG_STRING_CONSTANT;
    let saved = SavedCalls::with_first_string(5, true);
    let compare = |warm, parent_only, limit| {
        let graph = Arc::new(Graph::load(&saved.0).unwrap());
        if warm {
            let ex = Executor::single("warm", graph.clone());
            assert_eq!(
                scan_ids(&ex, WHOLE_SKIP_QUERY, usize::MAX).unwrap(),
                [1, 2, 3, 4]
            );
        }
        assert!(!graph.postings_retain_kind(TAG_STRING_CONSTANT));
        let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, limit);
        let token = if parent_only {
            Arc::new(CancelToken {
                parent: Some(budget.clone()),
                ..CancelToken::default()
            })
        } else {
            budget.clone()
        };
        let ex = Executor::single("budget", graph).with_cancel(token);
        let result = scan_ids(&ex, WHOLE_SKIP_QUERY, usize::MAX).map_err(|e| e.to_string());
        let work = budget
            .work
            .as_ref()
            .unwrap()
            .consumed
            .load(std::sync::atomic::Ordering::Relaxed);
        (result, work)
    };
    for parent in [false, true] {
        for limit in [0, 1_000] {
            let cold = compare(false, parent, limit);
            if limit == 0 {
                assert!(cold.0.is_err());
            } else {
                assert_eq!(cold.0.as_ref().unwrap(), &[1, 2, 3, 4]);
            }
            assert_eq!(compare(true, parent, limit), cold);
        }
    }
}
