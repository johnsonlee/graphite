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
    assert!(graph
        .checked_frames
        .set(crate::node::checked::PhysicalFrames::test_directory(
            &graph,
            vec![0, record.len(), record.len() * 2],
            vec![1, 3, 5],
        ))
        .is_ok());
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

fn write_dense_call_site_fixture(path: &std::path::Path) {
    let method = |class| {
        serde_json::json!({
            "declaringClass": class, "name": "f", "parameterTypes": [], "returnType": "void"
        })
    };
    let fixture = serde_json::json!({
        "version": 1, "methods": [], "edges": [],
        "nodes": [
            {"id": 0, "kind": "IntConstant", "value": 0},
            {"id": 1, "kind": "CallSite", "caller": method("A"), "callee": method("B"),
                "line": null, "receiver": null, "arguments": []},
            {"id": 2, "kind": "CallSite", "caller": method("B"), "callee": method("A"),
                "line": null, "receiver": null, "arguments": []},
        ]
    });
    crate::interchange::import_json(fixture.to_string().as_bytes(), path).unwrap();
}

#[test]
fn shared_selected_checks_publish_only_finished_properties() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph");
    write_dense_call_site_fixture(&path);
    let poll = || Ok::<_, &str>(());
    let mut graph = Graph::load(&path).unwrap();
    assert!(graph.check_dense_outgoing_registration(poll, poll).unwrap());
    let fields = [true, false, true, false];
    assert_eq!(
        graph.try_shared_ordered_call_site_checks(fields, poll),
        Ok(false)
    );
    assert_eq!(graph.call_site_string_ids_valid(poll), Ok(true));

    let busy = graph.query_ordered_call_site_gates[2].lock();
    assert_eq!(
        graph.try_shared_ordered_call_site_checks(fields, poll),
        Ok(false)
    );
    drop(busy);
    assert!(graph.query_ordered_call_site_proven(0));
    assert!(!graph.query_ordered_call_site_proven(2));

    let fields = [false, true, true, false];
    assert_eq!(
        graph.try_shared_ordered_call_site_checks(fields, || Err("cancelled")),
        Err("cancelled")
    );
    assert_eq!(
        graph.try_shared_ordered_call_site_checks(fields, poll),
        Ok(true)
    );
    assert!((0..3).all(|field| graph.query_ordered_call_site_proven(field)));
    assert!(!graph.query_ordered_call_site_proven(3));
    assert!(!graph.call_site_scalars_certified());
}

#[test]
fn shared_selected_checks_refuse_wrong_sid_even_when_postings_cover_every_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph");
    write_dense_call_site_fixture(&path);
    let poll = || Ok::<_, ()>(());
    let mut graph = Graph::load(&path).unwrap();
    assert!(graph.check_dense_outgoing_registration(poll, poll).unwrap());
    assert!(graph.call_site_string_ids_valid(poll).unwrap());
    let mut postings = [1, 2].into_iter().map(|id| {
        let fields = graph.call_site_strings(id).unwrap();
        (
            id,
            [
                fields.callee_class,
                fields.caller_name,
                fields.callee_class,
                fields.callee_name,
            ],
        )
    });
    graph.call_site_index = Some(
        crate::callsite_index::CallSiteStringIndex::build(
            graph.strings.len(),
            &|id| graph.str(id as u32).to_owned(),
            &mut postings,
        )
        .unwrap(),
    );
    assert_eq!(
        graph.try_shared_ordered_call_site_checks([true; 4], poll),
        Ok(false)
    );
    assert_eq!(graph.query_ordered_call_site_valid[0].get(), Some(&false));
    assert!((1..4).all(|field| graph.query_ordered_call_site_valid[field].get().is_none()));
    assert!(!graph.call_site_scalars_certified());
}

#[test]
fn dense_call_site_string_ids_check_the_selected_fields_after_framing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph");
    write_dense_call_site_fixture(&path);
    let check = || Ok::<_, &str>(());
    let mut graph = Graph::load(&path).unwrap();
    assert_eq!(graph.call_site_string_ids_valid(check), Ok(false));
    assert!(graph
        .check_dense_outgoing_registration(check, check)
        .unwrap());
    assert_eq!(graph.call_site_string_ids_valid(check), Ok(true));
    assert!(graph.call_site_string_ids_validity.get().is_some());
    assert!(!graph.call_site_scalars_certified());
    assert!((0..4).all(|field| !graph.query_ordered_call_site_proven(field)));
    assert!(graph
        .query_ordered_call_site(2, check, check)
        .unwrap()
        .is_some());
    assert!(!graph.call_site_scalars_certified());
    assert_eq!(
        graph.call_site_string_ids_valid(|| Err("cancelled")),
        Err("cancelled")
    );

    let offset = graph.node_offset(2).unwrap() + 5;
    let data_path = path.join("graph.nodedata");
    let mut data = std::fs::read(&data_path).unwrap();
    assert_eq!(
        u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap()),
        graph.call_site_strings(2).unwrap().caller_class
    );
    drop(graph);
    data[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(data_path, data).unwrap();
    crate::manifest::GraphManifest::write_dir(&path).unwrap();
    let mut damaged = Graph::load(&path).unwrap();
    assert!(damaged
        .check_dense_outgoing_registration(check, check)
        .unwrap());
    assert_eq!(damaged.call_site_string_ids_valid(check), Ok(false));
    assert!((0..4).all(|field| !damaged.query_ordered_call_site_proven(field)));
}

#[test]
fn dense_ordered_coverage_rejects_cross_row_duplicates_and_nonmembers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph");
    write_dense_call_site_fixture(&path);
    let poll = || Ok::<_, ()>(());
    for (second_id, should_pass) in [(2, true), (1, false), (0, false), (3, false)] {
        let mut graph = Graph::load(&path).unwrap();
        assert!(graph.check_dense_outgoing_registration(poll, poll).unwrap());
        assert!(graph.call_site_scalar_records_valid(poll).unwrap());
        assert!(graph.proven_dense_posting_tags().is_some());
        assert!(graph.call_site_scalars_certified());
        let fields = |id| {
            let fields = graph.call_site_strings(id).unwrap();
            [
                fields.caller_class,
                fields.caller_name,
                fields.callee_class,
                fields.callee_name,
            ]
        };
        let mut postings = [(1, fields(1)), (second_id, fields(2))].into_iter();
        graph.call_site_index = Some(
            crate::callsite_index::CallSiteStringIndex::build(
                graph.strings.len(),
                &|id| graph.str(id as u32).to_owned(),
                &mut postings,
            )
            .unwrap(),
        );
        assert_eq!(
            graph
                .validated_ordered_call_site(0, poll)
                .unwrap()
                .is_some(),
            should_pass,
            "unexpected coverage verdict for second posting {second_id}",
        );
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
    assert!(graph
        .checked_frames
        .set(crate::node::checked::PhysicalFrames::test_directory(
            &graph,
            (0..rows).map(|row| row * record.len()).collect(),
            ids.clone(),
        ))
        .is_ok());
    for &id in &ids {
        assert!(matches!(
            graph.validate_node_record(id, || Ok::<_, ()>(())),
            Ok(true)
        ));
    }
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

#[test]
fn coordinated_selected_proof_checks_waiter_cancellation_and_can_retry() {
    let Some(graph) = fixture() else { return };
    let busy = graph.query_ordered_call_site_gates[0].lock();
    assert!(graph
        .coordinated_query_ordered_call_site(1, || Ok::<_, &str>(()), || Ok(()))
        .unwrap()
        .is_some());

    let mut polls = 0;
    let result = graph.coordinated_query_ordered_call_site(
        0,
        || {
            polls += 1;
            if polls == 2 {
                Err("waiting request cancelled")
            } else {
                Ok(())
            }
        },
        || panic!("waiting request cannot read the index"),
    );
    assert!(matches!(result, Err("waiting request cancelled")));
    assert!(graph.query_ordered_call_site_valid[0].get().is_none());
    drop(busy);

    let mut polls = 0;
    assert!(matches!(
        graph.coordinated_query_ordered_call_site(
            0,
            || {
                polls += 1;
                if polls == 3 {
                    Err("validating request cancelled")
                } else {
                    Ok(())
                }
            },
            || Ok(()),
        ),
        Err("validating request cancelled")
    ));
    assert!(graph.query_ordered_call_site_valid[0].get().is_none());
    assert!(graph
        .coordinated_query_ordered_call_site(0, || Ok::<_, &str>(()), || Ok(()))
        .unwrap()
        .is_some());
    assert_eq!(graph.query_ordered_call_site_valid[0].get(), Some(&true));
    assert!(!graph.call_site_scalars_certified());
}

#[test]
fn coordinated_selected_proof_reuses_the_result_after_waiting() {
    let Some(graph) = fixture() else { return };
    let mut busy = Some(graph.query_ordered_call_site_gates[0].lock());
    let mut polls = 0;
    assert!(graph
        .coordinated_query_ordered_call_site(
            0,
            || {
                polls += 1;
                if polls == 2 {
                    assert!(graph
                        .query_ordered_call_site(0, || Ok::<_, ()>(()), || Ok(()))?
                        .is_some());
                    drop(busy.take());
                }
                Ok::<_, ()>(())
            },
            || panic!("a waiter must reuse the completed proof"),
        )
        .unwrap()
        .is_some());
    assert_eq!(polls, 3);
    assert!(!graph.call_site_scalars_certified());
}
