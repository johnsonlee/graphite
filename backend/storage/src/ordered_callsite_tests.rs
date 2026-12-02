//! Proof correctness only; real fixture execution here is never a performance sample.
use super::*;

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

// Reuse the loaded graph shell, with tiny controlled records/CSR for correctness.
// Node 5 is deliberately outside the certified domain and has only a header:
// reading its fast string fields would panic, so membership must precede decoding.
fn certificate_fixture(postings: &[(u32, [u32; 4])]) -> Option<Graph> {
    let mut graph = fixture()?;
    graph.strings = super::call_site_scalar_tests::strings(&["a", "b", "c", "d", "e"]);
    let record = super::call_site_scalar_tests::record([-1, -7, -2]);
    let mut data = record.clone();
    data.extend(&record);
    data.extend(55u32.to_be_bytes());
    data.push(TAG_CALL_SITE_NODE);
    let mut offsets = vec![0; 8];
    for stored in [
        0,
        1,
        0,
        record.len() as i64 + 1,
        0,
        record.len() as i64 * 2 + 1,
    ] {
        offsets.extend(i64::to_be_bytes(stored));
    }
    graph.nodedata = Bytes::owned(data).into();
    graph.node_offsets = Bytes::owned(offsets);
    graph.node_capacity = 6;
    graph.type_index[TAG_CALL_SITE_NODE as usize] = vec![1, 3];
    graph.call_site_index = Some(
        crate::callsite_index::CallSiteStringIndex::build(
            graph.strings.len(),
            &|id| graph.str(id as u32).to_owned(),
            &mut postings.iter().copied(),
        )
        .unwrap(),
    );
    Some(graph)
}

#[test]
fn certified_ordered_proof_preserves_negative_counts_and_lookup_ids() {
    let Some(graph) = certificate_fixture(&[(1, [0, 1, 2, 3]), (3, [0, 1, 2, 3])]) else {
        return;
    };
    assert!(graph
        .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
        .unwrap());
    assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
    for id in [1, 3] {
        assert_eq!(
            graph.node(id).unwrap().id,
            99,
            "header ID need not match lookup ID"
        );
        assert_eq!(
            graph.call_site_strings(id),
            graph.call_site_scalar_strings(id)
        );
    }
    for property in 0..4 {
        let index = graph
            .validated_ordered_call_site(property, || Ok::<_, ()>(()))
            .unwrap()
            .unwrap();
        let groups: Vec<_> = index
            .property_values(property, false)
            .unwrap()
            .map(|(sid, nodes)| (sid, nodes.collect::<Vec<_>>()))
            .collect();
        assert_eq!(groups, [(property as u32, vec![1, 3])]);
    }
}

#[test]
fn certified_ordered_proof_rejects_bad_csr_without_reading_nonmembers() {
    for postings in [
        vec![(1, [0, 1, 2, 3]), (5, [0, 1, 2, 3])], // truncated nonmember
        vec![(1, [0, 1, 2, 3]), (2, [0, 1, 2, 3])], // absent node
        vec![(1, [0, 1, 2, 3]), (u32::MAX, [0, 1, 2, 3])],
        vec![(1, [0, 1, 2, 3]), (1, [0, 1, 2, 3])], // duplicate within group
        vec![(1, [0, 1, 2, 3]), (1, [1, 1, 2, 3])], // duplicate across groups
        vec![(1, [0, 1, 2, 3])],                    // omission
        vec![(1, [0, 1, 2, 3]), (3, [1, 1, 2, 3])], // wrong field/SID
        vec![],                                     // empty CSR for nonempty domain
    ] {
        let Some(graph) = certificate_fixture(&postings) else {
            return;
        };
        assert!(graph
            .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
            .unwrap());
        assert!(
            graph
                .validated_ordered_call_site(0, || Ok::<_, ()>(()))
                .unwrap()
                .is_none(),
            "{postings:?}"
        );
        assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&false));
        // Declining the accelerator leaves the original domain and scalar reads intact.
        assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), [1, 3]);
        assert!(graph.call_site_scalar_strings(1).is_some());
        assert!(graph.call_site_scalar_strings(3).is_some());
    }
    let Some(mut graph) = certificate_fixture(&[(1, [0, 1, 2, 3]), (3, [0, 1, 2, 3])]) else {
        return;
    };
    assert!(graph
        .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
        .unwrap());
    graph.call_site_index = None;
    assert!(graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .is_none());
    assert!(graph.ordered_call_site_valid[0].get().is_none());
}

#[test]
fn certified_ordered_proof_cancellation_at_each_checkpoint_never_publishes() {
    let Some(mut graph) = certificate_fixture(&[(1, [0, 1, 2, 3]), (3, [0, 1, 2, 3])]) else {
        return;
    };
    assert!(graph
        .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
        .unwrap());
    assert!(graph
        .strings
        .try_canonical_dictionary(|| Ok::<_, ()>(()))
        .unwrap());
    let mut checkpoints = 0;
    assert!(graph
        .validated_ordered_call_site(0, || {
            checkpoints += 1;
            Ok::<_, ()>(())
        })
        .unwrap()
        .is_some());
    for cancel_at in 1..=checkpoints {
        graph.ordered_call_site_valid[0] = std::sync::OnceLock::new();
        let mut at = 0;
        assert!(matches!(
            graph.validated_ordered_call_site(0, || {
                at += 1;
                if at == cancel_at {
                    Err("cancel")
                } else {
                    Ok(())
                }
            }),
            Err("cancel")
        ));
        assert!(
            graph.ordered_call_site_valid[0].get().is_none(),
            "checkpoint {cancel_at}"
        );
        assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
        assert!(graph
            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
            .unwrap()
            .is_some());
    }
}

#[test]
fn ordered_proof_without_scalar_certificate_keeps_complete_tail_validation() {
    let Some(mut graph) = certificate_fixture(&[(1, [0, 1, 2, 3]), (3, [0, 1, 2, 3])]) else {
        return;
    };
    let end = graph.node_offset(5).unwrap() - 1;
    graph.nodedata = Bytes::owned(graph.nodedata[..end].to_vec()).into();
    assert!(
        graph.call_site_strings(3).is_some(),
        "selected prefix is present"
    );
    assert!(
        graph.call_site_scalar_strings(3).is_none(),
        "argument-count tail is truncated"
    );
    assert!(graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .is_none());
    assert!(
        graph.call_site_scalar_validity.get().is_none(),
        "ordered proof must not start scalar certification"
    );
    assert!(!graph
        .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
        .unwrap());
    graph.ordered_call_site_valid[0] = std::sync::OnceLock::new();
    assert!(graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .is_none());
    assert_eq!(graph.call_site_scalar_validity.get(), Some(&false));
}

#[test]
fn cold_ordered_success_certifies_scalar_reads_and_keeps_hot_cancellation() {
    let Some(graph) = certificate_fixture(&[(1, [0, 1, 2, 3]), (3, [0, 1, 2, 3])]) else {
        return;
    };
    assert!(graph.call_site_scalar_validity.get().is_none());
    let index = graph
        .validated_ordered_call_site(0, || Ok::<_, ()>(()))
        .unwrap()
        .unwrap();
    let groups: Vec<_> = index
        .property_values(0, false)
        .unwrap()
        .map(|(sid, nodes)| (sid, nodes.collect::<Vec<_>>()))
        .collect();
    assert_eq!(groups, [(0, vec![1, 3])]);
    assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&true));
    assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
    let mut polls = 0;
    assert!(graph
        .call_site_scalar_records_valid(|| {
            polls += 1;
            assert_eq!(
                polls, 1,
                "a completed ordered proof must avoid another scalar scan"
            );
            Ok::<_, ()>(())
        })
        .unwrap());
    assert_eq!(polls, 1);
    assert_eq!(
        graph.call_site_scalar_records_valid(|| Err("cancelled scalar hit")),
        Err("cancelled scalar hit")
    );
    assert!(matches!(
        graph.validated_ordered_call_site(0, || Err("cancelled ordered hit")),
        Err("cancelled ordered hit")
    ));
    assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
    assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&true));
    // Another property can consume the shared proof without changing its result.
    let index = graph
        .validated_ordered_call_site(3, || Ok::<_, ()>(()))
        .unwrap()
        .unwrap();
    let groups: Vec<_> = index
        .property_values(3, false)
        .unwrap()
        .map(|(sid, nodes)| (sid, nodes.collect::<Vec<_>>()))
        .collect();
    assert_eq!(groups, [(3, vec![1, 3])]);
}

#[test]
fn cold_ordered_cancellation_never_publishes_either_certificate_and_retries() {
    let postings = [(1, [0, 1, 2, 3]), (3, [0, 1, 2, 3])];
    let Some(graph) = certificate_fixture(&postings) else {
        return;
    };
    let mut checkpoints = 0;
    assert!(graph
        .validated_ordered_call_site(0, || {
            checkpoints += 1;
            Ok::<_, ()>(())
        })
        .unwrap()
        .is_some());
    for cancel_at in 1..=checkpoints {
        let graph = certificate_fixture(&postings).unwrap();
        let mut at = 0;
        assert!(matches!(
            graph.validated_ordered_call_site(0, || {
                at += 1;
                if at == cancel_at {
                    Err("cancelled cold proof")
                } else {
                    Ok(())
                }
            }),
            Err("cancelled cold proof")
        ));
        assert!(
            graph.ordered_call_site_valid[0].get().is_none(),
            "checkpoint {cancel_at}"
        );
        assert!(
            graph.call_site_scalar_validity.get().is_none(),
            "checkpoint {cancel_at}"
        );
        assert!(graph
            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
            .unwrap()
            .is_some());
        assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&true));
        assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
    }
}

#[test]
fn bad_ordered_csr_does_not_decide_independent_scalar_validity() {
    for postings in [
        vec![(1, [0, 1, 2, 3])],                    // missing member
        vec![(1, [0, 1, 2, 3]), (1, [0, 1, 2, 3])], // duplicate member
        vec![(1, [0, 1, 2, 3]), (5, [0, 1, 2, 3])], // truncated nonmember
        vec![(1, [0, 1, 2, 3]), (3, [1, 1, 2, 3])], // wrong posting field
    ] {
        let Some(graph) = certificate_fixture(&postings) else {
            return;
        };
        assert!(graph
            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
            .unwrap()
            .is_none());
        assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&false));
        assert!(graph.call_site_scalar_validity.get().is_none());
        // The valid type-index domain remains usable even though this CSR is bad.
        assert!(graph
            .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
            .unwrap());
        assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
        assert!(graph
            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
            .unwrap()
            .is_none());
    }
}

#[test]
fn cold_ordered_proof_does_not_certify_malformed_records_or_other_scalar_fields() {
    for corruption in 0..3 {
        let Some(mut graph) = certificate_fixture(&[(1, [0, 1, 2, 3]), (3, [0, 1, 2, 3])]) else {
            return;
        };
        let offset = graph.node_offset(3).unwrap();
        let mut bytes = graph.nodedata.to_vec();
        match corruption {
            0 => bytes.truncate(graph.node_offset(5).unwrap() - 1),
            1 => bytes[offset + NODE_HEADER_BYTES + 4..offset + NODE_HEADER_BYTES + 8]
                .copy_from_slice(&u32::MAX.to_be_bytes()), // caller name, not sort key
            _ => bytes[offset + 4] = 0xff, // wrong/unknown node kind
        }
        graph.nodedata = Bytes::owned(bytes).into();
        assert!(graph
            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
            .unwrap()
            .is_none());
        assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&false));
        assert!(graph.call_site_scalar_validity.get().is_none());
        assert!(!graph
            .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
            .unwrap());
        assert_eq!(graph.call_site_scalar_validity.get(), Some(&false));
    }
}

// Two sparse-certificate checkpoints, followed by enough rows to distinguish
// a successful handoff from finishing the original scan.
const HANDOFF_ROWS: usize = 1_100;
const HANDOFF_POLL: usize = 1 + 1_024 + 1; // entry, 1024 rows, next row's check

fn scalar_handoff_fixture() -> Option<Graph> {
    handoff_fixture_with_rows(HANDOFF_ROWS)
}

fn handoff_fixture_with_rows(rows: usize) -> Option<Graph> {
    let mut graph = fixture()?;
    graph.strings = super::call_site_scalar_tests::strings(&["a", "b", "c", "d", "e"]);
    let record = super::call_site_scalar_tests::record([0, 0, 0]);
    let mut offsets = vec![0; 8];
    for i in 0..rows {
        offsets.extend((1 + (i * record.len()) as i64).to_be_bytes());
    }
    graph.nodedata = Bytes::owned(record.repeat(rows)).into();
    graph.node_offsets = Bytes::owned(offsets);
    graph.node_capacity = rows;
    let ids: Vec<_> = (0..rows as u32).collect();
    graph.call_site_index = Some(
        crate::callsite_index::CallSiteStringIndex::build(
            graph.strings.len(),
            &|id| graph.str(id as u32).to_owned(),
            &mut ids.iter().map(|&id| (id, [0, 1, 2, 3])),
        )
        .unwrap(),
    );
    graph.type_index[TAG_CALL_SITE_NODE as usize] = ids;
    Some(graph)
}

#[test]
fn scalar_scan_reuses_late_ordered_success_after_check_and_keeps_final_check() {
    for stop in [None, Some(HANDOFF_POLL), Some(HANDOFF_POLL + 1)] {
        let Some(graph) = scalar_handoff_fixture() else {
            return;
        };
        let mut polls = 0;
        let result = graph.call_site_scalar_records_valid(|| {
            polls += 1;
            if polls == 3 {
                // Row 1: the initial cache check and row 0's probe already missed.
                assert!(graph
                    .validated_ordered_call_site(0, || Ok::<_, ()>(()))
                    .unwrap()
                    .is_some());
            }
            if Some(polls) == stop {
                return Err("budget exhausted");
            }
            Ok(())
        });
        assert_eq!(polls, stop.unwrap_or(HANDOFF_POLL + 1));
        assert_eq!(result, stop.map_or(Ok(true), |_| Err("budget exhausted")));
        assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
        assert_eq!(
            graph.call_site_scalar_records_valid(|| Err("cancelled")),
            Err("cancelled")
        );
    }
}

#[test]
fn scalar_scan_without_a_concurrent_certificate_checks_every_row_and_completion() {
    let Some(graph) = scalar_handoff_fixture() else {
        return;
    };
    let mut polls = 0;
    assert!(graph
        .call_site_scalar_records_valid(|| {
            polls += 1;
            Ok::<_, ()>(())
        })
        .unwrap());
    assert_eq!(polls, HANDOFF_ROWS + 2);
}

#[test]
fn scalar_scan_keeps_its_original_error_order_when_another_scan_publishes_false() {
    let Some(mut graph) = scalar_handoff_fixture() else {
        return;
    };
    let bad_id = HANDOFF_ROWS - 3;
    let offset = graph.node_offset(bad_id as u32).unwrap() + NODE_HEADER_BYTES;
    let mut data = graph.nodedata.to_vec();
    data[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    graph.nodedata = Bytes::owned(data).into();

    let mut polls = 0;
    let result = graph.call_site_scalar_records_valid(|| {
        polls += 1;
        if polls == 3 {
            assert!(!graph
                .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
                .unwrap());
        }
        if polls == bad_id + 3 {
            // The original scan encountered the bad row and reached its final check.
            return Err("cancelled after malformed row");
        }
        Ok(())
    });
    assert_eq!(result, Err("cancelled after malformed row"));
    assert_eq!(polls, bad_id + 3);
    assert_eq!(graph.call_site_scalar_validity.get(), Some(&false));
}

fn ordered_handoff_checkpoint(graph: &Graph, scalar: bool) -> usize {
    assert!(graph.strings.canonical_dictionary());
    if scalar {
        assert!(graph
            .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
            .unwrap());
    }
    let n = graph.count_by_tag(TAG_CALL_SITE_NODE);
    // Entry, cached dictionary, sorted pairs, optional expected-member bitmap,
    // then the first CSR checkpoint before reading any posting.
    3 + (n - 1).div_ceil(1024) + if scalar { n.div_ceil(1024) } else { 0 }
}

#[test]
fn ordered_handoff_checks_before_reuse_and_before_return_in_both_reader_modes() {
    const ROWS: usize = 3_100;
    for scalar in [false, true] {
        let Some(reference) = handoff_fixture_with_rows(ROWS) else {
            return;
        };
        let first = ordered_handoff_checkpoint(&reference, scalar);
        let mut full = 0;
        reference
            .validated_ordered_call_site(0, || {
                full += 1;
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        // The second CSR checkpoint follows 1,024 successful postings.
        for offset in [0, 1] {
            for stop in [None, Some(0), Some(1)] {
                let Some(graph) = handoff_fixture_with_rows(ROWS) else {
                    return;
                };
                assert_eq!(ordered_handoff_checkpoint(&graph, scalar), first);
                let checkpoint = first + offset;
                let mut polls = 0;
                let result = graph.validated_ordered_call_site_reusing_positive(0, || {
                    polls += 1;
                    if polls == checkpoint {
                        assert!(graph
                            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
                            .unwrap()
                            .is_some());
                    }
                    if stop.is_some_and(|delta| polls == checkpoint + delta) {
                        Err("cancelled")
                    } else {
                        Ok(())
                    }
                });
                assert_eq!(polls, checkpoint + stop.unwrap_or(1));
                assert!(polls < full);
                if stop.is_some() {
                    assert!(matches!(result, Err("cancelled")));
                } else {
                    assert!(std::ptr::eq(
                        result.unwrap().unwrap(),
                        graph.call_site_index().unwrap()
                    ));
                }
                assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&true));
                assert_eq!(graph.call_site_scalar_validity.get(), Some(&true));
            }
        }
    }
}

#[test]
fn ordered_handoff_requires_this_graph_and_property_and_a_finished_positive_proof() {
    let Some(reference) = scalar_handoff_fixture() else {
        return;
    };
    let checkpoint = ordered_handoff_checkpoint(&reference, false);
    let mut full = 0;
    reference
        .validated_ordered_call_site(0, || {
            full += 1;
            Ok::<_, ()>(())
        })
        .unwrap()
        .unwrap();
    assert!(full > checkpoint + 1);
    for source in [
        "other graph",
        "other property",
        "scalar only",
        "cancelled publisher",
        "same field via original API",
    ] {
        let Some(graph) = scalar_handoff_fixture() else {
            return;
        };
        let Some(other) = scalar_handoff_fixture() else {
            return;
        };
        assert_eq!(ordered_handoff_checkpoint(&graph, false), checkpoint);
        let mut polls = 0;
        let poll = || {
            polls += 1;
            if polls == checkpoint {
                match source {
                    "other graph" => {
                        other
                            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
                            .unwrap()
                            .unwrap();
                    }
                    "other property" => {
                        graph
                            .validated_ordered_call_site(2, || Ok::<_, ()>(()))
                            .unwrap()
                            .unwrap();
                    }
                    "scalar only" => {
                        assert!(graph
                            .call_site_scalar_records_valid(|| Ok::<_, ()>(()))
                            .unwrap());
                    }
                    "cancelled publisher" => {
                        let mut publisher = 0;
                        let cancelled = graph.validated_ordered_call_site(0, || {
                            publisher += 1;
                            if publisher == checkpoint {
                                Err("publisher cancelled")
                            } else {
                                Ok(())
                            }
                        });
                        assert!(matches!(cancelled, Err("publisher cancelled")));
                    }
                    "same field via original API" => {
                        graph
                            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
                            .unwrap()
                            .unwrap();
                    }
                    _ => unreachable!(),
                }
                assert_eq!(
                    graph.ordered_call_site_valid[0].get().is_some(),
                    source == "same field via original API"
                );
            }
            Ok::<_, ()>(())
        };
        let result = if source == "same field via original API" {
            graph.validated_ordered_call_site(0, poll)
        } else {
            graph.validated_ordered_call_site_reusing_positive(0, poll)
        };
        result.unwrap().unwrap();
        assert_eq!(polls, full);
        assert!(graph
            .validated_ordered_call_site(0, || Ok::<_, ()>(()))
            .unwrap()
            .is_some());
    }
}

#[test]
fn ordered_handoff_ignores_a_negative_published_during_the_csr_scan() {
    // The second posting's field does not match its node. Both validators
    // must reach that posting and their original final cancellation check.
    for stop in [false, true] {
        let Some(graph) = certificate_fixture(&[(1, [0, 1, 2, 3]), (3, [1, 1, 2, 3])]) else {
            return;
        };
        let checkpoint = ordered_handoff_checkpoint(&graph, false);
        let mut polls = 0;
        let result = graph.validated_ordered_call_site_reusing_positive(0, || {
            polls += 1;
            if polls == checkpoint {
                assert!(graph
                    .validated_ordered_call_site(0, || Ok::<_, ()>(()))
                    .unwrap()
                    .is_none());
                assert_eq!(graph.ordered_call_site_valid[0].get(), Some(&false));
            }
            if stop && polls == checkpoint + 1 {
                Err("final")
            } else {
                Ok(())
            }
        });
        assert_eq!(polls, checkpoint + 1);
        if stop {
            assert!(matches!(result, Err("final")));
        } else {
            assert!(result.unwrap().is_none());
        }
        assert!(graph.call_site_scalar_validity.get().is_none());
    }
}
