use super::*;
use crate::engine::{CancelToken, CheckedAdjacency};
use crate::CypherError;
use std::sync::{mpsc, Arc};
use std::time::Duration;

struct Saved(std::path::PathBuf);
impl Drop for Saved {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(bad_call: bool, bad_unused_string: bool) -> (Saved, Arc<Graph>) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "graphite-cold-scan-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let method = serde_json::json!({"declaringClass":"Caller","name":"live","parameterTypes":[],"returnType":"void"});
    let input = serde_json::json!({"version":1,"methods":[method],"nodes":[
        {"id":0,"kind":"StringConstant","value":"unused"},
        {"id":1,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]},
        {"id":2,"kind":"CallSite","caller":method,"callee":method,"line":2,"receiver":null,"arguments":[]}
    ],"edges":[]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
    if bad_call || bad_unused_string {
        let graph = Graph::load(&path).unwrap();
        let mut bytes = std::fs::read(path.join("graph.nodedata")).unwrap();
        if bad_call {
            let offset = graph.node_offset(2).unwrap() + 9; // caller name SID
            bytes[offset..offset + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        }
        if bad_unused_string {
            let offset = graph.node_offset(0).unwrap() + 5;
            bytes[offset..offset + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        }
        drop(graph);
        std::fs::write(path.join("graph.nodedata"), bytes).unwrap();
    }
    let graph = Arc::new(Graph::load(&path).unwrap());
    (Saved(path), graph)
}

fn executor(graph: &Arc<Graph>, owner: &Arc<CheckedAdjacency>) -> Executor {
    Executor::single("service", graph.clone()).with_checked_adjacency(vec![owner.clone()])
}

fn plan(ex: &Executor, term: &str) -> ScanPlan {
    let query = format!("MATCH (n) WHERE n.caller_name CONTAINS '{term}' RETURN n");
    let (patterns, filter) = super::tests::parse_where(&query);
    let mut plan = ScanPlan::build(&patterns, filter.as_ref()).unwrap();
    // The existing bounded-prefix path declines eager scalar certification.
    plan.set_bounded_prefix(ex, Some(1));
    plan
}

fn sweep(ex: &Executor, term: &str, emit: &mut Emit<'_>) -> CypherResult<bool> {
    let plan = plan(ex, term);
    ex.sources[0].membership(ex, None)?;
    let prepared = plan.prepare_checked_source(ex, 0)?;
    assert!(prepared.cs_plan.as_ref().unwrap().no_prefilter);
    plan.sweep_prepared(ex, &Row::new(), prepared, emit)
}

#[test]
fn cold_scan_wait_observes_controls_before_owner_completion() {
    let (_saved, graph) = fixture(false, false);
    for timeout in [false, true] {
        let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
        let held = owner.cold_scan_guard(|| Ok(())).unwrap().unwrap();
        let token = CancelToken::new();
        let (waiting_tx, waiting_rx) = mpsc::sync_channel(0);
        let (continue_tx, continue_rx) = mpsc::sync_channel(0);
        std::thread::scope(|scope| {
            let waiting_owner = owner.clone();
            let waiting_token = token.clone();
            let worker = scope.spawn(move || {
                let mut checks = 0;
                waiting_owner
                    .cold_scan_guard(|| {
                        checks += 1;
                        if checks == 2 {
                            // The owner's guard is still held, so the first timed
                            // acquisition has actually failed before this signal.
                            waiting_tx.send(()).unwrap();
                            continue_rx.recv().unwrap();
                            if timeout {
                                return CancelToken::with_timeout(0).integrity_checkpoint();
                            }
                        }
                        waiting_token.integrity_checkpoint()
                    })
                    .map(|guard| guard.is_some())
            });
            waiting_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            if !timeout {
                token.cancel();
            }
            continue_tx.send(()).unwrap();
            let result = worker.join().unwrap();
            if timeout {
                assert!(matches!(result, Err(CypherError::Timeout(0))));
            } else {
                assert!(matches!(result, Err(CypherError::Cancelled)));
            }
        });
        drop(held);
        assert!(owner.cold_scan_guard(|| Ok(())).unwrap().is_some());
    }
}

#[test]
fn cold_scan_waiter_reuses_completed_scheduling_after_actual_contention() {
    let (_saved, graph) = fixture(false, false);
    let owner = Arc::new(CheckedAdjacency::new(graph));
    let leader = owner.cold_scan_guard(|| Ok(())).unwrap().unwrap();
    let (waiting_tx, waiting_rx) = mpsc::sync_channel(0);
    let (continue_tx, continue_rx) = mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let waiting_owner = owner.clone();
        let worker = scope.spawn(move || {
            let mut checks = 0;
            waiting_owner
                .cold_scan_guard(|| {
                    checks += 1;
                    if checks == 2 {
                        waiting_tx.send(()).unwrap();
                        continue_rx.recv().unwrap();
                    }
                    Ok(())
                })
                .map(|guard| guard.is_none())
        });
        waiting_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        leader.finish();
        continue_tx.send(()).unwrap();
        assert!(worker.join().unwrap().unwrap());
    });
}

#[test]
fn cold_scan_completion_is_scheduling_only_and_partial_owners_can_retry() {
    let (_saved, graph) = fixture(false, true);
    let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
    drop(owner.cold_scan_guard(|| Ok(())).unwrap().unwrap());
    assert!(owner.cold_scan_guard(|| Ok(())).unwrap().is_some());
    let ex = executor(&graph, &owner);
    assert!(sweep(&ex, "missing", &mut |_, _, _| panic!("no match")).unwrap());
    assert!(owner
        .cold_scan_guard(|| panic!("completed scheduling bypasses waiting"))
        .unwrap()
        .is_none());
    // The skipped StringConstant needed framing only. The completed scheduling
    // hint cannot turn its invalid, subsequently requested value into success.
    assert!(matches!(
        ex.execute("MATCH(n:StringConstant) RETURN n.value", None),
        Err(CypherError::Integrity { .. })
    ));
    assert!(sweep(&ex, "missing", &mut |_, _, _| panic!("no match")).unwrap());
}

#[test]
fn cold_scan_releases_before_reentrant_emit_and_keeps_prefix_laziness() {
    let (_saved, graph) = fixture(true, false);
    let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
    let ex = executor(&graph, &owner);
    let mut emitted = Vec::new();
    assert!(!sweep(&ex, "live", &mut |value, _, _| {
        let Value::Node(node) = value else {
            panic!("node expected")
        };
        emitted.push(node.id);
        // The nested scan uses the very same owner. A gate held through emit
        // would time out rather than returning the valid first node.
        let nested = executor(&graph, &owner).with_cancel(CancelToken::with_timeout(1_000));
        let mut nested_ids = Vec::new();
        assert!(!sweep(&nested, "live", &mut |value, _, _| {
            let Value::Node(node) = value else {
                panic!("node expected")
            };
            nested_ids.push(node.id);
            Ok(false)
        })?);
        assert_eq!(nested_ids, [1]);
        Ok(false)
    })
    .unwrap());
    assert_eq!(emitted, [1]);
    assert!(owner.cold_scan_guard(|| Ok(())).unwrap().is_some());
    // A later full read consumes the damaged second call and must still fail.
    for _ in 0..2 {
        assert!(matches!(
            sweep(&ex, "missing", &mut |_, _, _| panic!("no match")),
            Err(CypherError::Integrity { reason, .. }) if reason.contains("invalid string ID")
        ));
        assert!(owner.cold_scan_guard(|| Ok(())).unwrap().is_some());
    }
}

#[test]
fn cold_scan_generation_ownership_and_work_budget_fallback_remain_independent() {
    let (_saved, graph) = fixture(false, false);
    let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
    let held = owner.cold_scan_guard(|| Ok(())).unwrap().unwrap();
    let ordinary = executor(&graph, &owner);
    let plan = plan(&ordinary, "live");
    let prepared = plan.prepare_checked_source(&ordinary, 0).unwrap();
    let budget = CancelToken::child_with_limits(CancelToken::new(), 1_000, 0);
    let ex = executor(&graph, &owner).with_cancel(budget);
    // Exercise the sweep itself, rather than failing in earlier membership work.
    // A budgeted scan must not wait for the held gate or move its first work tick.
    assert!(matches!(
        plan.sweep_prepared(&ex, &Row::new(), prepared, &mut |_, _, _| panic!(
            "zero budget"
        )),
        Err(CypherError::BudgetExceeded(0))
    ));
    let (_other_saved, other_graph) = fixture(false, false);
    let mismatched = executor(&other_graph, &owner).with_cancel(CancelToken::with_timeout(1_000));
    assert!(sweep(&mismatched, "missing", &mut |_, _, _| panic!("no match")).unwrap());
    drop(held);
    let old = executor(&graph, &owner);
    assert!(sweep(&old, "missing", &mut |_, _, _| panic!("no match")).unwrap());
    let replacement_owner = Arc::new(CheckedAdjacency::new(other_graph.clone()));
    assert!(owner.cold_scan_guard(|| Ok(())).unwrap().is_none());
    assert!(replacement_owner
        .cold_scan_guard(|| Ok(()))
        .unwrap()
        .is_some());
    // The same public service name does not bind either scheduling hint to the other graph.
    let replacement = executor(&other_graph, &replacement_owner);
    assert!(sweep(&replacement, "missing", &mut |_, _, _| panic!("no match")).unwrap());
    assert!(sweep(&old, "missing", &mut |_, _, _| panic!("no match")).unwrap());
}
