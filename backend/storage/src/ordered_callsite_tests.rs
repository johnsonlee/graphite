//! Proof correctness only; real fixture execution here is never a performance sample.
use super::*;
use crate::node::NODE_HEADER_BYTES;

fn fixture() -> Option<Graph> {
    let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_ALL_TYPES_FIXTURES").is_none());
        return None;
    };
    Some(Graph::load(Path::new(&path)).unwrap())
}

#[test]
fn ordered_graph_proof_is_cancelled_without_poisoning_and_reuses_immutable_success() {
    let Some(graph) = fixture() else { return };
    assert!(graph.count_by_tag(TAG_CALL_SITE_NODE) > 1024);
    let mut calls = 0;
    let result = graph.validated_ordered_call_site(0, || {
        calls += 1;
        if calls == 3 {
            Err("cancelled")
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err("cancelled")));
    assert!(graph.ordered_call_site_valid[0].get().is_none());
    assert!(graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .is_some());
    assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&true));
    calls = 0;
    assert!(graph
        .validated_ordered_call_site(0, || {
            calls += 1;
            Ok::<_, ()>(())
        })
        .unwrap()
        .is_some());
    assert_eq!(calls, 1);
    assert!(matches!(
        graph.validated_ordered_call_site(0, || Err("hot cancelled")),
        Err("hot cancelled")
    ));
}

#[test]
fn ordered_graph_proof_refuses_duplicates_phantoms_omissions_unsorted_and_truncated_nodes() {
    let Some(mut graph) = fixture() else { return };
    let original = graph.ids_by_tag(TAG_CALL_SITE_NODE).to_vec();
    assert!(original.len() > 2);
    let mut duplicate = original.clone();
    duplicate[1] = duplicate[0];
    let mut phantom = original.clone();
    *phantom.last_mut().unwrap() = u32::MAX;
    let mut omitted = original.clone();
    omitted.pop();
    let mut unsorted = original.clone();
    unsorted.swap(0, 1);
    let mut shifted = original.clone();
    shifted.remove(0);
    shifted.push(u32::MAX);
    for ids in [duplicate, phantom, omitted, unsorted, shifted] {
        graph.type_index[TAG_CALL_SITE_NODE as usize] = ids;
        graph.ordered_call_site_valid[0] = std::sync::OnceLock::new();
        assert!(graph
            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
            .unwrap()
            .is_none());
        assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&false));
    }
    graph.type_index[TAG_CALL_SITE_NODE as usize] = original.clone();
    graph.ordered_call_site_valid[0] = std::sync::OnceLock::new();
    let end = graph.node_offset(original[0]).unwrap() + 6;
    graph.nodedata = Bytes::owned(graph.nodedata[..end].to_vec()).into();
    assert!(graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .is_none());
}

#[test]
fn ordered_graph_proof_checks_unordered_projection_string_ids_too() {
    let Some(mut graph) = fixture() else { return };
    let id = *graph.ids_by_tag(TAG_CALL_SITE_NODE).last().unwrap();
    let offset = graph.node_offset(id).unwrap();
    let mut data = graph.nodedata.to_vec();
    // caller_name is not the sort property's caller_class. A late invalid ID
    // must force fallback even if an ordered LIMIT would never project this row.
    data[offset + NODE_HEADER_BYTES + 4..offset + NODE_HEADER_BYTES + 8]
        .copy_from_slice(&u32::MAX.to_be_bytes());
    graph.nodedata = Bytes::owned(data).into();
    let fields = graph.call_site_scalar_strings(id).unwrap();
    assert_eq!(fields.caller_name, u32::MAX);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || graph.str(fields.caller_name)
    ))
    .is_err());
    assert!(graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .is_none());
    assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&false));
}

#[test]
fn empty_callsite_domain_does_not_validate_or_read_an_unrelated_index() {
    let Some(mut graph) = fixture() else { return };
    graph.type_index[TAG_CALL_SITE_NODE as usize].clear();
    assert_eq!(graph.count_by_tag(TAG_CALL_SITE_NODE), 0);
    // Domain consumers must skip this source, not enumerate its leftover CSR.
    assert!(graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .is_none());
}

#[test]
fn ordered_proof_waiters_cancel_without_work_and_retry_after_owner_exit() {
    let Some(graph) = fixture() else { return };
    let owner = graph
        .ordered_call_site_proof_guard(2, || Ok::<_, ()>(()))
        .unwrap()
        .unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut waits = 0;
            let result = graph.ordered_call_site_proof_guard(2, || {
                waits += 1;
                if waits == 2 {
                    Err("cancelled")
                } else {
                    Ok(())
                }
            });
            assert!(matches!(result, Err("cancelled")));
            assert_eq!(waits, 2);
            assert!(graph
                .ordered_call_site_proof_guard(1, || Ok::<_, ()>(()))
                .unwrap()
                .is_some());
        });
    });
    assert!(matches!(
        graph.validated_ordered_call_site(2, || Err("owner")),
        Err("owner")
    ));
    drop(owner);
    assert!(graph.ordered_call_site_valid[2].get().is_none());
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = graph
            .ordered_call_site_proof_guard(2, || Ok::<_, ()>(()))
            .unwrap();
        let _ = graph.validated_ordered_call_site(2, || -> Result<(), ()> { panic!("owner") });
    }));
    assert!(panic.is_err());
    assert!(graph.ordered_call_site_valid[2].get().is_none());
    let mut polls = 0;
    {
        let _guard = graph
            .ordered_call_site_proof_guard(2, || Ok::<_, ()>(()))
            .unwrap();
        assert!(graph
            .validated_ordered_call_site(2, || {
                polls += 1;
                if polls == 1 {
                    assert!(graph.ordered_call_site_initializers[2].try_lock().is_none());
                }
                Ok::<_, ()>(())
            })
            .unwrap()
            .is_some());
    }
    assert!(polls > 1);
    assert!(graph
        .ordered_call_site_proof_guard(2, || Err("warm waiter"))
        .unwrap()
        .is_none());
}

#[test]
fn racing_ordered_proofs_only_validate_once_even_for_invalid_postings() {
    for valid in [true, false] {
        let Some(mut graph) = fixture() else { return };
        if !valid {
            graph.type_index[TAG_CALL_SITE_NODE as usize].swap(0, 1);
        }
        let start = std::sync::Barrier::new(4);
        let mut calls = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        let _guard = graph
                            .ordered_call_site_proof_guard(2, || Ok::<_, ()>(()))
                            .unwrap();
                        let mut charged = 0;
                        let answer = graph
                            .validated_ordered_call_site(2, || {
                                charged += 1;
                                Ok::<_, ()>(())
                            })
                            .unwrap();
                        assert_eq!(answer.is_some(), valid);
                        charged
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });
        calls.sort_unstable();
        assert_eq!(calls[..3], [1, 1, 1]);
        assert!(calls[3] > 1);
        assert_eq!(graph.ordered_call_site_valid[2].get(), Some(&valid));
    }
}

#[test]
fn rayon_workers_finish_a_single_cold_ordered_proof_before_reusing_it() {
    for threads in [1, 2] {
        for valid in [true, false] {
            let Some(mut graph) = fixture() else { return };
            if !valid {
                graph.type_index[TAG_CALL_SITE_NODE as usize].swap(0, 1);
            }
            let validate = || {
                let _guard = graph
                    .ordered_call_site_proof_guard(2, || Ok::<_, ()>(()))
                    .unwrap();
                let mut calls = 0;
                let result = graph
                    .validated_ordered_call_site(2, || {
                        calls += 1;
                        Ok::<_, ()>(())
                    })
                    .unwrap();
                assert_eq!(result.is_some(), valid);
                calls
            };
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let (a, b) = pool.install(|| rayon::join(validate, validate));
            assert_eq!(a.min(b), 1);
            assert!(a.max(b) > 1);
        }
    }
}
