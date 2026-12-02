use super::*;
use crate::node::{NodeReadError, TAG_CALL_SITE_NODE, TAG_ENUM_CONSTANT, TAG_INT_CONSTANT};

fn fixture() -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    let input = serde_json::json!({"version":1,"methods":[],"nodes":[{"id":0,"kind":"StringConstant","value":"retained"}],"edges":[]});
    let path = dir.path().join("graph");
    crate::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
    let graph = Graph::load(&path).unwrap();
    (dir, graph)
}
fn record(id: u32, tag: u8, words: &[i32]) -> Vec<u8> {
    let mut bytes = id.to_be_bytes().to_vec();
    bytes.push(tag);
    for word in words {
        bytes.extend(word.to_be_bytes());
    }
    bytes
}
fn call(id: u32) -> Vec<u8> {
    record(id, TAG_CALL_SITE_NODE, &[0, 0, 0, 0, 0, 0, 0, 0, -1, -1, 0])
}
fn install(graph: &mut Graph, records: &[(u32, Vec<u8>)], aliases: &[(u32, u32)]) {
    let capacity = records
        .iter()
        .map(|r| r.0)
        .chain(aliases.iter().map(|r| r.0))
        .max()
        .unwrap_or(0) as usize
        + 1;
    let mut data = (crate::io::MAGIC_NODEDATA | 3).to_be_bytes().to_vec();
    data.extend((records.len() as i32).to_be_bytes());
    let mut offsets = vec![0u64; capacity];
    let mut index = (crate::io::MAGIC_NODEINDEX | 3).to_be_bytes().to_vec();
    index.extend((records.len() as i32).to_be_bytes());
    graph.type_index = vec![Vec::new(); crate::node::TAG_COUNT];
    for (id, bytes) in records {
        offsets[*id as usize] = data.len() as u64 + 1;
        index.extend(id.to_be_bytes());
        index.push(bytes[4]);
        index.extend((data.len() as u64).to_be_bytes());
        if let Some(ids) = graph.type_index.get_mut(bytes[4] as usize) {
            ids.push(*id);
        }
        data.extend(bytes);
    }
    for &(alias, original) in aliases {
        offsets[alias as usize] = offsets[original as usize];
    }
    let mut slots = (crate::io::MAGIC_NODEOFFSETS | 3).to_be_bytes().to_vec();
    slots.extend((capacity as i32).to_be_bytes());
    for offset in offsets {
        slots.extend(offset.to_be_bytes());
    }
    let staged = graph.dir.join("nodeindex.new");
    std::fs::write(&staged, index).unwrap();
    std::fs::rename(staged, graph.dir.join("graph.nodeindex")).unwrap();
    graph.source = GraphSource::capture(&graph.dir).unwrap();
    graph.node_version = 3;
    graph.node_count = records.len();
    graph.node_capacity = capacity;
    graph.nodedata = Bytes::owned(data).into();
    graph.node_offsets = Bytes::owned(slots);
    graph.checked_frames = std::sync::OnceLock::new();
    graph.checked_node_domains = std::sync::atomic::AtomicU32::new(0);
    graph.checked_unique_layouts = std::sync::atomic::AtomicU32::new(0);
    graph.checked_posting_kinds = std::sync::atomic::AtomicU32::new(0);
}
fn ok() -> Result<(), &'static str> {
    Ok(())
}

#[test]
fn traversal_candidate_header_preserves_aliases_and_control_boundaries() {
    let (_dir, mut graph) = fixture();
    let tag = crate::node::TAG_STRING_CONSTANT;
    install(&mut graph, &[(3, record(70, tag, &[i32::MAX]))], &[(8, 3)]);

    assert!(matches!(
        graph.traversal_candidate_kind(8, ok, || Err("cold stop")),
        Err(NodeReadError::Control("cold stop"))
    ));
    assert!(graph.published_frames().is_none());
    assert_eq!(
        graph.traversal_candidate_kind(8, ok, ok).unwrap(),
        Some(tag)
    );

    let mut fixed = 0;
    assert!(matches!(
        graph.traversal_candidate_kind(
            8,
            || {
                fixed += 1;
                if fixed == 2 {
                    Err("stopped before return")
                } else {
                    ok()
                }
            },
            || Err("should be warm")
        ),
        Err(NodeReadError::Control("stopped before return"))
    ));
    assert_eq!(
        graph
            .traversal_candidate_kind(8, ok, || Err("clock"))
            .unwrap(),
        Some(tag)
    );
    assert!(matches!(
        graph.checked_node(8, ok),
        Err(NodeReadError::Invalid { node: Some(8), .. })
    ));
    assert!(matches!(
        graph.traversal_candidate_kind(0, ok, || Err("expired on absence")),
        Err(NodeReadError::Control("expired on absence"))
    ));
    assert_eq!(graph.traversal_candidate_kind(0, ok, ok).unwrap(), None);
}

#[test]
fn traversal_candidate_header_keeps_exact_recovery_and_unsupported_errors() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(0, call(0)), (1, record(1, TAG_INT_CONSTANT, &[41]))],
        &[],
    );
    let end = graph.node_offset(1).unwrap();
    shift_index_start(&mut graph, 1, end - 1);
    graph.checked_frames(&mut ok).unwrap();
    assert!(matches!(
        graph.traversal_candidate_kind(1, ok, || Err("disputed")),
        Err(NodeReadError::Control("disputed"))
    ));
    assert_eq!(
        graph.traversal_candidate_kind(1, ok, ok).unwrap(),
        Some(TAG_INT_CONSTANT)
    );

    let (_dir, mut graph) = fixture();
    install(&mut graph, &[(3, record(4, 250, &[]))], &[(8, 3)]);
    graph.checked_frames(&mut ok).unwrap();
    assert!(matches!(
        graph.traversal_candidate_kind(8, ok, ok),
        Err(NodeReadError::Unsupported { node: Some(8), .. })
    ));
    let mut checkpoints = 0;
    assert!(matches!(
        graph.traversal_candidate_kind(8, ok, || {
            checkpoints += 1;
            if checkpoints == 2 {
                Err("timeout before reporting invalid tag")
            } else {
                ok()
            }
        }),
        Err(NodeReadError::Control(
            "timeout before reporting invalid tag"
        ))
    ));
}

#[test]
fn endpoint_kind_follows_the_actual_frame_without_certifying_its_values() {
    let (_dir, mut graph) = fixture();
    let tag = crate::node::TAG_STRING_CONSTANT;
    install(&mut graph, &[(3, record(15, tag, &[i32::MAX]))], &[(8, 3)]);
    assert!(matches!(
        graph.checked_endpoint_kind(8, || Err("cancel"), ok),
        Err(NodeReadError::Control("cancel"))
    ));
    assert_eq!(graph.checked_endpoint_kind(3, ok, ok).unwrap(), Some(tag));
    assert_eq!(
        graph
            .checked_endpoint_kind(8, ok, || Err("unexpected cold validation"))
            .unwrap(),
        Some(tag)
    );
    assert!(
        matches!(graph.checked_node(8, ok), Err(NodeReadError::Invalid { node: Some(8), reason }) if reason.contains("invalid string ID"))
    );
    assert!(matches!(
        graph.checked_endpoint_kind(0, ok, || Err("expired on absence")),
        Err(NodeReadError::Control("expired on absence"))
    ));
    assert_eq!(graph.proven_node_domains(), 0);

    let (_dir, mut graph) = fixture();
    let mut body = call(0);
    body[45..49].copy_from_slice(&1i32.to_be_bytes());
    body.extend(1u32.to_be_bytes());
    install(
        &mut graph,
        &[(0, body), (1, record(1, TAG_INT_CONSTANT, &[41]))],
        &[],
    );
    let end = graph.node_offset(1).unwrap();
    shift_index_start(&mut graph, 1, end - 1);
    assert_eq!(
        graph.checked_endpoint_kind(0, ok, ok).unwrap(),
        Some(TAG_CALL_SITE_NODE)
    );
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn traversal_cadence_only_reuses_positive_semantics_for_the_actual_frame() {
    let (_dir, mut graph) = fixture();
    let mut bytes = call(99);
    bytes[13..17].copy_from_slice(&4096i32.to_be_bytes());
    bytes.splice(17..17, [0u8; 4096 * 4]);
    install(&mut graph, &[(3, bytes)], &[(8, 3)]);
    graph.checked_frames(&mut ok).unwrap();
    let mut checks = 0;
    assert!(matches!(
        graph.validate_traversal_node(3, ok, || {
            checks += 1;
            if checks == 4 {
                Err("inside large record")
            } else {
                ok()
            }
        }),
        Err(NodeReadError::Control("inside large record"))
    ));
    assert!(matches!(
        graph.validate_traversal_node(8, ok, || Err("still cold")),
        Err(NodeReadError::Control("still cold"))
    ));
    assert!(graph.validate_traversal_node(8, ok, ok).unwrap());
    assert!(graph
        .validate_traversal_node(3, ok, || Err("unexpected cold read"))
        .unwrap());
    assert!(matches!(
        graph.validate_traversal_node(8, || Err("cancelled warm"), ok),
        Err(NodeReadError::Control("cancelled warm"))
    ));
    assert!(!graph.validate_traversal_node(4, ok, ok).unwrap());
}

#[test]
fn traversal_cold_entry_keeps_publication_and_success_exit_exact() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, record(3, TAG_INT_CONSTANT, &[17]))],
        &[(8, 3)],
    );
    graph.checked_frames(&mut ok).unwrap();

    // This fixed-size integer has no inner loop. Fail just before publication:
    // its alias must still use the cold path on the next visit.
    assert!(matches!(
        graph.validate_traversal_node(3, ok, || Err("before publication")),
        Err(NodeReadError::Control("before publication"))
    ));
    let mut exact_calls = 0;
    let result = graph.validate_traversal_node(8, ok, || {
        exact_calls += 1;
        if exact_calls == 1 {
            ok()
        } else {
            Err("cold exit")
        }
    });
    assert!(matches!(result, Err(NodeReadError::Control("cold exit"))));
    assert_eq!(exact_calls, 2);
    // The frame passed validation even though its caller timed out at exit.
    assert!(graph
        .validate_traversal_node(3, ok, || Err("unexpected exact"))
        .unwrap());
    assert!(matches!(
        graph.validate_node_record(3, || Err("ordinary entry")),
        Err(NodeReadError::Control("ordinary entry"))
    ));
}

#[test]
fn traversal_cold_entry_checks_terminal_data_errors_and_absence() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (1, record(1, TAG_INT_CONSTANT, &[])),
            (2, record(2, 255, &[])),
        ],
        &[],
    );
    graph.checked_frames(&mut ok).unwrap();
    assert!(!graph.validate_traversal_node(0, ok, ok).unwrap());
    assert!(matches!(
        graph.validate_traversal_node(1, ok, ok),
        Err(NodeReadError::Invalid { node: Some(1), .. })
    ));
    assert!(matches!(
        graph.validate_traversal_node(2, ok, ok),
        Err(NodeReadError::Unsupported { node: Some(2), .. })
    ));
    for id in [0, 1, 2] {
        assert!(matches!(
            graph.validate_traversal_node(id, ok, || Err("expired")),
            Err(NodeReadError::Control("expired"))
        ));
        assert!(matches!(
            graph.validate_traversal_node(
                id,
                || Err("cancelled"),
                || panic!("must preserve control error")
            ),
            Err(NodeReadError::Control("cancelled"))
        ));
    }
}

#[test]
fn checked_legacy_preserves_aliases_negative_counts_and_header_identity() {
    let (_dir, mut graph) = fixture();
    let mut bytes = call(99);
    for at in [13, 29, 45] {
        bytes[at..at + 4].copy_from_slice(&(-7i32).to_be_bytes());
    }
    install(&mut graph, &[(3, bytes.clone())], &[(8, 3)]);
    assert!(graph.checked_node(0, ok).unwrap().is_none());
    assert!(graph.checked_node(100, ok).unwrap().is_none());
    assert!(graph.checked_frames.get().is_none());
    for id in [3, 8] {
        let checked = graph.checked_node(id, ok).unwrap().unwrap();
        assert_eq!(checked.id, 99);
        assert!(
            matches!(checked.kind, crate::NodeKind::CallSite { ref arguments, .. } if arguments.is_empty())
        );
        assert_eq!(
            format!("{checked:?}"),
            format!("{:?}", graph.node(id).unwrap())
        );
    }
    graph.validate_node_records(None, ok).unwrap();
    assert!(Node::validate_frame(&bytes, 3, 3).is_err());
}

#[test]
fn batch_endpoint_lookup_requires_complete_proof_and_uses_offset_identity() {
    use crate::node::NodeEndpointLookup;
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, record(99, TAG_INT_CONSTANT, &[1]))],
        &[(8, 3)],
    );
    graph
        .validate_node_records(Some(&[TAG_INT_CONSTANT]), ok)
        .unwrap();
    assert!(graph.proven_node_endpoints().is_none());
    assert!(matches!(
        graph.validate_node_records(None, || Err("stop")),
        Err(NodeReadError::Control("stop"))
    ));
    assert!(graph.proven_node_endpoints().is_none());
    graph.validate_node_records(None, ok).unwrap();
    let lookup = graph.proven_node_endpoints().unwrap();
    for (id, exists) in [
        (3, true),
        (8, true),
        (4, false),
        (99, false),
        (u32::MAX, false),
    ] {
        assert_eq!(lookup.contains(id).unwrap(), exists);
        assert_eq!(graph.validate_node_record(id, ok).unwrap(), exists);
    }
}

#[test]
fn checked_legacy_literal_fallback_and_large_record_are_not_portable_limits() {
    let (_dir, mut graph) = fixture();
    let mut bytes = record(4, TAG_ENUM_CONSTANT, &[0, 0, 1]);
    bytes.push(255);
    bytes.extend(0u32.to_be_bytes());
    install(&mut graph, &[(4, bytes.clone())], &[]);
    assert!(matches!(graph.checked_node(4, ok).unwrap().unwrap().kind,
        crate::NodeKind::EnumConstant { args, .. } if matches!(args.as_slice(), [crate::AnyValue::Str(0)])));
    assert!(Node::validate_frame(&bytes, 3, 4).is_err());
    let count = graphite_schema::MAX_WIRE_BYTES + 1;
    let mut large = record(4, TAG_ENUM_CONSTANT, &[0, 0, count as i32]);
    large.resize(large.len() + count, 6); // legacy nulls, no per-value allocation in validation
    install(&mut graph, &[(4, large)], &[]);
    graph
        .validate_node_records(Some(&[TAG_ENUM_CONSTANT]), ok)
        .unwrap();
}

#[test]
fn checked_records_reject_cross_frame_reads_all_sids_and_dangling_references() {
    let (_dir, mut graph) = fixture();
    let mut crossing = call(3);
    crossing[45..49].copy_from_slice(&1i32.to_be_bytes());
    install(
        &mut graph,
        &[(3, crossing), (7, record(7, TAG_INT_CONSTANT, &[42]))],
        &[],
    );
    assert!(graph.node(3).is_some()); // the old decoder consumes the next record's header as an argument
    assert!(matches!(
        graph.checked_node(3, ok),
        Err(NodeReadError::Invalid { .. })
    ));
    graph
        .validate_node_records(Some(&[TAG_INT_CONSTANT]), ok)
        .unwrap();
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
    for at in [5, 9, 17, 21, 25, 33] {
        // includes return-type IDs, outside the four scalar fields
        let mut invalid = call(3);
        invalid[at..at + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        install(&mut graph, &[(3, invalid)], &[]);
        assert!(
            matches!(
                graph.checked_node(3, ok),
                Err(NodeReadError::Invalid { .. })
            ),
            "SID at {at}"
        );
    }
    let mut missing = call(3);
    missing[41..45].copy_from_slice(&(-2i32).to_be_bytes()); // only -1 is absent
    install(&mut graph, &[(3, missing)], &[]);
    assert!(matches!(
        graph.checked_node(3, ok),
        Err(NodeReadError::Invalid { .. })
    ));
    let mut cyclic = call(3);
    cyclic[41..45].copy_from_slice(&3i32.to_be_bytes());
    install(&mut graph, &[(3, cyclic)], &[]);
    graph.checked_node(3, ok).unwrap().unwrap();
}

#[test]
fn checked_domains_distinguish_unsupported_absent_and_invalid_index_claims() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (3, vec![0, 0, 0, 3, 255]),
            (7, record(7, TAG_INT_CONSTANT, &[42])),
        ],
        &[],
    );
    graph
        .validate_node_records(Some(&[TAG_INT_CONSTANT]), ok)
        .unwrap();
    graph.validate_node_records(Some(&[]), ok).unwrap();
    assert!(matches!(
        graph.checked_node(3, ok),
        Err(NodeReadError::Unsupported { .. })
    ));
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Unsupported { .. })
    ));
    assert!(graph.checked_node(0, ok).unwrap().is_none());
    graph.type_index[TAG_INT_CONSTANT as usize].push(0);
    graph.checked_node_domains = std::sync::atomic::AtomicU32::new(0);
    graph.checked_frames = std::sync::OnceLock::new();
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_INT_CONSTANT]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
    graph.type_index[TAG_INT_CONSTANT as usize] = vec![];
    graph.checked_node_domains = std::sync::atomic::AtomicU32::new(0);
    graph.checked_frames = std::sync::OnceLock::new();
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_INT_CONSTANT]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
}

#[test]
fn checked_validation_preserves_control_errors_and_retries_every_interruption() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, call(3)), (7, record(7, TAG_INT_CONSTANT, &[42]))],
        &[],
    );
    let mut polls = 0;
    graph
        .validate_node_records(None, || {
            polls += 1;
            Ok::<_, usize>(())
        })
        .unwrap();
    for stop in 1..=polls {
        graph.checked_frames = std::sync::OnceLock::new();
        graph.checked_node_domains = std::sync::atomic::AtomicU32::new(0);
        let mut seen = 0;
        let result = graph.validate_node_records(None, || {
            seen += 1;
            if seen == stop {
                Err(stop)
            } else {
                Ok(())
            }
        });
        assert!(matches!(result, Err(NodeReadError::Control(actual)) if actual == stop));
        graph.validate_node_records(None, ok).unwrap();
    }
    // The physical inventory itself is never published if its final checkpoint fails.
    graph.checked_frames = std::sync::OnceLock::new();
    graph.checked_node_domains = std::sync::atomic::AtomicU32::new(0);
    let mut inventory_polls = 0;
    graph
        .checked_frames(&mut || {
            inventory_polls += 1;
            Ok::<_, usize>(())
        })
        .unwrap();
    graph.checked_frames = std::sync::OnceLock::new();
    graph.checked_node_domains = std::sync::atomic::AtomicU32::new(0);
    let mut seen = 0;
    assert!(matches!(
        graph.checked_frames(&mut || {
            seen += 1;
            if seen == inventory_polls {
                Err(71)
            } else {
                Ok(())
            }
        }),
        Err(NodeReadError::Control(71))
    ));
    assert!(graph.checked_frames.get().is_none());
    graph.checked_node(3, ok).unwrap().unwrap();
}

#[test]
fn positive_domain_proof_reuses_records_without_materialization_and_keeps_hot_cancellation() {
    let (_dir, mut graph) = fixture();
    let mut bytes = call(3);
    // A nonempty parameter list makes a cold semantic walk observably different
    // from the fixed entry/final checkpoints of a proven record access.
    bytes[13..17].copy_from_slice(&2i32.to_be_bytes());
    bytes.splice(17..17, [0u8; 8]);
    install(&mut graph, &[(3, bytes)], &[]);
    let mut cold = 0;
    assert!(graph
        .validate_node_record(3, || {
            cold += 1;
            ok()
        })
        .unwrap());
    assert_eq!(graph.proven_node_domains(), 0); // a one-record read is not a domain proof
    graph
        .validate_node_records(Some(&[TAG_CALL_SITE_NODE, TAG_CALL_SITE_NODE]), ok)
        .unwrap();
    let mut hot = 0;
    assert!(graph
        .validate_node_record(3, || {
            hot += 1;
            ok()
        })
        .unwrap());
    assert_eq!(hot, 2);
    assert!(cold > hot);
    for stop in [1, 2] {
        let mut polls = 0;
        assert!(matches!(
            graph.validate_node_record(3, || {
                polls += 1;
                if polls == stop {
                    Err(19)
                } else {
                    Ok(())
                }
            }),
            Err(NodeReadError::Control(19))
        ));
        let mut polls = 0;
        assert!(matches!(
            graph.validate_node_records(Some(&[TAG_CALL_SITE_NODE]), || {
                polls += 1;
                if polls == stop {
                    Err(23)
                } else {
                    Ok(())
                }
            }),
            Err(NodeReadError::Control(23))
        ));
    }
    assert!(graph.validate_node_record(3, ok).unwrap());
}

#[test]
fn known_domain_proofs_do_not_certify_unknown_kinds_or_publish_cancelled_tail() {
    let (_dir, mut graph) = fixture();
    install(&mut graph, &[(3, call(3)), (7, vec![0, 0, 0, 7, 255])], &[]);
    let known: Vec<_> = (0..crate::node::TAG_COUNT as u8).collect();
    graph.validate_node_records(Some(&known), ok).unwrap();
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Unsupported { .. })
    ));
    assert!(matches!(
        graph.validate_node_records(Some(&[255]), ok),
        Err(NodeReadError::Unsupported { .. })
    ));
    assert!(matches!(
        graph.validate_node_record(7, ok),
        Err(NodeReadError::Unsupported { .. })
    ));

    install(&mut graph, &[(3, call(3))], &[]);
    graph.checked_frames(&mut ok).unwrap();
    // Measure a separate cold graph so its completed per-record proofs cannot
    // change the cancellation traversal's checkpoint sequence.
    let (_measured_dir, mut measured) = fixture();
    install(&mut measured, &[(3, call(3))], &[]);
    measured.checked_frames(&mut ok).unwrap();
    let mut total = 0;
    measured
        .validate_node_records(None, || {
            total += 1;
            ok()
        })
        .unwrap();
    let mut seen = 0;
    assert!(matches!(
        graph.validate_node_records(None, || {
            seen += 1;
            if seen == total {
                Err(37)
            } else {
                Ok(())
            }
        }),
        Err(NodeReadError::Control(37))
    ));
    assert_eq!(seen, total);
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(!graph.type_index_layout_is_current_unique(None));
    graph.validate_node_records(None, ok).unwrap();
    let mut hot = 0;
    graph
        .validate_node_records(None, || {
            hot += 1;
            ok()
        })
        .unwrap();
    assert_eq!(hot, 2);
}

#[test]
fn concurrent_disjoint_positive_domains_compose_without_losing_either_proof() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, call(3)), (7, record(7, TAG_INT_CONSTANT, &[42]))],
        &[],
    );
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for tag in [TAG_CALL_SITE_NODE, TAG_INT_CONSTANT] {
            let graph = &graph;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                graph.validate_node_records(Some(&[tag]), ok).unwrap();
            });
        }
    });
    for id in [3, 7] {
        let mut checks = 0;
        assert!(graph
            .validate_node_record(id, || {
                checks += 1;
                ok()
            })
            .unwrap());
        assert_eq!(checks, 2);
    }
    graph
        .validate_node_records(Some(&[TAG_INT_CONSTANT, TAG_CALL_SITE_NODE]), ok)
        .unwrap();
}

#[test]
fn append_history_preserves_repeated_ids_cross_kind_replacements_and_obsolete_payload_policy() {
    let (_dir, mut graph) = fixture();
    let mut first = call(3);
    first[37..41].copy_from_slice(&1i32.to_be_bytes());
    let mut last = call(3);
    last[37..41].copy_from_slice(&2i32.to_be_bytes());
    install(&mut graph, &[(3, first), (3, last)], &[]);
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), [3, 3]);
    graph
        .validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok)
        .unwrap();
    assert!(matches!(
        graph.checked_node(3, ok).unwrap().unwrap().kind,
        crate::NodeKind::CallSite { line: Some(2), .. }
    ));

    let mut obsolete = call(3);
    obsolete[45..49].copy_from_slice(&i32::MAX.to_be_bytes());
    install(
        &mut graph,
        &[
            (3, obsolete.clone()),
            (3, record(3, crate::node::TAG_STRING_CONSTANT, &[0])),
        ],
        &[],
    );
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), [3]);
    assert_eq!(graph.ids_by_tag(crate::node::TAG_STRING_CONSTANT), [3]);
    graph
        .validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok)
        .unwrap();
    assert!(matches!(
        graph.checked_node(3, ok).unwrap().unwrap().kind,
        crate::NodeKind::StringConstant(0)
    ));
    graph.validate_node_records(None, ok).unwrap();
    // An alias makes the old body an actual current lookup dependency again.
    install(
        &mut graph,
        &[
            (3, obsolete.clone()),
            (3, record(3, crate::node::TAG_STRING_CONSTANT, &[0])),
        ],
        &[],
    );
    let mut offsets = graph.node_offsets.to_vec();
    offsets[8..16].copy_from_slice(&9u64.to_be_bytes());
    graph.node_offsets = Bytes::owned(offsets);
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok),
        Err(NodeReadError::Invalid { .. })
    ));

    install(
        &mut graph,
        &[
            (3, call(3)),
            (3, record(3, crate::node::TAG_STRING_CONSTANT, &[-1])),
        ],
        &[],
    );
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
    // Without the occurrence index, the malformed old body's boundary cannot be recovered.
    install(
        &mut graph,
        &[
            (3, obsolete),
            (3, record(3, crate::node::TAG_STRING_CONSTANT, &[0])),
        ],
        &[],
    );
    std::fs::remove_file(graph.dir.join("graph.nodeindex")).unwrap();
    graph.source = GraphSource::capture(&graph.dir).unwrap();
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Invalid { .. })
    ));
}

#[test]
fn occurrence_index_multiplicity_and_fail_once_control_are_not_silently_recovered() {
    let (_dir, mut graph) = fixture();
    install(&mut graph, &[(3, call(3)), (3, call(3))], &[]);
    let mut polls = 0;
    graph
        .checked_frames(&mut || {
            polls += 1;
            ok()
        })
        .unwrap();
    for stop in 1..=polls {
        graph.checked_frames = std::sync::OnceLock::new();
        let mut seen = 0;
        // Fail exactly once: swallowing this error and reconstructing would otherwise succeed.
        assert!(matches!(
            graph.checked_frames(&mut || {
                seen += 1;
                if seen == stop {
                    Err(83)
                } else {
                    Ok(())
                }
            }),
            Err(NodeReadError::Control(83))
        ));
        assert!(graph.checked_frames.get().is_none());
    }
    graph.type_index[TAG_CALL_SITE_NODE as usize].pop();
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
    graph.type_index[TAG_CALL_SITE_NODE as usize].extend([3, 3]);
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
}

#[test]
fn occurrence_inventory_reports_selected_multiplicity_and_current_layout_independently() {
    use crate::node::{OccurrenceInventory, TAG_STRING_CONSTANT};
    let (_dir, mut graph) = fixture();
    let calls = Some(&[TAG_CALL_SITE_NODE][..]);
    install(&mut graph, &[(3, call(3))], &[(8, 3)]);
    assert_eq!(
        graph.validate_occurrence_inventory(calls, ok).unwrap(),
        OccurrenceInventory {
            occurrences: 1,
            current_unique: true
        }
    );
    // The lookup alias can name the occurrence instead. It cannot introduce a second row.
    install(&mut graph, &[(3, call(3))], &[(8, 3)]);
    graph.type_index[TAG_CALL_SITE_NODE as usize] = vec![8];
    assert_eq!(
        graph.validate_occurrence_inventory(calls, ok).unwrap(),
        OccurrenceInventory {
            occurrences: 1,
            current_unique: true
        }
    );
    install(&mut graph, &[(3, call(3)), (3, call(3))], &[]);
    assert_eq!(
        graph
            .validate_occurrence_inventory(Some(&[TAG_CALL_SITE_NODE, TAG_CALL_SITE_NODE]), ok)
            .unwrap(),
        OccurrenceInventory {
            occurrences: 2,
            current_unique: false
        }
    );
    install(
        &mut graph,
        &[(3, call(3)), (3, record(3, TAG_STRING_CONSTANT, &[0]))],
        &[],
    );
    for (domain, occurrences, current_unique) in [
        (None, 2, false),
        (calls, 1, false),
        (Some(&[TAG_STRING_CONSTANT][..]), 1, true),
        (Some(&[][..]), 0, true),
    ] {
        assert_eq!(
            graph.validate_occurrence_inventory(domain, ok).unwrap(),
            OccurrenceInventory {
                occurrences,
                current_unique
            }
        );
    }
    assert_eq!(graph.proven_node_domains(), 0);
    assert_eq!(graph.proven_unique_layouts(), 0);
}

#[test]
fn occurrence_inventory_distinct_lookup_ids_can_share_one_current_frame() {
    use crate::node::OccurrenceInventory;
    let (_dir, mut graph) = fixture();
    // The second physical value supersedes the first at ID 3. Both lookup aliases
    // resolve to that second frame; the type list names one alias per occurrence.
    install(
        &mut graph,
        &[
            (3, record(3, TAG_INT_CONSTANT, &[17])),
            (3, record(3, TAG_INT_CONSTANT, &[29])),
        ],
        &[(8, 3), (9, 3)],
    );
    graph.type_index[TAG_INT_CONSTANT as usize] = vec![8, 9];
    let last = graph.node_offset(3).unwrap();
    for alias in [8, 9] {
        assert_eq!(graph.node_offset(alias), Some(last));
        assert_eq!(
            graph.node(alias).unwrap().kind,
            crate::node::NodeKind::IntConstant(29)
        );
    }
    assert_eq!(
        graph
            .validate_occurrence_inventory(Some(&[TAG_INT_CONSTANT]), ok)
            .unwrap(),
        OccurrenceInventory {
            occurrences: 2,
            current_unique: true
        }
    );
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn occurrence_inventory_rejects_missing_phantom_and_invented_occurrences() {
    let (_dir, mut graph) = fixture();
    for (ids, reason) in [
        (vec![], "physical occurrence missing from type index"),
        (vec![3, 200], "type index names an absent node"),
        (
            vec![3, 3],
            "type-index occurrence missing from physical history",
        ),
    ] {
        install(&mut graph, &[(3, call(3))], &[]);
        graph.type_index[TAG_CALL_SITE_NODE as usize] = ids;
        assert!(
            matches!(graph.validate_occurrence_inventory(None, ok), Err(NodeReadError::Invalid { reason: actual, .. }) if actual == reason)
        );
        assert_eq!(graph.proven_node_domains(), 0);
    }
    assert!(matches!(
        graph.validate_occurrence_inventory(Some(&[255]), ok),
        Err(NodeReadError::Unsupported { .. })
    ));
}

#[test]
fn occurrence_inventory_does_not_certify_unused_property_values() {
    use crate::node::{OccurrenceInventory, TAG_STRING_CONSTANT};
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, record(3, TAG_STRING_CONSTANT, &[i32::MAX]))],
        &[],
    );
    assert_eq!(
        graph.validate_occurrence_inventory(None, ok).unwrap(),
        OccurrenceInventory {
            occurrences: 1,
            current_unique: true
        }
    );
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(!graph.type_index_layout_is_current_unique(None));
    assert!(
        matches!(graph.validate_node_records(None, ok), Err(NodeReadError::Invalid { node: Some(3), reason }) if reason == "invalid string ID 2147483647")
    );
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn cancelled_historical_inventory_returns_no_result_or_node_value_proof() {
    use crate::node::OccurrenceInventory;
    let (_dir, mut graph) = fixture();
    install(&mut graph, &[(3, call(3)), (3, call(3))], &[]);
    graph.checked_frames(&mut ok).unwrap();
    let mut checkpoints = 0;
    let expected = OccurrenceInventory {
        occurrences: 2,
        current_unique: false,
    };
    assert_eq!(
        graph
            .validate_occurrence_inventory(None, || {
                checkpoints += 1;
                ok()
            })
            .unwrap(),
        expected
    );
    for stop in [1, checkpoints] {
        // The measured inventory started before lookup-boundary publication.
        graph.checked_frames = std::sync::OnceLock::new();
        graph.checked_frames(&mut ok).unwrap();
        let mut polled = 0;
        assert!(matches!(graph.validate_occurrence_inventory(None, || {
            polled += 1;
            if polled == stop { Err(stop) } else { Ok(()) }
        }), Err(NodeReadError::Control(n)) if n == stop));
        assert_eq!(graph.proven_node_domains(), 0);
        assert_eq!(graph.proven_unique_layouts(), 0);
    }
    assert_eq!(
        graph.validate_occurrence_inventory(None, ok).unwrap(),
        expected
    );
}

#[test]
fn occurrence_layout_eligibility_is_positive_cancel_safe_and_preserves_aliases() {
    let (_dir, mut graph) = fixture();
    let domain = Some(&[TAG_CALL_SITE_NODE][..]);
    install(&mut graph, &[(3, call(3))], &[(8, 3)]);
    assert!(!graph.type_index_layout_is_current_unique(domain));
    let mut total = 0;
    graph
        .validate_node_records(domain, || {
            total += 1;
            ok()
        })
        .unwrap();
    assert!(graph.type_index_layout_is_current_unique(domain));
    assert!(!graph.type_index_layout_is_current_unique(None));
    assert!(!graph.type_index_layout_is_current_unique(Some(&[255])));
    install(&mut graph, &[(3, call(3))], &[(8, 3)]);
    let mut polls = 0;
    assert!(matches!(
        graph.validate_node_records(domain, || {
            polls += 1;
            if polls == total {
                Err(97)
            } else {
                Ok(())
            }
        }),
        Err(NodeReadError::Control(97))
    ));
    assert_eq!(graph.proven_node_domains(), 0);
    assert_eq!(
        graph
            .checked_unique_layouts
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert!(!graph.type_index_layout_is_current_unique(domain));
    graph.validate_node_records(domain, ok).unwrap();
    assert!(graph.type_index_layout_is_current_unique(domain));
    install(&mut graph, &[(3, call(3)), (3, call(3))], &[]);
    graph.validate_node_records(domain, ok).unwrap();
    assert!(!graph.type_index_layout_is_current_unique(domain));
    install(
        &mut graph,
        &[
            (3, call(3)),
            (3, record(3, crate::node::TAG_STRING_CONSTANT, &[0])),
        ],
        &[],
    );
    graph.validate_node_records(None, ok).unwrap();
    assert!(!graph.type_index_layout_is_current_unique(domain));
    assert!(graph.type_index_layout_is_current_unique(Some(&[crate::node::TAG_STRING_CONSTANT])));
    assert!(!graph.type_index_layout_is_current_unique(None));
}

#[test]
fn reordered_occurrence_index_keeps_advisory_header_aliases_and_cancellable_sort() {
    let (_dir, mut graph) = fixture();
    let records: Vec<_> = (0..2051).map(|i| (3, call(100 + i))).collect();
    install(&mut graph, &records, &[]);
    let path = graph.dir.join("graph.nodeindex");
    let bytes = std::fs::read(&path).unwrap();
    let mut reordered = bytes[..8].to_vec();
    for entry in bytes[8..].as_chunks::<13>().0.iter().rev() {
        reordered.extend(entry);
    }
    let staged = graph.dir.join("reordered.index");
    std::fs::write(&staged, reordered).unwrap();
    std::fs::rename(staged, path).unwrap();
    graph.source = GraphSource::capture(&graph.dir).unwrap();
    let mut total = 0;
    graph
        .checked_frames(&mut || {
            total += 1;
            ok()
        })
        .unwrap();
    for stop in 1..=total {
        graph.checked_frames = std::sync::OnceLock::new();
        let mut seen = 0;
        assert!(matches!(
            graph.checked_frames(&mut || {
                seen += 1;
                if seen == stop {
                    Err(109)
                } else {
                    Ok(())
                }
            }),
            Err(NodeReadError::Control(109))
        ));
        assert!(graph.checked_frames.get().is_none());
    }
    graph
        .validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok)
        .unwrap();
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![3; 2051]);
    assert_eq!(graph.checked_node(3, ok).unwrap().unwrap().id, 2150);
    assert!(!graph.type_index_layout_is_current_unique(Some(&[TAG_CALL_SITE_NODE])));
}

fn repeated_target_records() -> Vec<(u32, Vec<u8>)> {
    let mut caller = call(3);
    caller[45..49].copy_from_slice(&3i32.to_be_bytes());
    for id in [7u32, 8, 7] {
        caller.extend(id.to_be_bytes());
    }
    let mut target = record(700, TAG_ENUM_CONSTANT, &[0, 0, 6145]);
    target.resize(target.len() + 6145, 6);
    vec![(3, caller), (7, target)]
}

#[test]
fn repeated_reference_framing_reuses_physical_alias_proof_but_not_semantic_validation() {
    let (_dir, mut graph) = fixture();
    let mut records = repeated_target_records();
    let mut second = records[0].1.clone();
    second[..4].copy_from_slice(&4u32.to_be_bytes());
    records.push((4, second));
    install(&mut graph, &records, &[(8, 7)]);
    graph.checked_frames(&mut ok).unwrap();
    let mut cold = 0;
    graph
        .validate_node_record(3, || {
            cold += 1;
            ok()
        })
        .unwrap();
    let mut warm = 0;
    graph
        .validate_node_record(4, || {
            warm += 1;
            ok()
        })
        .unwrap();
    // The only omitted work is one complete target value-list framing walk:
    // seven bounded value batches and its publication checkpoint, not three walks.
    assert_eq!(cold - warm, 8);
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(matches!(graph.checked_node(3, ok).unwrap().unwrap().kind,
        crate::NodeKind::CallSite { arguments, .. } if arguments == [7,8,7]));

    // Structural reference validity must not certify the target's own string IDs.
    let mut invalid_sid = records.clone();
    invalid_sid[1].1[5..9].copy_from_slice(&u32::MAX.to_be_bytes());
    install(&mut graph, &invalid_sid, &[(8, 7)]);
    graph.validate_node_record(3, ok).unwrap();
    assert!(matches!(
        graph.validate_node_record(7, ok),
        Err(NodeReadError::Invalid { .. })
    ));
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Invalid { .. })
    ));
}

#[test]
fn reference_framing_keeps_corruption_unsupported_and_every_cancellation_retry_observable() {
    let (_dir, mut graph) = fixture();
    let records = repeated_target_records();
    install(&mut graph, &records, &[(8, 7)]);
    graph.checked_frames(&mut ok).unwrap();
    let mut total = 0;
    graph
        .validate_node_record(3, || {
            total += 1;
            ok()
        })
        .unwrap();
    for stop in 1..=total {
        install(&mut graph, &records, &[(8, 7)]);
        graph.checked_frames(&mut ok).unwrap();
        let mut seen = 0;
        assert!(matches!(
            graph.validate_node_record(3, || {
                seen += 1;
                if seen == stop {
                    Err(127)
                } else {
                    Ok(())
                }
            }),
            Err(NodeReadError::Control(127))
        ));
        graph.validate_node_record(3, ok).unwrap();
        assert!(matches!(
            graph.validate_node_record(3, || Err(131)),
            Err(NodeReadError::Control(131))
        ));
    }
    let mut malformed = records.clone();
    malformed[1].1.pop();
    install(&mut graph, &malformed, &[(8, 7)]);
    for _ in 0..2 {
        assert!(matches!(
            graph.validate_node_record(3, ok),
            Err(NodeReadError::Invalid { .. })
        ));
    }
    let mut unsupported = records;
    unsupported[1].1 = record(700, 255, &[]);
    install(&mut graph, &unsupported, &[(8, 7)]);
    for _ in 0..2 {
        assert!(matches!(
            graph.validate_node_record(3, ok),
            Err(NodeReadError::Unsupported { .. })
        ));
    }
}

#[test]
fn semantic_frame_proof_reuses_aliases_without_certifying_a_domain() {
    let (_dir, mut graph) = fixture();
    let records = repeated_target_records();
    install(&mut graph, &records, &[(8, 7), (9, 3)]);
    graph.checked_frames(&mut ok).unwrap();
    let mut cold = 0;
    graph
        .validate_node_record(3, || {
            cold += 1;
            ok()
        })
        .unwrap();
    let mut warm = 0;
    graph
        .validate_node_record(9, || {
            warm += 1;
            ok()
        })
        .unwrap();
    assert!(
        cold > warm + 8,
        "semantic reuse must omit more than target framing"
    );
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(!graph.type_index_layout_is_current_unique(Some(&[TAG_CALL_SITE_NODE])));
    assert!(matches!(graph.checked_node(9, ok).unwrap().unwrap().kind,
        crate::NodeKind::CallSite { arguments, .. } if arguments == [7, 8, 7]));
    assert!(matches!(
        graph.validate_node_record(9, || Err(151)),
        Err(NodeReadError::Control(151))
    ));
    let mut consumed = 0;
    assert!(matches!(
        graph.validate_node_record(9, || {
            consumed += 1;
            if consumed > 1 {
                Err(152)
            } else {
                Ok(())
            }
        }),
        Err(NodeReadError::Control(152))
    ));
    graph.validate_node_records(None, ok).unwrap();
    assert!(graph.type_index_layout_is_current_unique(None));
}

#[test]
fn packed_proof_boundaries_preserve_aliases_and_separate_semantics() {
    let (_dir, mut graph) = fixture();
    let records: Vec<_> = (0..66)
        .map(|id| {
            (
                id,
                record(id, crate::node::TAG_STRING_CONSTANT, &[i32::MAX]),
            )
        })
        .collect();
    let aliases: Vec<_> = (0..66).map(|id| (id + 100, id)).collect();
    install(&mut graph, &records, &aliases);
    graph.checked_frames(&mut ok).unwrap();
    for id in [31, 32, 63, 64] {
        assert!(matches!(
            graph.checked_endpoint_kind(id, ok, || Err("still cold")),
            Err(NodeReadError::Control("still cold"))
        ));
        assert_eq!(
            graph.checked_endpoint_kind(id, ok, ok).unwrap(),
            Some(crate::node::TAG_STRING_CONSTANT)
        );
        assert_eq!(
            graph
                .checked_endpoint_kind(id + 100, ok, || Err("unexpected cold alias"))
                .unwrap(),
            Some(crate::node::TAG_STRING_CONSTANT)
        );
        assert!(matches!(
            graph.validate_node_record(id + 100, ok),
            Err(NodeReadError::Invalid { .. })
        ));
    }
    for id in (0..66).filter(|id| ![31, 32, 63, 64].contains(id)) {
        assert!(matches!(
            graph.checked_endpoint_kind(id, ok, || Err("neighbor remains cold")),
            Err(NodeReadError::Control("neighbor remains cold"))
        ));
    }
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn packed_proof_concurrent_publications_preserve_each_record_state() {
    let (_dir, mut graph) = fixture();
    let records: Vec<_> = (0..66)
        .map(|id| {
            let (tag, value) = if id % 2 == 0 || [31, 63].contains(&id) {
                (TAG_INT_CONSTANT, 17)
            } else {
                (crate::node::TAG_STRING_CONSTANT, i32::MAX)
            };
            (id, record(id, tag, &[value]))
        })
        .collect();
    let aliases: Vec<_> = (0..66).map(|id| (id + 100, id)).collect();
    install(&mut graph, &records, &aliases);
    graph.checked_frames(&mut ok).unwrap();
    let start = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        let graph = &graph;
        let start = &start;
        scope.spawn(move || {
            start.wait();
            for id in (0..66).filter(|id| id % 2 == 0 || [31, 63].contains(id)) {
                assert!(graph.validate_node_record(id, ok).unwrap());
            }
        });
        for parity in [0, 1] {
            scope.spawn(move || {
                start.wait();
                for id in (parity..66).step_by(2) {
                    assert!(graph.checked_endpoint_kind(id, ok, ok).unwrap().is_some());
                }
            });
        }
    });
    for id in 0..66 {
        let tag = if id % 2 == 0 || [31, 63].contains(&id) {
            assert!(graph
                .validate_traversal_node(id + 100, ok, || Err("semantic proof lost"))
                .unwrap());
            TAG_INT_CONSTANT
        } else {
            assert!(matches!(
                graph.validate_node_record(id + 100, ok),
                Err(NodeReadError::Invalid { .. })
            ));
            crate::node::TAG_STRING_CONSTANT
        };
        assert_eq!(
            graph
                .checked_endpoint_kind(id + 100, ok, || Err("framing proof lost"))
                .unwrap(),
            Some(tag)
        );
    }
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn semantic_proof_enables_alias_framing_only_after_successful_publication() {
    let (_dir, mut graph) = fixture();
    // No reference can independently publish this frame's proof during validation.
    install(
        &mut graph,
        &[(3, record(3, TAG_INT_CONSTANT, &[17]))],
        &[(8, 3)],
    );
    graph.checked_frames(&mut ok).unwrap();
    assert!(matches!(
        graph.validate_traversal_node(3, ok, || Err("before semantic publication")),
        Err(NodeReadError::Control("before semantic publication"))
    ));
    assert!(matches!(
        graph.checked_endpoint_kind(8, ok, || Err("alias still requires framing")),
        Err(NodeReadError::Control("alias still requires framing"))
    ));

    assert!(graph.validate_node_record(3, ok).unwrap());
    assert_eq!(
        graph
            .checked_endpoint_kind(8, ok, || Err("unexpected cold framing"))
            .unwrap(),
        Some(TAG_INT_CONSTANT)
    );
    assert!(matches!(
        graph.checked_endpoint_kind(8, || Err("cancelled warm alias"), ok),
        Err(NodeReadError::Control("cancelled warm alias"))
    ));
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn semantic_frame_final_checkpoint_cancellation_does_not_publish_success() {
    let (_dir, mut graph) = fixture();
    let records = [(3, call(3))];
    install(&mut graph, &records, &[]);
    graph.checked_frames(&mut ok).unwrap();
    let mut cold = 0;
    graph
        .validate_node_record(3, || {
            cold += 1;
            ok()
        })
        .unwrap();
    install(&mut graph, &records, &[]);
    graph.checked_frames(&mut ok).unwrap();
    let mut seen = 0;
    // validate_node_record has one outer checkpoint after the semantic proof.
    assert!(matches!(
        graph.validate_node_record(3, || {
            seen += 1;
            if seen == cold - 1 {
                Err(157)
            } else {
                Ok(())
            }
        }),
        Err(NodeReadError::Control(157))
    ));
    assert_eq!(seen, cold - 1);
    let mut retry = 0;
    graph
        .validate_node_record(3, || {
            retry += 1;
            ok()
        })
        .unwrap();
    assert_eq!(
        retry, cold,
        "cancelled semantic proof must perform its full walk again"
    );
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn semantic_frame_partial_progress_never_hides_later_corruption_or_new_graph_bytes() {
    let (_dir, mut graph) = fixture();
    let mut bad = call(4);
    bad[5..9].copy_from_slice(&u32::MAX.to_be_bytes());
    install(&mut graph, &[(3, call(3)), (4, bad.clone())], &[]);
    for _ in 0..2 {
        assert!(matches!(
            graph.validate_node_records(None, ok),
            Err(NodeReadError::Invalid { node: Some(4), .. })
        ));
        assert_eq!(graph.proven_node_domains(), 0);
        assert!(!graph.type_index_layout_is_current_unique(None));
    }
    let mut reused = 0;
    graph
        .validate_node_record(3, || {
            reused += 1;
            ok()
        })
        .unwrap();
    let (_other_dir, mut other) = fixture();
    install(&mut other, &[(3, call(3))], &[]);
    other.checked_frames(&mut ok).unwrap();
    let mut fresh = 0;
    other
        .validate_node_record(3, || {
            fresh += 1;
            ok()
        })
        .unwrap();
    assert!(
        fresh > reused,
        "completed earlier record remains reusable after domain failure"
    );
    // Identical IDs in another immutable backing cannot inherit the earlier proof.
    let (_corrupt_dir, mut corrupt) = fixture();
    bad[..4].copy_from_slice(&3u32.to_be_bytes());
    install(&mut corrupt, &[(3, bad)], &[]);
    assert!(matches!(
        corrupt.validate_node_record(3, ok),
        Err(NodeReadError::Invalid { node: Some(3), .. })
    ));
}

#[test]
fn semantic_frame_proof_does_not_hide_missing_references_or_stale_occurrence_layout() {
    let (_dir, mut graph) = fixture();
    let mut missing = call(3);
    missing[45..49].copy_from_slice(&1i32.to_be_bytes());
    missing.extend(99u32.to_be_bytes());
    install(&mut graph, &[(3, missing)], &[]);
    for _ in 0..2 {
        assert!(matches!(
            graph.validate_node_record(3, ok),
            Err(NodeReadError::Invalid { .. })
        ));
        assert_eq!(graph.proven_node_domains(), 0);
    }
    install(
        &mut graph,
        &[
            (3, call(3)),
            (3, call(3)),
            (3, record(3, crate::node::TAG_STRING_CONSTANT, &[0])),
        ],
        &[],
    );
    graph.validate_node_record(3, ok).unwrap();
    graph
        .validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok)
        .unwrap();
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![3, 3]);
    assert!(!graph.type_index_layout_is_current_unique(Some(&[TAG_CALL_SITE_NODE])));
    assert!(matches!(
        graph.checked_node(3, ok).unwrap().unwrap().kind,
        crate::NodeKind::StringConstant(_)
    ));
    graph.validate_node_records(None, ok).unwrap();
    assert!(!graph.type_index_layout_is_current_unique(None));
}

#[test]
fn semantic_frame_success_survives_cancelled_domain_without_publishing_the_domain() {
    let (_dir, mut graph) = fixture();
    let records = [(3, call(3)), (4, call(4))];
    install(&mut graph, &records, &[]);
    graph.checked_frames(&mut ok).unwrap();
    let mut total = 0;
    graph
        .validate_node_records(None, || {
            total += 1;
            ok()
        })
        .unwrap();
    install(&mut graph, &records, &[]);
    graph.checked_frames(&mut ok).unwrap();
    let mut seen = 0;
    assert!(matches!(
        graph.validate_node_records(None, || {
            seen += 1;
            if seen == total {
                Err(163)
            } else {
                Ok(())
            }
        }),
        Err(NodeReadError::Control(163))
    ));
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(!graph.type_index_layout_is_current_unique(None));
    // A different request thread may reuse completed records, not the incomplete domain.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut retry = 0;
                graph
                    .validate_node_records(None, || {
                        retry += 1;
                        ok()
                    })
                    .unwrap();
                assert!(retry < total);
                assert!(graph.type_index_layout_is_current_unique(None));
            })
            .join()
            .unwrap();
    });
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![3, 4]);
}

#[test]
fn semantic_frame_publication_is_reused_by_another_request_thread_and_alias() {
    let (_dir, mut graph) = fixture();
    install(&mut graph, &repeated_target_records(), &[(8, 7), (9, 3)]);
    graph.checked_frames(&mut ok).unwrap();
    let (published, ready) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let shared = &graph;
        let producer = scope.spawn(move || {
            let mut cold = 0;
            shared
                .validate_node_record(3, || {
                    cold += 1;
                    ok()
                })
                .unwrap();
            published.send(cold).unwrap();
        });
        let consumer = scope.spawn(move || {
            let cold = ready.recv().unwrap();
            let mut reused = 0;
            shared
                .validate_node_record(9, || {
                    reused += 1;
                    ok()
                })
                .unwrap();
            assert!(cold > reused + 8);
            assert_eq!(shared.proven_node_domains(), 0);
            assert!(matches!(shared.checked_node(9, ok).unwrap().unwrap().kind,
                crate::NodeKind::CallSite { arguments, .. } if arguments == [7, 8, 7]));
            assert!(matches!(
                shared.validate_node_record(9, || Err(167)),
                Err(NodeReadError::Control(167))
            ));
        });
        producer.join().unwrap();
        consumer.join().unwrap();
    });
}

fn canonical(graph: &Graph, tags: Option<&[u8]>) -> bool {
    graph
        .checked_frames(&mut ok)
        .unwrap()
        .canonical_inventory(graph, tags, &mut ok)
        .unwrap()
}

#[test]
fn canonical_inventory_preserves_advisory_headers_aliases_and_selected_domains() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, call(700)), (7, record(900, TAG_INT_CONSTANT, &[42]))],
        &[(8, 3)],
    );
    assert!(canonical(&graph, Some(&[TAG_CALL_SITE_NODE])));
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(!graph.type_index_layout_is_current_unique(Some(&[TAG_CALL_SITE_NODE])));
    graph
        .validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok)
        .unwrap();
    assert_eq!(graph.checked_node(8, ok).unwrap().unwrap().id, 700);
    assert!(graph.type_index_layout_is_current_unique(Some(&[TAG_CALL_SITE_NODE])));
    assert!(!graph.type_index_layout_is_current_unique(None));
    graph.validate_node_records(None, ok).unwrap();
    assert!(matches!(
        graph.checked_node(7, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(42)
    ));
    assert!(graph.type_index_layout_is_current_unique(None));
}

#[test]
fn canonical_inventory_refuses_only_the_fast_path_for_valid_occurrence_variants() {
    let (_dir, mut graph) = fixture();
    install(&mut graph, &[(3, call(3)), (3, call(3))], &[]);
    assert!(!canonical(&graph, None));
    graph.validate_node_records(None, ok).unwrap();
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![3, 3]);
    assert!(!graph.type_index_layout_is_current_unique(None));
    install(
        &mut graph,
        &[(3, call(3)), (3, record(3, TAG_INT_CONSTANT, &[42]))],
        &[],
    );
    assert!(!canonical(&graph, Some(&[TAG_CALL_SITE_NODE])));
    graph.validate_node_records(None, ok).unwrap();
    assert!(matches!(
        graph.checked_node(3, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(42)
    ));
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![3]);
    install(&mut graph, &[(3, call(3)), (7, call(7))], &[(8, 3)]);
    graph.type_index[TAG_CALL_SITE_NODE as usize].reverse();
    assert!(!canonical(&graph, None));
    graph.validate_node_records(None, ok).unwrap();
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![7, 3]);
    assert!(graph.type_index_layout_is_current_unique(None));
    install(&mut graph, &[(3, call(700))], &[(8, 3)]);
    graph.type_index[TAG_CALL_SITE_NODE as usize] = vec![8];
    assert!(!canonical(&graph, None));
    graph.validate_node_records(None, ok).unwrap();
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![8]);
    assert_eq!(graph.checked_node(8, ok).unwrap().unwrap().id, 700);
}

#[test]
fn canonical_inventory_keeps_unselected_bad_indexes_and_unknown_kinds_out_of_labeled_proof() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (3, record(3, TAG_INT_CONSTANT, &[42])),
            (7, vec![0, 0, 0, 7, 255]),
        ],
        &[],
    );
    graph.type_index[TAG_CALL_SITE_NODE as usize] = vec![999];
    assert!(canonical(&graph, Some(&[TAG_INT_CONSTANT])));
    graph
        .validate_node_records(Some(&[TAG_INT_CONSTANT]), ok)
        .unwrap();
    assert!(matches!(
        graph.checked_node(3, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(42)
    ));
    assert!(!canonical(&graph, None));
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Unsupported { .. })
    ));
    assert!(matches!(
        graph.validate_node_records(Some(&[TAG_CALL_SITE_NODE]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
    assert!(!graph.type_index_layout_is_current_unique(None));
}

#[test]
fn canonical_inventory_does_not_replace_required_inventory_or_semantic_failures() {
    let (_dir, mut graph) = fixture();
    for postings in [vec![], vec![3, 3], vec![99]] {
        install(&mut graph, &[(3, call(3))], &[]);
        graph.type_index[TAG_CALL_SITE_NODE as usize] = postings;
        assert!(!canonical(&graph, None));
        assert!(matches!(
            graph.validate_node_records(None, ok),
            Err(NodeReadError::Invalid { .. })
        ));
        assert_eq!(graph.proven_node_domains(), 0);
    }
    let mut bad = call(3);
    bad[5..9].copy_from_slice(&u32::MAX.to_be_bytes());
    install(&mut graph, &[(3, bad)], &[]);
    assert!(canonical(&graph, None));
    for _ in 0..2 {
        assert!(matches!(
            graph.validate_node_records(None, ok),
            Err(NodeReadError::Invalid { node: Some(3), .. })
        ));
        assert_eq!(graph.proven_node_domains(), 0);
        assert!(!graph.type_index_layout_is_current_unique(None));
    }
}

#[test]
fn canonical_inventory_publication_is_cancel_safe_and_reusable_across_threads() {
    let (_dir, mut graph) = fixture();
    let records = [(3, call(3)), (7, record(7, TAG_INT_CONSTANT, &[42]))];
    install(&mut graph, &records, &[]);
    let mut total = 0;
    graph
        .checked_frames(&mut ok)
        .unwrap()
        .canonical_inventory(&graph, None, &mut || {
            total += 1;
            ok()
        })
        .unwrap();
    for stop in 1..=total {
        install(&mut graph, &records, &[]);
        let frames = graph.checked_frames(&mut ok).unwrap();
        let mut seen = 0;
        assert!(matches!(
            frames.canonical_inventory(&graph, None, &mut || {
                seen += 1;
                if seen == stop {
                    Err(173)
                } else {
                    Ok(())
                }
            }),
            Err(NodeReadError::Control(173))
        ));
        let mut retry = 0;
        assert!(frames
            .canonical_inventory(&graph, None, &mut || {
                retry += 1;
                ok()
            })
            .unwrap());
        assert_eq!(
            retry, total,
            "interrupted inventory must not publish positive bits"
        );
    }
    let frames = graph.checked_frames(&mut ok).unwrap();
    assert!(matches!(
        frames.canonical_inventory(&graph, None, &mut || Err(179)),
        Err(NodeReadError::Control(179))
    ));
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut hot = 0;
                assert!(frames
                    .canonical_inventory(&graph, None, &mut || {
                        hot += 1;
                        ok()
                    })
                    .unwrap());
                assert!(hot < total);
                assert_eq!(graph.proven_node_domains(), 0);
                graph.validate_node_records(None, ok).unwrap();
                assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), vec![3]);
                assert!(matches!(
                    graph.checked_node(7, ok).unwrap().unwrap().kind,
                    crate::NodeKind::IntConstant(42)
                ));
            })
            .join()
            .unwrap();
    });
}

#[test]
fn canonical_known_kind_bits_never_imply_all_or_cross_graph_inventory() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (3, record(3, TAG_INT_CONSTANT, &[42])),
            (7, vec![0, 0, 0, 7, 255]),
        ],
        &[],
    );
    for tag in 0..crate::node::TAG_COUNT as u8 {
        assert!(canonical(&graph, Some(&[tag])));
    }
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(!canonical(&graph, None));
    assert!(!canonical(&graph, Some(&[255])));
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Unsupported { .. })
    ));
    let (_other_dir, mut other) = fixture();
    install(&mut other, &[(3, record(3, TAG_INT_CONSTANT, &[42]))], &[]);
    other.type_index[TAG_INT_CONSTANT as usize].clear();
    assert!(!canonical(&other, Some(&[TAG_INT_CONSTANT])));
    assert!(matches!(
        other.validate_node_records(Some(&[TAG_INT_CONSTANT]), ok),
        Err(NodeReadError::Invalid { .. })
    ));
}

// Keep the generated occurrence inventory and owned records, but exercise the
// production captured-file offset path, including sparse holes and aliases.
fn mapped_offset_fixture() -> (tempfile::TempDir, Graph) {
    let (dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (0, record(0, TAG_INT_CONSTANT, &[11])),
            (0, record(0, TAG_INT_CONSTANT, &[42])),
            (2048, record(2048, TAG_INT_CONSTANT, &[73])),
        ],
        &[(1024, 0)],
    );
    std::fs::write(graph.dir.join("graph.nodeoffsets"), &*graph.node_offsets).unwrap();
    graph.source = GraphSource::capture(&graph.dir).unwrap();
    graph.node_offsets = graph.source.require("graph.nodeoffsets").unwrap();
    (dir, graph)
}

#[cfg(unix)]
#[test]
fn offset_scan_mapping_is_temporary_and_generation_bound() {
    let (dir, graph) = mapped_offset_fixture();
    let temporary = graph.offset_scan_bytes().unwrap();
    assert_eq!(&*temporary, &*graph.node_offsets);
    let Bytes::Mapped { map, .. } = &temporary else {
        panic!("captured file scan must be mapped");
    };
    let Bytes::Mapped { map: lookup, .. } = &graph.node_offsets else {
        panic!("point lookup must be mapped");
    };
    assert!(!std::sync::Arc::ptr_eq(map, lookup));
    let weak = std::sync::Arc::downgrade(map);
    drop(temporary);
    assert!(
        weak.upgrade().is_none(),
        "scan mapping is not retained by Graph"
    );

    std::fs::rename(&graph.dir, dir.path().join("retired")).unwrap();
    std::fs::create_dir(&graph.dir).unwrap();
    std::fs::write(graph.dir.join("graph.nodeoffsets"), b"replacement").unwrap();
    assert_eq!(&*graph.offset_scan_bytes().unwrap(), &*graph.node_offsets);
    std::fs::remove_file(graph.dir.join("graph.nodeoffsets")).unwrap();
    assert_eq!(&*graph.offset_scan_bytes().unwrap(), &*graph.node_offsets);
    graph.validate_node_records(None, ok).unwrap();
    assert!(matches!(
        graph.checked_node(1024, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(42)
    ));
}

#[test]
fn offset_scan_preserves_sparse_aliases_fallback_and_cancelled_retry() {
    let (_dir, graph) = mapped_offset_fixture();
    let mut checkpoints = 0;
    graph
        .validate_node_records(None, || {
            checkpoints += 1;
            ok()
        })
        .unwrap();
    assert!(!graph.type_index_layout_is_current_unique(None));
    assert!(graph.checked_node(1023, ok).unwrap().is_none());
    for (id, value) in [(0, 42), (1024, 42), (2048, 73)] {
        assert!(matches!(graph.checked_node(id, ok).unwrap().unwrap().kind,
            crate::NodeKind::IntConstant(actual) if actual == value));
    }

    let (_retry_dir, retry) = mapped_offset_fixture();
    let mut seen = 0;
    assert!(matches!(
        retry.validate_node_records(None, || {
            seen += 1;
            if seen == checkpoints {
                Err("stop before publication")
            } else {
                ok()
            }
        }),
        Err(NodeReadError::Control("stop before publication"))
    ));
    assert_eq!(retry.proven_node_domains(), 0);
    retry.validate_node_records(None, ok).unwrap();
    assert!(matches!(
        retry.checked_node(1024, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(42)
    ));
}

#[test]
fn offset_scan_rejects_invalid_alias_in_an_otherwise_empty_slot() {
    let (_dir, mut graph) = mapped_offset_fixture();
    // Replace the component before recapturing it; never truncate a live mapping.
    let mut bytes = graph.node_offsets.to_vec();
    bytes[8 + 1023 * 8..16 + 1023 * 8].copy_from_slice(&10u64.to_be_bytes());
    let staged = graph.dir.join("offsets.new");
    std::fs::write(&staged, bytes).unwrap();
    std::fs::rename(staged, graph.dir.join("graph.nodeoffsets")).unwrap();
    graph.source = GraphSource::capture(&graph.dir).unwrap();
    graph.node_offsets = graph.source.require("graph.nodeoffsets").unwrap();
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Invalid {
            node: Some(1023),
            ..
        })
    ));
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn offset_scan_refuses_short_or_mismatched_captured_components() {
    for header_only in [false, true] {
        let (_dir, mut graph) = mapped_offset_fixture();
        let mut bytes = graph.node_offsets.to_vec();
        if header_only {
            bytes[4..8].copy_from_slice(&1i32.to_be_bytes());
        } else {
            bytes.pop();
        }
        let staged = graph.dir.join("offsets.new");
        std::fs::write(&staged, bytes).unwrap();
        std::fs::rename(staged, graph.dir.join("graph.nodeoffsets")).unwrap();
        // Deliberately mismatched test generations exercise the helper's explicit
        // length/header guard without modifying the still-valid point-lookup map.
        graph.source = GraphSource::capture(&graph.dir).unwrap();
        assert!(matches!(
            graph.validate_node_records(None, ok),
            Err(NodeReadError::Invalid { .. })
        ));
        assert_eq!(graph.proven_node_domains(), 0);
    }
}

#[test]
fn offset_scan_preserves_container_and_recovered_offset_backings() {
    let (dir, graph) = fixture();
    let archive = dir.path().join("fixture.graphite");
    crate::container::pack(&graph.dir, &archive).unwrap();
    let contained = Graph::load(&archive).unwrap();
    assert_eq!(
        &*contained.offset_scan_bytes().unwrap(),
        &*contained.node_offsets
    );
    contained.validate_node_records(None, ok).unwrap();
    assert!(matches!(
        contained.checked_node(0, ok).unwrap().unwrap().kind,
        crate::NodeKind::StringConstant(_)
    ));
    std::fs::remove_file(graph.dir.join("graph.nodeoffsets")).unwrap();
    assert!(Graph::load(&graph.dir).is_err());
    std::fs::remove_file(graph.dir.join("graph.manifest")).unwrap();
    let recovered = Graph::load(&graph.dir).unwrap();
    assert_eq!(
        &*recovered.offset_scan_bytes().unwrap(),
        &*recovered.node_offsets
    );
    recovered.validate_node_records(None, ok).unwrap();
    assert_eq!(
        format!("{:?}", contained.checked_node(0, ok).unwrap()),
        format!("{:?}", recovered.checked_node(0, ok).unwrap())
    );
}

fn shift_index_start(graph: &mut Graph, ordinal: usize, pos: usize) {
    let path = graph.dir.join("graph.nodeindex");
    let mut bytes = std::fs::read(&path).unwrap();
    let at = 8 + 13 * ordinal;
    bytes[at + 4] = graph.nodedata()[pos + 4];
    bytes[at + 5..at + 13].copy_from_slice(&(pos as u64).to_be_bytes());
    let new = graph.dir.join("staged-nodeindex");
    std::fs::write(&new, bytes).unwrap();
    std::fs::rename(new, path).unwrap();
    graph.source = GraphSource::capture(&graph.dir).unwrap();
}

fn set_lookup(graph: &mut Graph, id: u32, pos: usize) {
    let mut offsets = graph.node_offsets.to_vec();
    let at = 8 + id as usize * 8;
    offsets[at..at + 8].copy_from_slice(&(pos as u64 + 1).to_be_bytes());
    graph.node_offsets = Bytes::owned(offsets);
}

#[test]
fn selected_frame_resolves_sparse_and_aliased_slots_with_a_nonzero_first_id() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (10, record(80, TAG_INT_CONSTANT, &[101])),
            (11, record(81, TAG_INT_CONSTANT, &[102])),
            (14, record(82, TAG_INT_CONSTANT, &[103])),
            (13, record(83, TAG_INT_CONSTANT, &[104])),
        ],
        &[(2, 11), (12, 13)],
    );
    // 10 and 11 are a dense prefix; 2 is below it and 12's predicted
    // ordinal is in bounds but points to the wrong physical record.
    for (id, header, value) in [
        (10, 80, 101),
        (11, 81, 102),
        (2, 81, 102),
        (12, 83, 104),
        (14, 82, 103),
        (13, 83, 104),
    ] {
        let node = graph.checked_node(id, ok).unwrap().unwrap();
        assert_eq!(node.id, header);
        assert!(matches!(node.kind, crate::NodeKind::IntConstant(v) if v==value));
        assert!(graph.validate_traversal_node(id, ok, ok).unwrap());
    }
    assert!(graph.checked_node(3, ok).unwrap().is_none());
    assert!(
        graph
            .validate_occurrence_inventory(None, ok)
            .unwrap()
            .current_unique
    );
}

#[test]
fn selected_frame_uses_persisted_lookup_even_for_an_earlier_same_id_occurrence() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (3, record(90, TAG_INT_CONSTANT, &[11])),
            (3, record(91, TAG_INT_CONSTANT, &[22])),
        ],
        &[],
    );
    set_lookup(&mut graph, 3, 8);
    let prior = graph.node(3).unwrap();
    let checked = graph.checked_node(3, ok).unwrap().unwrap();
    assert_eq!((prior.id, checked.id), (90, 90));
    assert!(matches!(prior.kind, crate::NodeKind::IntConstant(11)));
    assert!(matches!(checked.kind, crate::NodeKind::IntConstant(11)));
    let inv = graph.validate_occurrence_inventory(None, ok).unwrap();
    assert_eq!(inv.occurrences, 2);
    assert!(!inv.current_unique);
    graph.validate_node_records(None, ok).unwrap();
}

#[test]
fn selected_frame_retries_missing_start_and_wrong_end_after_a_different_point_succeeds() {
    for fake in [16, 18] {
        let (_dir, mut graph) = fixture();
        install(
            &mut graph,
            &[
                (0, record(0, TAG_INT_CONSTANT, &[41])),
                (1, record(1, TAG_INT_CONSTANT, &[42])),
                (2, record(2, TAG_INT_CONSTANT, &[43])),
            ],
            &[],
        );
        shift_index_start(&mut graph, 1, fake);
        for (id, value) in [(2, 43), (1, 42), (0, 41), (2, 43)] {
            assert!(
                matches!(graph.checked_node(id,ok).unwrap().unwrap().kind,crate::NodeKind::IntConstant(n) if n==value)
            );
        }
        assert!(graph.proven_node_endpoints().is_none());
        graph.validate_node_records(None, ok).unwrap();
        assert!(graph.proven_node_endpoints().is_some());
    }
}

#[test]
fn selected_frame_classifies_a_reference_extent_at_the_target_and_preserves_control() {
    let (_dir, mut graph) = fixture();
    let mut referencing = call(3);
    referencing[41..45].copy_from_slice(&1i32.to_be_bytes());
    install(
        &mut graph,
        &[
            (0, record(0, TAG_INT_CONSTANT, &[41])),
            (1, record(1, TAG_INT_CONSTANT, &[42])),
            (2, record(2, TAG_INT_CONSTANT, &[43])),
            (3, referencing),
        ],
        &[],
    );
    shift_index_start(&mut graph, 2, 27);
    graph.checked_frames(&mut ok).unwrap();
    let mut total = 0;
    assert!(graph
        .validate_node_record(3, || {
            total += 1;
            ok()
        })
        .unwrap());
    for stop in 1..=total {
        let mut count = 0;
        assert!(
            matches!(graph.validate_node_record(3,||{count+=1;if count==stop{Err(stop)}else{Ok(())}}),Err(NodeReadError::Control(n)) if n==stop)
        );
        assert_eq!(count, stop);
        assert!(graph.proven_node_endpoints().is_none());
    }
    assert!(matches!(
        graph.checked_node(3, ok).unwrap().unwrap().kind,
        crate::NodeKind::CallSite {
            receiver: Some(1),
            ..
        }
    ));
}

#[test]
fn selected_frame_recovers_count_exceeding_a_too_short_sidecar_extent() {
    let (_dir, mut graph) = fixture();
    let mut call = call(0);
    call[45..49].copy_from_slice(&1i32.to_be_bytes());
    call.extend(1u32.to_be_bytes());
    install(
        &mut graph,
        &[(0, call), (1, record(1, TAG_INT_CONSTANT, &[43]))],
        &[],
    );
    let true_end = graph.node_offset(1).unwrap();
    shift_index_start(&mut graph, 1, true_end - 1);
    assert!(
        matches!(graph.checked_node(0,ok).unwrap().unwrap().kind,crate::NodeKind::CallSite{arguments,..} if arguments==[1])
    );
}

#[test]
fn selected_frame_leaves_unrelated_sparse_alias_until_required_by_reference_or_inventory() {
    let (_dir, mut graph) = fixture();
    let mut referencing = call(3);
    referencing[41..45].copy_from_slice(&8i32.to_be_bytes());
    install(
        &mut graph,
        &[(0, record(0, TAG_INT_CONSTANT, &[41])), (3, referencing)],
        &[(8, 0)],
    );
    set_lookup(&mut graph, 8, 9);
    assert!(matches!(
        graph.checked_node(0, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(41)
    ));
    assert!(matches!(
        graph.validate_occurrence_inventory(None, ok),
        Err(NodeReadError::Invalid { node: Some(8), .. })
    ));
    assert!(graph.proven_node_endpoints().is_none());
    assert!(matches!(
        graph.checked_node(8, ok),
        Err(NodeReadError::Invalid { node: Some(8), .. })
    ));
    assert!(matches!(
        graph.checked_node(3, ok),
        Err(NodeReadError::Invalid { node: Some(3), .. })
    ));
    assert!(matches!(
        graph.validate_node_records(None, ok),
        Err(NodeReadError::Invalid { .. })
    ));
    assert!(graph.proven_node_endpoints().is_none());
}

#[test]
fn selected_frame_invalid_string_does_not_trigger_index_reconstruction() {
    let mut counts = Vec::new();
    for indexed in [false, true] {
        let (_dir, mut graph) = fixture();
        install(
            &mut graph,
            &[(3, record(3, crate::node::TAG_STRING_CONSTANT, &[-1]))],
            &[],
        );
        if !indexed {
            std::fs::remove_file(graph.dir.join("graph.nodeindex")).unwrap();
            graph.source = GraphSource::capture(&graph.dir).unwrap();
        }
        graph.checked_frames(&mut ok).unwrap();
        let mut count = 0;
        assert!(matches!(
            graph.checked_node(3, || {
                count += 1;
                ok()
            }),
            Err(NodeReadError::Invalid { node: Some(3), .. })
        ));
        counts.push(count);
    }
    assert_eq!(counts[0], counts[1]);
}

#[test]
fn selected_frame_recovers_an_absent_or_truncated_occurrence_index() {
    for truncated in [false, true] {
        let (_dir, mut graph) = fixture();
        install(
            &mut graph,
            &[
                (0, record(0, TAG_INT_CONSTANT, &[41])),
                (1, record(1, TAG_INT_CONSTANT, &[42])),
            ],
            &[],
        );
        let path = graph.dir.join("graph.nodeindex");
        if truncated {
            let mut bytes = std::fs::read(&path).unwrap();
            bytes.pop();
            let staged = graph.dir.join("broken-nodeindex");
            std::fs::write(&staged, bytes).unwrap();
            std::fs::rename(staged, &path).unwrap();
        } else {
            std::fs::remove_file(path).unwrap();
        }
        graph.source = GraphSource::capture(&graph.dir).unwrap();
        assert!(matches!(
            graph.checked_node(1, ok).unwrap().unwrap().kind,
            crate::NodeKind::IntConstant(42)
        ));
    }
}

#[test]
fn selected_frame_inventory_discards_phantom_kind_from_shifted_directory() {
    let (_dir, mut graph) = fixture();
    let records: Vec<_> = (0..3)
        .map(|id| (id, record(id, TAG_INT_CONSTANT, &[40 + id as i32])))
        .collect();
    install(&mut graph, &records, &[]);
    shift_index_start(&mut graph, 1, 16); // byte 20 is id1's low byte, the StringConstant tag
    assert_eq!(graph.nodedata()[20], crate::node::TAG_STRING_CONSTANT);
    let inv = graph
        .validate_occurrence_inventory(Some(&[crate::node::TAG_STRING_CONSTANT]), ok)
        .unwrap();
    assert_eq!(inv.occurrences, 0);
    assert!(inv.current_unique);
    // Recovery did not bless the original disputed table.
    assert!(!graph
        .checked_frames
        .get()
        .unwrap()
        .lookup_boundaries_complete());
    assert_eq!(graph.proven_node_domains(), 0);
}

#[test]
fn selected_frame_inventory_rejects_false_zero_even_if_only_an_unlisted_alias_exposes_true_start() {
    for alias_only in [false, true] {
        let (_dir, mut graph) = fixture();
        let records = [
            (0, record(0, TAG_INT_CONSTANT, &[41])),
            (1, record(1, crate::node::TAG_STRING_CONSTANT, &[0])),
            (2, record(2, TAG_INT_CONSTANT, &[43])),
        ];
        install(&mut graph, &records, &[(8, 1)]);
        graph.type_index[crate::node::TAG_STRING_CONSTANT as usize].clear();
        if alias_only {
            let mut slots = graph.node_offsets.to_vec();
            slots[16..24].fill(0); // no ID in the sidecar or remaining postings points to 17
            graph.node_offsets = Bytes::owned(slots);
        }
        assert_eq!(graph.node_offset(8), Some(17));
        shift_index_start(&mut graph, 1, 18);
        assert_eq!(graph.nodedata()[22], TAG_INT_CONSTANT);
        assert!(
            matches!(graph.validate_occurrence_inventory(Some(&[crate::node::TAG_STRING_CONSTANT]),ok),Err(NodeReadError::Invalid{reason,..}) if reason=="physical occurrence missing from type index")
        );
        assert!(!graph
            .checked_frames
            .get()
            .unwrap()
            .lookup_boundaries_complete());
        assert!(graph.proven_node_endpoints().is_none());
    }
}

#[test]
fn selected_frame_inventory_boundary_publication_requires_final_checkpoint_and_is_reused() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, record(3, TAG_INT_CONSTANT, &[42]))],
        &[(4096, 3)],
    );
    let frames = graph.checked_frames(&mut ok).unwrap();
    let mut last_before_publication = 0;
    let mut cold = 0;
    graph
        .validate_occurrence_inventory(Some(&[TAG_INT_CONSTANT]), || {
            cold += 1;
            if !frames.lookup_boundaries_complete() {
                last_before_publication = cold;
            }
            ok()
        })
        .unwrap();
    assert!(frames.lookup_boundaries_complete());
    assert!(last_before_publication < cold);
    graph.checked_frames = std::sync::OnceLock::new();
    let frames = graph.checked_frames(&mut ok).unwrap();
    let mut polled = 0;
    assert!(matches!(
        graph.validate_occurrence_inventory(Some(&[TAG_INT_CONSTANT]), || {
            polled += 1;
            if polled == last_before_publication {
                Err("final boundary checkpoint")
            } else {
                ok()
            }
        }),
        Err(NodeReadError::Control("final boundary checkpoint"))
    ));
    assert!(!frames.lookup_boundaries_complete());
    graph
        .validate_occurrence_inventory(Some(&[TAG_INT_CONSTANT]), ok)
        .unwrap();
    assert!(frames.lookup_boundaries_complete());
    // A different tag starts with no canonical-inventory bit but the same slot proof.
    let mut warm_empty = 0;
    graph
        .validate_occurrence_inventory(Some(&[crate::node::TAG_STRING_CONSTANT]), || {
            warm_empty += 1;
            ok()
        })
        .unwrap();
    assert!(warm_empty < cold);
    assert!(graph.proven_node_endpoints().is_none());
}

#[test]
fn posting_membership_polls_by_physical_ordinal_and_at_completion() {
    let (_dir, mut graph) = fixture();
    let records: Vec<_> = (0..1026)
        .map(|id| (id, record(id, TAG_INT_CONSTANT, &[17])))
        .collect();
    install(&mut graph, &records, &[]);
    // Warm only frame metadata and occupied-slot boundary checks.
    let int = Some(&[TAG_INT_CONSTANT][..]);
    graph
        .validate_occurrence_membership(Some(&[TAG_ENUM_CONSTANT]), ok)
        .unwrap();
    for domain in [int, Some(&[TAG_CALL_SITE_NODE][..])] {
        // Public entry, ordered-walk entry, ordinals 0/1024, final check.
        // Both domains walk the same physical records, even the sparse one.
        for cancel_at in [4, 5, 6] {
            let mut calls = 0;
            let result = graph.validate_occurrence_membership(domain, || {
                calls += 1;
                if calls == cancel_at {
                    Err("stop")
                } else {
                    Ok(())
                }
            });
            if cancel_at <= 5 {
                assert!(matches!(result, Err(NodeReadError::Control("stop"))));
                assert_eq!(calls, cancel_at);
            } else {
                result.unwrap();
                assert_eq!(calls, 5);
            }
        }
        // The successful retry is reusable, but the caller can still cancel at
        // public entry, ordered-walk entry, or the final positive checkpoint.
        for stop in 1..=3 {
            let mut polls = 0;
            assert!(matches!(
                graph.validate_occurrence_membership(domain, || {
                    polls += 1;
                    if polls == stop {
                        Err("warm")
                    } else {
                        ok()
                    }
                }),
                Err(NodeReadError::Control("warm"))
            ));
        }
        let mut polls = 0;
        graph
            .validate_occurrence_membership(domain, || {
                polls += 1;
                ok()
            })
            .unwrap();
        assert_eq!(polls, 3);
    }
}

#[test]
fn posting_membership_polls_before_reconciling_a_tail_mismatch() {
    let (_dir, mut graph) = fixture();
    let records: Vec<_> = (0..1026)
        .map(|id| (id, record(id, TAG_INT_CONSTANT, &[17])))
        .collect();
    install(&mut graph, &records, &[]);
    graph.type_index[TAG_INT_CONSTANT as usize].pop();
    // An unrelated empty kind warms boundary metadata without testing Int.
    graph
        .validate_occurrence_membership(Some(&[TAG_CALL_SITE_NODE]), ok)
        .unwrap();
    let mut calls = 0;
    let result = graph.validate_occurrence_membership(None, || {
        calls += 1;
        if calls == 5 {
            Err("tail")
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(NodeReadError::Control("tail"))));
    assert_eq!(calls, 5);
    assert!(matches!(graph.validate_occurrence_membership(None, ok),
        Err(NodeReadError::Invalid { reason, .. }) if reason == "physical occurrence missing from type index"));
}

#[test]
fn posting_membership_defers_an_absent_direct_target_but_rejects_omitted_occurrences() {
    let (_dir, mut graph) = fixture();
    let records = [
        (1, record(1, TAG_INT_CONSTANT, &[17])),
        (2, record(2, TAG_INT_CONSTANT, &[29])),
    ];
    install(&mut graph, &records, &[]);
    let mut offsets = graph.node_offsets.to_vec();
    offsets[24..32].fill(0);
    graph.node_offsets = Bytes::owned(offsets);
    let domain = Some(&[TAG_INT_CONSTANT][..]);
    graph.validate_occurrence_membership(domain, ok).unwrap();
    assert!(matches!(
        graph.checked_node(1, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(17)
    ));
    assert!(graph.checked_node(2, ok).unwrap().is_none());
    assert!(matches!(
        graph.validate_occurrence_inventory(domain, ok),
        Err(NodeReadError::Invalid { node: Some(2), .. })
    ));
    install(&mut graph, &records, &[]);
    graph.type_index[TAG_INT_CONSTANT as usize].remove(0);
    assert!(
        matches!(graph.validate_occurrence_membership(domain,ok),Err(NodeReadError::Invalid{reason,..}) if reason=="physical occurrence missing from type index")
    );
}

#[test]
fn posting_membership_accepts_reordered_duplicates_and_cross_kind_replacements() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (2, call(90)),
            (1, call(91)),
            (2, call(92)),
            (2, record(93, TAG_INT_CONSTANT, &[29])),
        ],
        &[],
    );
    graph.type_index[TAG_CALL_SITE_NODE as usize] = vec![2, 2, 1];
    graph.validate_occurrence_membership(None, ok).unwrap();
    assert_eq!(graph.ids_by_tag(TAG_CALL_SITE_NODE), &[2, 2, 1]);
    assert!(matches!(
        graph.checked_node(2, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(29)
    ));
    assert_eq!(graph.proven_node_domains(), 0);
    assert_eq!(graph.proven_unique_layouts(), 0);
    assert!(matches!(
        graph.validate_occurrence_membership(Some(&[255]), ok),
        Err(NodeReadError::Unsupported { .. })
    ));
    assert!(matches!(
        graph.validate_occurrence_membership(None, || Err(41)),
        Err(NodeReadError::Control(41))
    ));
}

#[test]
fn posting_membership_reconciles_aliases_independently_of_posting_order() {
    for ids in [vec![3, 1], vec![1, 3]] {
        let (_dir, mut graph) = fixture();
        install(
            &mut graph,
            &[
                (1, record(91, TAG_INT_CONSTANT, &[17])),
                (2, record(92, TAG_INT_CONSTANT, &[29])),
            ],
            &[(3, 1)],
        );
        let pos = graph.node_offset(2).unwrap();
        set_lookup(&mut graph, 1, pos);
        graph.type_index[TAG_INT_CONSTANT as usize] = ids;
        graph.validate_occurrence_membership(None, ok).unwrap();
        assert_eq!(graph.checked_node(1, ok).unwrap().unwrap().id, 92);
        assert_eq!(graph.checked_node(3, ok).unwrap().unwrap().id, 91);
    }
    let (_dir, mut graph) = fixture();
    install(&mut graph, &[(1, record(1, TAG_INT_CONSTANT, &[11]))], &[]);
    graph.type_index[TAG_INT_CONSTANT as usize] = vec![8];
    assert!(matches!(
        graph.validate_occurrence_membership(None, ok),
        Err(NodeReadError::Invalid { node: Some(8), .. })
    ));
}

#[test]
fn posting_membership_rechecks_boundaries_before_accepting_an_empty_kind() {
    use crate::node::TAG_STRING_CONSTANT;
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (0, record(0, TAG_INT_CONSTANT, &[41])),
            (1, record(1, TAG_STRING_CONSTANT, &[0])),
            (2, record(2, TAG_INT_CONSTANT, &[43])),
        ],
        &[],
    );
    shift_index_start(&mut graph, 1, 18);
    graph.type_index[TAG_STRING_CONSTANT as usize].clear();
    assert!(
        matches!(graph.validate_occurrence_membership(Some(&[TAG_STRING_CONSTANT]),ok),Err(NodeReadError::Invalid{reason,..}) if reason=="physical occurrence missing from type index")
    );
}

#[test]
fn posting_membership_displaces_each_duplicate_once_and_rejects_a_closed_alias_cycle() {
    let (_dir, mut graph) = fixture();
    let repeated = [
        (1, record(1, TAG_INT_CONSTANT, &[1])),
        (1, record(1, TAG_INT_CONSTANT, &[2])),
        (2, record(2, TAG_INT_CONSTANT, &[3])),
        (2, record(2, TAG_INT_CONSTANT, &[4])),
    ];
    install(&mut graph, &repeated, &[(3, 1)]);
    let pos = graph.node_offset(2).unwrap();
    set_lookup(&mut graph, 1, pos);
    graph.type_index[TAG_INT_CONSTANT as usize] = vec![3, 1, 3, 1];
    graph.validate_occurrence_membership(None, ok).unwrap();
    let records = [
        (1, record(1, TAG_INT_CONSTANT, &[1])),
        (2, record(2, TAG_INT_CONSTANT, &[2])),
        (4, record(4, TAG_INT_CONSTANT, &[4])),
    ];
    install(&mut graph, &records, &[(3, 1)]);
    let (one, two) = (graph.node_offset(1).unwrap(), graph.node_offset(2).unwrap());
    set_lookup(&mut graph, 1, two);
    set_lookup(&mut graph, 2, one);
    graph.type_index[TAG_INT_CONSTANT as usize] = vec![1, 2, 3];
    // The surplus at 3 reaches the 1→2→1 cycle but cannot account for 4.
    assert!(
        matches!(graph.validate_occurrence_membership(None,ok),Err(NodeReadError::Invalid{reason,..}) if reason=="type-index occurrence missing from physical history")
    );
}

#[test]
fn posting_membership_known_domains_cannot_hide_an_unknown_physical_kind() {
    let (_dir, mut graph) = fixture();
    install(&mut graph, &[(3, call(3)), (7, vec![0, 0, 0, 7, 255])], &[]);
    let known: Vec<_> = (0..crate::node::TAG_COUNT as u8).collect();
    graph
        .validate_occurrence_membership(Some(&known), ok)
        .unwrap();
    assert!(matches!(
        graph.validate_occurrence_membership(None, ok),
        Err(NodeReadError::Unsupported { node: Some(7), .. })
    ));
    assert!(matches!(
        graph.validate_occurrence_membership(Some(&[255]), ok),
        Err(NodeReadError::Unsupported { node: None, .. })
    ));
}

#[test]
fn posting_membership_reconciled_aliases_reuse_only_completed_evidence() {
    fn alias_graph() -> (tempfile::TempDir, Graph) {
        let (dir, mut graph) = fixture();
        install(
            &mut graph,
            &[
                (1, record(1, TAG_INT_CONSTANT, &[17])),
                (1, record(1, TAG_INT_CONSTANT, &[23])),
            ],
            &[(8, 1)],
        );
        graph.type_index[TAG_INT_CONSTANT as usize] = vec![8, 8];
        graph
            .validate_occurrence_membership(Some(&[TAG_CALL_SITE_NODE]), ok)
            .unwrap();
        (dir, graph)
    }
    let (_dir, graph) = alias_graph();
    let mut cold = 0;
    graph
        .validate_occurrence_membership(None, || {
            cold += 1;
            ok()
        })
        .unwrap();
    let (_other, retry) = alias_graph();
    let mut polls = 0;
    assert!(matches!(
        retry.validate_occurrence_membership(None, || {
            polls += 1;
            if polls == cold {
                Err("last")
            } else {
                ok()
            }
        }),
        Err(NodeReadError::Control("last"))
    ));
    polls = 0;
    retry
        .validate_occurrence_membership(None, || {
            polls += 1;
            ok()
        })
        .unwrap();
    assert_eq!(polls, cold);
    polls = 0;
    retry
        .validate_occurrence_membership(Some(&[TAG_INT_CONSTANT]), || {
            polls += 1;
            ok()
        })
        .unwrap();
    assert_eq!(polls, 3);
    assert_eq!(retry.ids_by_tag(TAG_INT_CONSTANT), &[8, 8]);
    assert!(matches!(
        retry.checked_node(8, ok).unwrap().unwrap().kind,
        crate::NodeKind::IntConstant(23)
    ));
    assert!(
        !retry
            .validate_occurrence_inventory(None, ok)
            .unwrap()
            .current_unique
    );
    assert!(!retry.type_index_layout_is_current_unique(None));
}

#[test]
fn posting_membership_is_bound_to_the_captured_graph_across_reload() {
    let (_dir, original) = fixture();
    original.validate_occurrence_membership(None, ok).unwrap();
    // Replace the one persisted StringConstant posting with a phantom ID.
    let path = original.dir.join("graph.typeindex");
    let mut file = std::fs::read(&path).unwrap();
    let id = file.last_chunk_mut::<4>().unwrap();
    assert_eq!(u32::from_be_bytes(*id), 0);
    *id = 73u32.to_be_bytes();
    let staged = original.dir.join("typeindex.new");
    std::fs::write(&staged, file).unwrap();
    std::fs::rename(staged, path).unwrap();
    let next = Graph::load(&original.dir).unwrap();
    next.validate_occurrence_membership(Some(&[TAG_INT_CONSTANT]), ok)
        .unwrap();
    assert!(matches!(
        next.validate_occurrence_membership(None, ok),
        Err(NodeReadError::Invalid { node: Some(73), .. })
    ));
    original.validate_occurrence_membership(None, ok).unwrap();
}

#[test]
fn exact_occurrence_support_ignores_forged_duplicates_and_unrelated_missing_postings() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (0, call(0)),
            (1, record(1, TAG_INT_CONSTANT, &[11])),
            (2, call(2)),
        ],
        &[],
    );
    graph.type_index[TAG_CALL_SITE_NODE as usize] = vec![1, 2, 2];
    let mut offsets = graph.node_offsets.to_vec();
    offsets[8..16].fill(0); // The unrequested id0 has no current lookup.
    graph.node_offsets = Bytes::owned(offsets);
    assert!(graph.checked_node(0, ok).unwrap().is_none());
    assert!(graph.checked_node(1, ok).unwrap().is_some());
    assert_eq!(
        graph.occurrence_support(TAG_CALL_SITE_NODE, 1, ok).unwrap(),
        0
    );
    assert_eq!(
        graph.occurrence_support(TAG_CALL_SITE_NODE, 2, ok).unwrap(),
        1
    );
    assert!(graph
        .validate_occurrence_membership(Some(&[TAG_CALL_SITE_NODE]), ok)
        .is_err());
    assert_eq!(graph.proven_node_domains(), 0);
    assert_eq!(graph.proven_unique_layouts(), 0);
}

#[test]
fn exact_occurrence_support_unions_direct_and_alias_owners_with_advisory_headers() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (1, call(91)),
            (1, call(92)),
            (2, call(93)),
            (2, call(94)),
            (1, record(95, TAG_INT_CONSTANT, &[33])),
        ],
        &[(7, 2)],
    );
    // The direct history survives the cross-kind replacement. The lookup owner
    // is determined by occurrence metadata rather than header IDs 91..95.
    assert_eq!(
        graph.occurrence_support(TAG_CALL_SITE_NODE, 1, ok).unwrap(),
        2
    );
    assert_eq!(
        graph.occurrence_support(TAG_INT_CONSTANT, 1, ok).unwrap(),
        1
    );
    assert_eq!(
        graph.occurrence_support(TAG_CALL_SITE_NODE, 2, ok).unwrap(),
        2
    );
    assert_eq!(
        graph.occurrence_support(TAG_CALL_SITE_NODE, 7, ok).unwrap(),
        2
    );
    let pos = graph.node_offset(2).unwrap();
    set_lookup(&mut graph, 1, pos);
    assert_eq!(
        graph.occurrence_support(TAG_CALL_SITE_NODE, 1, ok).unwrap(),
        4
    );
    assert_eq!(
        graph.occurrence_support(TAG_INT_CONSTANT, 1, ok).unwrap(),
        1
    );
    assert_eq!(graph.checked_node(1, ok).unwrap().unwrap().id, 94);
}

#[test]
fn exact_occurrence_support_recovers_a_disputed_directory_and_obeys_cancellation() {
    use crate::node::TAG_STRING_CONSTANT;
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (0, record(0, TAG_INT_CONSTANT, &[41])),
            (1, record(1, TAG_STRING_CONSTANT, &[0])),
            (2, record(2, TAG_INT_CONSTANT, &[43])),
        ],
        &[],
    );
    shift_index_start(&mut graph, 1, 18);
    assert_eq!(
        graph
            .occurrence_support(TAG_STRING_CONSTANT, 1, ok)
            .unwrap(),
        1
    );
    assert_eq!(
        graph.occurrence_support(TAG_INT_CONSTANT, 1, ok).unwrap(),
        0
    );
    let mut polls = 0;
    assert_eq!(
        graph
            .occurrence_support(TAG_INT_CONSTANT, 2, || {
                polls += 1;
                ok()
            })
            .unwrap(),
        1
    );
    for stop in 1..=polls {
        let mut seen = 0;
        assert!(
            matches!(graph.occurrence_support(TAG_INT_CONSTANT,2,||{seen+=1;if seen==stop{Err(stop)}else{Ok(())}}),Err(NodeReadError::Control(n)) if n==stop)
        );
    }
    assert!(matches!(
        graph.occurrence_support(255, 0, ok),
        Err(NodeReadError::Unsupported { .. })
    ));
}

#[test]
fn checked_posting_sweep_requires_the_actual_sequence_and_a_successful_final_check() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[
            (1, record(1, TAG_INT_CONSTANT, &[4])),
            (1, record(1, TAG_INT_CONSTANT, &[7])),
            (2, record(2, TAG_INT_CONSTANT, &[8])),
        ],
        &[(3, 1)],
    );
    graph.type_index[TAG_INT_CONSTANT as usize] = vec![3, 2, 3];
    graph.validate_occurrence_membership(None, ok).unwrap();
    let tag = TAG_INT_CONSTANT;
    for (ids, final_check) in [
        (vec![3, 2], true),
        (vec![3, 3, 2], true),
        (vec![3, 2, 3, 3], true),
        (vec![3, 2, 3], false),
    ] {
        let mut sweep = graph.checked_posting_sweep();
        for id in ids {
            assert_eq!(sweep.check(tag, id, ok, ok).unwrap(), Some(tag));
        }
        assert_eq!(
            sweep.finish(|| if final_check { ok() } else { Err("cancel") }),
            if final_check { ok() } else { Err("cancel") }
        );
        assert!(!graph.postings_retain_kind(tag));
    }
    let mut sweep = graph.checked_posting_sweep();
    for &id in graph.ids_by_tag(tag) {
        assert_eq!(sweep.check(tag, id, ok, ok).unwrap(), Some(tag));
    }
    sweep.finish(ok).unwrap();
    assert!(graph.postings_retain_kind(tag));
    assert_eq!(graph.ids_by_tag(tag), &[3, 2, 3]);
    assert!(!graph.type_index_layout_is_current_unique(Some(&[tag])));
    assert!(!graph.postings_retain_kind(255));
}

#[test]
fn framing_posting_sweep_preserves_sequence_control_and_value_boundaries() {
    let (_dir, mut graph) = fixture();
    let tag = crate::node::TAG_STRING_CONSTANT;
    install(
        &mut graph,
        &[
            (1, record(1, tag, &[i32::MAX])),
            (2, record(2, tag, &[i32::MAX])),
        ],
        &[(3, 1)],
    );
    graph.type_index[tag as usize] = vec![3, 2, 3];
    for (ids, complete) in [
        (vec![3, 2], true),
        (vec![2, 3, 3], true),
        (vec![3, 2, 3], false),
    ] {
        let mut sweep = graph.checked_posting_sweep();
        for id in ids {
            assert_eq!(sweep.check_framing(tag, id, ok, ok).unwrap(), Some(tag));
        }
        assert_eq!(
            sweep.finish(|| if complete { ok() } else { Err("cancel") }),
            if complete { ok() } else { Err("cancel") }
        );
        assert!(!graph.postings_retain_kind(tag));
    }
    let mut semantic = graph.checked_posting_sweep();
    assert!(matches!(
        semantic.check(tag, 3, ok, ok),
        Err(NodeReadError::Invalid { .. })
    ));
    semantic.finish(ok).unwrap();
    assert!(!graph.postings_retain_kind(tag));
    let mut framing = graph.checked_posting_sweep();
    for &id in graph.ids_by_tag(tag) {
        assert_eq!(framing.check_framing(tag, id, ok, ok).unwrap(), Some(tag));
    }
    framing.finish(ok).unwrap();
    assert!(graph.postings_retain_kind(tag));
    assert_eq!(graph.proven_node_domains(), 0);
    assert!(matches!(
        graph.checked_node(3, ok),
        Err(NodeReadError::Invalid { .. })
    ));
}

#[test]
fn checked_posting_sweep_returns_actual_kinds_and_never_publishes_a_failed_read() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(1, call(1)), (1, record(1, TAG_INT_CONSTANT, &[12]))],
        &[],
    );
    let tag = TAG_CALL_SITE_NODE;
    let mut sweep = graph.checked_posting_sweep();
    assert_eq!(sweep.check(tag, 1, ok, ok).unwrap(), Some(TAG_INT_CONSTANT));
    sweep.finish(ok).unwrap();
    assert!(!graph.postings_retain_kind(tag));

    for missing in [true, false] {
        let mut sweep = graph.checked_posting_sweep();
        assert_eq!(
            sweep.check(TAG_INT_CONSTANT, 1, ok, ok).unwrap(),
            Some(TAG_INT_CONSTANT)
        );
        if missing {
            assert_eq!(sweep.check(tag, 33, ok, ok).unwrap(), None);
        } else {
            assert!(matches!(
                sweep.check(tag, 1, || Err("stop"), ok),
                Err(NodeReadError::Control("stop"))
            ));
        }
        sweep.finish(ok).unwrap();
        assert!(!graph.postings_retain_kind(TAG_INT_CONSTANT));
    }
}

#[test]
fn traversal_inventory_keeps_physical_batch_and_publication_checks_exact() {
    let (_dir, mut graph) = fixture();
    let records: Vec<_> = (0..1025)
        .map(|id| (id, record(id, TAG_INT_CONSTANT, &[0])))
        .collect();
    install(&mut graph, &records, &[]);
    assert!(matches!(
        graph.validate_traversal_inventory(None, || Err("fixed cancellation"), ok),
        Err(NodeReadError::Control("fixed cancellation"))
    ));
    for boundary in [1024, 1025] {
        let selected = std::cell::Cell::new(0);
        let result = graph.validate_traversal_inventory(
            None,
            || {
                selected.set(selected.get() + 1);
                ok()
            },
            || {
                if selected.get() == boundary {
                    Err("physical batch or publication")
                } else {
                    ok()
                }
            },
        );
        assert!(matches!(
            result,
            Err(NodeReadError::Control("physical batch or publication"))
        ));
        assert_eq!(selected.get(), boundary);
    }
    let mut selected = 0;
    let inventory = graph
        .validate_traversal_inventory(
            None,
            || {
                selected += 1;
                ok()
            },
            ok,
        )
        .unwrap();
    assert_eq!(selected, 1025);
    assert_eq!(inventory.occurrences, 1025);
    assert!(inventory.current_unique);
    assert_eq!(graph.proven_node_domains(), 0);
    assert_eq!(
        graph
            .validate_traversal_inventory(None, || Err("unexpected comparison"), ok)
            .unwrap()
            .occurrences,
        1025
    );
    assert!(matches!(
        graph.validate_traversal_inventory(
            None,
            || panic!("cache hit compared a posting"),
            || Err("cached deadline")
        ),
        Err(NodeReadError::Control("cached deadline"))
    ));
}

#[test]
fn traversal_inventory_keeps_historical_declines_and_oversized_tags_exact() {
    let (_dir, mut graph) = fixture();
    install(
        &mut graph,
        &[(3, call(3)), (3, record(3, TAG_INT_CONSTANT, &[42]))],
        &[],
    );
    let selected = std::cell::Cell::new(false);
    let domain = Some(&[TAG_CALL_SITE_NODE][..]);
    assert!(matches!(
        graph.validate_traversal_inventory(
            domain,
            || {
                selected.set(true);
                ok()
            },
            || if selected.get() {
                Err("historical decline")
            } else {
                ok()
            }
        ),
        Err(NodeReadError::Control("historical decline"))
    ));
    assert!(selected.get());
    let result = graph.validate_traversal_inventory(domain, ok, ok).unwrap();
    assert_eq!(result.occurrences, 1);
    assert!(!result.current_unique);
    let oversized = [TAG_INT_CONSTANT; crate::node::TAG_COUNT + 1];
    let result = graph
        .validate_traversal_inventory(Some(&oversized), || Err("unbounded comparison"), ok)
        .unwrap();
    assert_eq!(result.occurrences, 1);
    assert!(result.current_unique);
}

#[test]
fn traversal_resolved_miss_preserves_cold_warm_and_interleaved_publication_checks() {
    for semantic in [false, true] {
        for publish_during_entry in [false, true] {
            let (_dir, mut graph) = fixture();
            install(
                &mut graph,
                &[(3, record(90, TAG_INT_CONSTANT, &[11]))],
                &[(8, 3)],
            );
            graph.checked_frames(&mut ok).unwrap();
            let trace = std::cell::RefCell::new(Vec::new());
            let mut fixed_calls = 0;
            let fixed = || {
                trace.borrow_mut().push('f');
                fixed_calls += 1;
                if publish_during_entry && fixed_calls == 2 {
                    assert!(graph.validate_node_record(8, ok).unwrap());
                }
                ok()
            };
            let exact = || {
                trace.borrow_mut().push('e');
                ok()
            };
            if semantic {
                assert!(graph.validate_traversal_node(3, fixed, exact).unwrap());
            } else {
                assert_eq!(
                    graph.checked_endpoint_kind(3, fixed, exact).unwrap(),
                    Some(TAG_INT_CONSTANT)
                );
            }
            let expected = if publish_during_entry && !semantic {
                vec!['f', 'f', 'e']
            } else {
                vec!['f', 'f', 'e', 'e']
            };
            assert_eq!(*trace.borrow(), expected);
            trace.borrow_mut().clear();
            let fixed = || {
                trace.borrow_mut().push('f');
                ok()
            };
            if semantic {
                assert!(graph
                    .validate_traversal_node(8, fixed, || Err("warm exact"))
                    .unwrap());
            } else {
                assert_eq!(
                    graph
                        .checked_endpoint_kind(8, fixed, || Err("warm exact"))
                        .unwrap(),
                    Some(TAG_INT_CONSTANT)
                );
            }
            assert_eq!(*trace.borrow(), ['f', 'f']);
        }
    }
}

#[test]
fn traversal_resolved_extent_recovery_keeps_temporary_proofs_and_cancellation() {
    for semantic in [false, true] {
        for fake in [16, 18] {
            // Repeated fresh generations and repeated reads must not publish a
            // successful temporary-table proof into the original indexed table.
            for _generation in 0..2 {
                let (_dir, mut graph) = fixture();
                install(
                    &mut graph,
                    &[
                        (0, record(0, TAG_INT_CONSTANT, &[41])),
                        (1, record(1, TAG_INT_CONSTANT, &[42])),
                        (2, record(2, TAG_INT_CONSTANT, &[43])),
                    ],
                    &[],
                );
                shift_index_start(&mut graph, 1, fake);
                graph.checked_frames(&mut ok).unwrap();
                assert_eq!(
                    graph.checked_endpoint_kind(2, ok, ok).unwrap(),
                    Some(TAG_INT_CONSTANT)
                );
                for id in [0, 1] {
                    let mut original_trace = Vec::new();
                    for repeat in 0..2 {
                        let trace = std::cell::RefCell::new(Vec::new());
                        let fixed = || {
                            trace.borrow_mut().push('f');
                            ok()
                        };
                        let exact = || {
                            trace.borrow_mut().push('e');
                            ok()
                        };
                        if semantic {
                            assert!(graph.validate_traversal_node(id, fixed, exact).unwrap());
                        } else {
                            assert_eq!(
                                graph.checked_endpoint_kind(id, fixed, exact).unwrap(),
                                Some(TAG_INT_CONSTANT)
                            );
                        }
                        let trace = trace.into_inner();
                        assert_eq!(&trace[..2], ['f', 'f']);
                        assert!(trace.len() > 4, "recovery must retain exact checkpoints");
                        if repeat == 0 {
                            original_trace = trace;
                        } else {
                            assert_eq!(trace, original_trace);
                        }
                    }
                    // Every callback remains interruptible, including recovery
                    // and the final cold exit, without a cached success bypass.
                    for stop in 1..=original_trace.len() {
                        let trace = std::cell::RefCell::new(Vec::new());
                        let check = |kind| {
                            let mut t = trace.borrow_mut();
                            t.push(kind);
                            if t.len() == stop {
                                Err("stop")
                            } else {
                                ok()
                            }
                        };
                        let result = if semantic {
                            graph
                                .validate_traversal_node(id, || check('f'), || check('e'))
                                .map(|_| ())
                        } else {
                            graph
                                .checked_endpoint_kind(id, || check('f'), || check('e'))
                                .map(|_| ())
                        };
                        assert!(matches!(result, Err(NodeReadError::Control("stop"))));
                        assert_eq!(*trace.borrow(), original_trace[..stop]);
                    }
                    assert_eq!(graph.proven_node_domains(), 0);
                }
            }
        }
    }
}
