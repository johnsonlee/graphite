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
    graph.nodedata = Bytes::owned(data);
    graph.node_offsets = Bytes::owned(slots);
    graph.checked_frames = std::sync::OnceLock::new();
    graph.checked_node_domains = std::sync::atomic::AtomicU32::new(0);
    graph.checked_unique_layouts = std::sync::atomic::AtomicU32::new(0);
}
fn ok() -> Result<(), &'static str> {
    Ok(())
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
