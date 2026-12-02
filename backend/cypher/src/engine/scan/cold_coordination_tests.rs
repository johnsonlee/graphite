use super::*;
use crate::engine::{CancelToken, CheckedAdjacency};
use crate::CypherError;
use std::sync::{mpsc, Arc};
use std::time::Duration;

thread_local! {
    static GATE_CHECK: std::cell::RefCell<Option<Box<dyn FnMut()>>> = const {
        std::cell::RefCell::new(None)
    };
}

pub(super) fn observe_gate_check() {
    GATE_CHECK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook();
        }
    });
}

struct Saved(std::path::PathBuf);
impl Drop for Saved {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(bad_call: bool, bad_unused_string: bool) -> (Saved, Arc<Graph>) {
    fixture_with_calls(2, bad_call, bad_unused_string)
}

fn fixture_with_calls(
    calls: usize,
    bad_call: bool,
    bad_unused_string: bool,
) -> (Saved, Arc<Graph>) {
    fixture_records(calls, bad_call, bad_unused_string, 0)
}

fn fixture_records(
    calls: usize,
    bad_call: bool,
    bad_unused_string: bool,
    quiet_prefix: usize,
) -> (Saved, Arc<Graph>) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "graphite-cold-scan-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let method = serde_json::json!({"declaringClass":"Caller","name":"live","parameterTypes":[],"returnType":"void"});
    let quiet = serde_json::json!({"declaringClass":"Caller","name":"quiet","parameterTypes":[],"returnType":"void"});
    let mut nodes = vec![serde_json::json!({"id":0,"kind":"StringConstant","value":"unused"})];
    nodes.extend((1..=calls).map(|id| serde_json::json!({
        "id":id,"kind":"CallSite","caller":if id <= quiet_prefix { &quiet } else { &method },"callee":method,
        "line":id,"receiver":null,"arguments":[]
    })));
    let input = serde_json::json!({"version":1,"methods":[method,quiet],"nodes":nodes,"edges":[]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
    if bad_call || bad_unused_string {
        let graph = Graph::load(&path).unwrap();
        let mut bytes = std::fs::read(path.join("graph.nodedata")).unwrap();
        if bad_call {
            let offset = graph.node_offset(calls as u32).unwrap() + 9; // caller name SID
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
    let (_saved, graph) = fixture_with_calls(MERGE_FIRST_CHUNK + 1, false, true);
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
    let (_saved, graph) = fixture_records(MERGE_FIRST_CHUNK + 2, true, false, MERGE_FIRST_CHUNK);
    let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
    let ex = executor(&graph, &owner);
    let checks = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = checks.clone();
    GATE_CHECK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || observed.set(observed.get() + 1)));
    });
    let mut emitted = Vec::new();
    assert!(!sweep(&ex, "live", &mut |value, _, _| {
        let Value::Node(node) = value else {
            panic!("node expected")
        };
        assert!(
            checks.get() >= 2,
            "outer sweep must acquire before emitting"
        );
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
        assert_eq!(nested_ids, [MERGE_FIRST_CHUNK as u32 + 1]);
        Ok(false)
    })
    .unwrap());
    GATE_CHECK.with_borrow_mut(|hook| *hook = None);
    assert_eq!(emitted, [MERGE_FIRST_CHUNK as u32 + 1]);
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
    let (_saved, graph) = fixture_with_calls(MERGE_FIRST_CHUNK + 1, false, false);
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
    let (_other_saved, other_graph) = fixture_with_calls(MERGE_FIRST_CHUNK + 1, false, false);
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

#[test]
fn cold_scan_short_positive_never_waits_on_an_occupied_gate() {
    let (_saved, graph) = fixture(true, false);
    let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
    let held = owner.cold_scan_guard(|| Ok(())).unwrap().unwrap();
    let ex = executor(&graph, &owner).with_cancel(CancelToken::with_timeout(1_000));
    let mut ids = Vec::new();
    assert!(!sweep(&ex, "live", &mut |value, _, _| {
        let Value::Node(node) = value else {
            panic!("node expected")
        };
        ids.push(node.id);
        Ok(false)
    })
    .unwrap());
    assert_eq!(ids, [1]);
    drop(held);
    assert!(owner.cold_scan_guard(|| Ok(())).unwrap().is_some());
    let (_short_saved, short_graph) = fixture(false, false);
    let short_owner = Arc::new(CheckedAdjacency::new(short_graph.clone()));
    let short = executor(&short_graph, &short_owner);
    assert!(sweep(&short, "missing", &mut |_, _, _| panic!("no match")).unwrap());
    // Even complete short-source exhaustion never acquired/published the gate.
    assert!(short_owner.cold_scan_guard(|| Ok(())).unwrap().is_some());
}

#[test]
fn cold_scan_waits_only_after_the_initial_batch_and_cancellation_can_retry() {
    let (_saved, graph) = fixture_with_calls(MERGE_FIRST_CHUNK + 1, false, false);
    let owner = Arc::new(CheckedAdjacency::new(graph.clone()));
    let held = owner.cold_scan_guard(|| Ok(())).unwrap().unwrap();
    let token = CancelToken::new();
    let (waiting_tx, waiting_rx) = mpsc::channel();
    let (continue_tx, continue_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let waiting_owner = owner.clone();
        let waiting_graph = graph.clone();
        let waiting_token = token.clone();
        let worker = scope.spawn(move || {
            let proof_graph = waiting_graph.clone();
            let mut checks = 0;
            GATE_CHECK.with_borrow_mut(|hook| {
                *hook = Some(Box::new(move || {
                    checks += 1;
                    if checks == 1 {
                        // Every first-batch occurrence was consumed; the next one
                        // has neither been decoded nor granted a semantic proof.
                        assert!(proof_graph
                            .validate_traversal_node(
                                MERGE_FIRST_CHUNK as u32,
                                || Ok(()),
                                || Err("unexpected cold read")
                            )
                            .unwrap());
                        assert!(matches!(
                            proof_graph.validate_traversal_node(
                                MERGE_FIRST_CHUNK as u32 + 1,
                                || Ok(()),
                                || Err("still cold")
                            ),
                            Err(graphite_storage::node::NodeReadError::Control("still cold"))
                        ));
                    }
                    if checks == 2 {
                        // Actual first failed acquisition, not a sleep-based guess.
                        waiting_tx.send(()).unwrap();
                        continue_rx.recv().unwrap();
                    }
                }))
            });
            let ex = executor(&waiting_graph, &waiting_owner).with_cancel(waiting_token);
            let result = sweep(&ex, "missing", &mut |_, _, _| panic!("no match"));
            GATE_CHECK.with_borrow_mut(|hook| *hook = None);
            result
        });
        let waiting = waiting_rx.recv_timeout(Duration::from_secs(10));
        token.cancel();
        // Always unblock/join on an assertion failure; don't strand a waiter.
        let _ = continue_tx.send(());
        let result = worker.join().unwrap();
        waiting.unwrap();
        assert!(matches!(result, Err(CypherError::Cancelled)));
    });
    drop(held);
    assert!(owner.cold_scan_guard(|| Ok(())).unwrap().is_some());
    let ex = executor(&graph, &owner);
    assert!(sweep(&ex, "missing", &mut |_, _, _| panic!("no match")).unwrap());
    assert!(owner
        .cold_scan_guard(|| panic!("completed tail"))
        .unwrap()
        .is_none());
}
