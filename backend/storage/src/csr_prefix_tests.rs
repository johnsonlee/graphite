use super::*;
use crate::bvgraph::prefix_tests::mixed_fixture;

#[test]
fn csr_edge_count_includes_the_last_representable_offset() {
    let max = u64::from(u32::MAX);
    assert_eq!(csr_offset(max).unwrap(), u32::MAX);
    assert!(matches!(csr_offset(max + 1), Err(GraphError::TooManyEdges(n)) if n == max + 1));
}

#[test]
fn ascending_csr_preserves_complete_order_offsets_duplicates_holes_and_labels() {
    let (bv, expected) = mixed_fixture();
    let labels: Vec<u8> = (1..=44).collect();
    let actual = build_forward_csr(&bv, &labels).unwrap();
    assert_eq!(
        actual.offsets,
        vec![0, 6, 12, 17, 19, 23, 29, 35, 41, 41, 42, 44, 44, 44, 44, 44, 44]
    );
    assert_eq!(actual.targets, expected.concat());
    assert_eq!(actual.labels, labels);
    let mut start = 0;
    for (node, row) in expected.iter().enumerate() {
        assert_eq!(
            actual.neighbors(node),
            (row.as_slice(), &labels[start..start + row.len()])
        );
        assert_eq!(actual.degree(node), row.len());
        assert_eq!(bv.successors(node), *row);
        start += row.len();
    }
    let reverse = build_backward_csr(&actual);
    assert_eq!(reverse.neighbors(3), (&[9, 10, 10][..], &[42, 43, 44][..]));
    assert_eq!(reverse.neighbors(14), (&[5][..], &[29][..]));
    assert_eq!(reverse.neighbors(15), (&[][..], &[][..]));
}

#[test]
fn short_and_excess_labels_are_refused_instead_of_padded_or_truncated() {
    let (first, _) = mixed_fixture();
    let short = build_forward_csr(&first, &[7, 8]).err().unwrap();
    assert_eq!(
        short.to_string(),
        "corrupt graph: graph.labels holds 2 labels for 44 arcs"
    );
    let (second, _) = mixed_fixture();
    let long = build_forward_csr(&second, &[9; 50]).err().unwrap();
    assert_eq!(
        long.to_string(),
        "corrupt graph: graph.labels holds 50 labels for 44 arcs"
    );
    let empty = build_forward_csr(&first, &[]).err().unwrap();
    assert_eq!(
        empty.to_string(),
        "corrupt graph: graph.labels holds 0 labels for 44 arcs"
    );
    let (exact, expected) = mixed_fixture();
    let labels: Vec<u8> = (1..=44).collect();
    let csr = build_forward_csr(&exact, &labels).unwrap();
    assert_eq!(csr.targets, expected.concat());
    assert_eq!(csr.labels, labels);
    assert_inverse(&csr, &build_backward_csr(&csr));
}

#[test]
fn an_arc_past_the_last_node_is_a_corrupt_graph_not_a_transpose_panic() {
    // Rows of nodes 0..=3: [2], [], [0, 4], [0, 16, 99]; node 4 has none.
    let offsets = [0u32, 1, 1, 3, 6, 6];
    assert!(check_arc_targets(&offsets, &[2, 0, 4, 0, 4, 15], 16).is_ok());
    assert!(check_arc_targets(&[0], &[], 0).is_ok());
    let error = check_arc_targets(&offsets, &[2, 0, 4, 0, 16, 99], 16)
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "corrupt graph: forward.graph gives node 3 an arc to node 16, past the graph's 16 nodes"
    );
    // The first row and the last arc are found too, and a node without arcs is not blamed.
    let first = check_arc_targets(&offsets, &[16, 0, 4, 0, 4, 15], 16)
        .err()
        .unwrap();
    assert!(first.to_string().contains("gives node 0 an arc to node 16"));
    let last = check_arc_targets(&[0, 0, 0, 2], &[1, 3], 3).err().unwrap();
    assert!(last.to_string().contains("gives node 2 an arc to node 3"));
}

fn assert_fixture_csr(path: &Path) -> Graph {
    let source = GraphSource::open(path).unwrap();
    let bv = BvGraph::load(&source, "forward").unwrap();
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    for node in 0..bv.num_nodes() {
        targets.extend(bv.successors(node)); // Unchanged recursive random-access path.
        offsets.push(targets.len() as u32);
    }
    let labels = source.require("graph.labels").unwrap();
    assert_eq!(targets.len() as u64, bv.num_arcs());
    assert_eq!(labels.len(), targets.len());
    let graph = Graph::load(path).unwrap();
    assert_eq!(graph.forward.offsets, offsets);
    assert_eq!(graph.forward.targets, targets);
    assert_eq!(graph.forward.labels, &labels[..]);
    graph
}

#[test]
fn both_java_wire_versions_and_packed_sources_preserve_every_csr_edge_and_label() {
    let paths = [
        std::env::var_os("GRAPHITE_TYPES_V1_FIXTURE"),
        std::env::var_os("GRAPHITE_TYPES_V2_FIXTURE")
            .or_else(|| std::env::var_os("GRAPHITE_TYPES_FIXTURE")),
    ];
    if paths.iter().any(Option::is_none) {
        assert!(std::env::var_os("GRAPHITE_REQUIRE_DUAL_TYPES_FIXTURES").is_none());
        return;
    }
    let root =
        std::env::temp_dir().join(format!("graphite-prefix-fixtures-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for (version, path) in paths.into_iter().enumerate() {
        let path = PathBuf::from(path.unwrap());
        let expected = assert_fixture_csr(&path);
        let packed = root.join(format!("v{version}.graphite"));
        crate::container::pack(&path, &packed).unwrap();
        let actual = assert_fixture_csr(&packed);
        assert_eq!(expected.forward.offsets, actual.forward.offsets);
        assert_eq!(expected.forward.targets, actual.forward.targets);
        assert_eq!(expected.forward.labels, actual.forward.labels);
        assert_eq!(expected.backward.offsets, actual.backward.offsets);
        assert_eq!(expected.backward.targets, actual.backward.targets);
        assert_eq!(expected.backward.labels, actual.backward.labels);
        assert_eq!(expected.declared_types(), actual.declared_types());
        assert_eq!(expected.node_capacity(), actual.node_capacity());
        for id in 0..expected.node_capacity() as u32 {
            assert_eq!(
                expected.node(id).map(|n| n.kind),
                actual.node(id).map(|n| n.kind)
            );
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// A stable sort by destination transposes the edge list without sharing the
/// degree counting, prefix sums or cursors used by the production constructor.
fn assert_inverse(fwd: &Csr, reverse: &Csr) {
    let mut edges = Vec::new();
    for (from, bounds) in fwd.offsets.windows(2).enumerate() {
        for k in bounds[0] as usize..bounds[1] as usize {
            edges.push((fwd.targets[k] as usize, from as u32, fwd.labels[k]));
        }
    }
    edges.sort_by_key(|&(to, _, _)| to);
    assert_eq!(reverse.offsets.len(), fwd.offsets.len());
    assert_eq!(reverse.offsets[0], 0);
    assert_eq!(reverse.targets.len(), edges.len());
    assert_eq!(reverse.labels.len(), edges.len());
    let mut k = 0;
    for (to, &end) in reverse.offsets.iter().skip(1).enumerate() {
        while edges.get(k).is_some_and(|edge| edge.0 == to) {
            assert_eq!(
                (reverse.targets[k], reverse.labels[k]),
                (edges[k].1, edges[k].2)
            );
            k += 1;
        }
        assert_eq!(end as usize, k, "end offset for destination {to}");
    }
    assert_eq!(k, edges.len());
}

#[test]
fn reverse_csr_keeps_sparse_offsets_duplicates_self_edges_and_label_order() {
    let mut offsets = vec![0];
    let mut targets = Vec::new();
    let mut labels = Vec::new();
    for from in 0..32 {
        let row: &[(u32, u8)] = match from {
            8 => &[(2, 90), (8, 17), (17, 3), (17, 201)],
            10 => &[(2, 32), (24, 255)],
            19 => &[(17, 70)],
            _ => &[],
        };
        for &(to, label) in row {
            targets.push(to);
            labels.push(label);
        }
        offsets.push(targets.len() as u32);
    }
    let fwd = Csr {
        offsets,
        targets,
        labels,
    };
    let reverse = build_backward_csr(&fwd);
    assert_inverse(&fwd, &reverse);
    assert_eq!(reverse.neighbors(17), (&[8, 8, 19][..], &[3, 201, 70][..]));
    assert_eq!(reverse.neighbors(8), (&[8][..], &[17][..]));
}

#[test]
fn reverse_csr_handles_empty_graphs_and_edges_at_both_capacity_bounds() {
    for n in [0, 1, 19] {
        let empty = Csr {
            offsets: vec![0; n + 1],
            targets: vec![],
            labels: vec![],
        };
        assert_inverse(&empty, &build_backward_csr(&empty));
    }
    let fwd = Csr {
        offsets: vec![0, 1, 1, 2],
        targets: vec![2, 0],
        labels: vec![7, 9],
    };
    assert_inverse(&fwd, &build_backward_csr(&fwd));
}

#[test]
fn reverse_csr_does_not_hide_invalid_targets_or_missing_labels() {
    for (to, labels) in [(1, vec![7]), (0, vec![])] {
        let invalid = Csr {
            offsets: vec![0, 1],
            targets: vec![to],
            labels,
        };
        assert!(std::panic::catch_unwind(|| build_backward_csr(&invalid)).is_err());
    }
}

#[test]
fn persisted_reverse_csr_matches_stable_forward_edge_inversion() {
    let Some(path) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
        return;
    };
    let graph = Graph::load(Path::new(&path)).unwrap();
    assert_inverse(&graph.forward, &graph.backward);
}

/// An offset past the node data names no record: the node reads as absent instead of a
/// slice past the end of the map. Same-size damage like this passes the manifest's size
/// check, so the reader must not trust the offset either.
#[test]
fn a_node_offset_past_the_node_data_names_no_record() {
    let dir = std::env::temp_dir().join(format!("graphite-offset-bound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let graph = serde_json::json!({"version": 1, "methods": [], "edges": [], "nodes": [
        {"id": 0, "kind": "StringConstant", "value": "a"},
        {"id": 1, "kind": "StringConstant", "value": "b"}
    ]});
    crate::interchange::import_json(graph.to_string().as_bytes(), &dir).unwrap();
    let path = dir.join("graph.nodeoffsets");
    let original = std::fs::read(&path).unwrap();
    let stored = i64::from_be_bytes(original[16..24].try_into().unwrap());
    let data = std::fs::metadata(dir.join("graph.nodedata")).unwrap().len() as i64;
    assert!(
        stored > 1 && stored <= data,
        "node 1 is the second record: {stored} of {data}"
    );
    // The bound is one unsigned comparison of the offset less one (Attempt329): every value that
    // names no record, on either side of zero and of the data's end, must fall outside it.
    for damaged in [0, -1, -stored, i64::MIN, data + 1, i64::MAX / 2, i64::MAX] {
        let mut bytes = original.clone();
        bytes[16..24].copy_from_slice(&damaged.to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        let graph = Graph::load(&dir).unwrap();
        assert!(graph.node(0).is_some());
        assert_eq!(graph.node_offset(1), None, "stored offset {damaged}");
        assert!(
            graph.node(1).is_none(),
            "stored offset {damaged} names no record"
        );
        assert!(!graph.has_node(1));
        assert_eq!(graph.node_tag(1), None);
    }
    // The offsets that do name a position: the node's own, and the last byte of the data.
    for (kept, position) in [(stored, stored - 1), (data, data - 1), (1, 0)] {
        let mut bytes = original.clone();
        bytes[16..24].copy_from_slice(&kept.to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        let graph = Graph::load(&dir).unwrap();
        assert_eq!(
            graph.node_offset(1),
            Some(position as usize),
            "stored offset {kept}"
        );
    }
    std::fs::write(&path, &original).unwrap();
    assert!(Graph::load(&dir).unwrap().node(1).is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn parallel_records_follow_original_arc_indices_across_empty_rows_and_transpose() {
    let mut csr = Csr {
        offsets: vec![0, 2, 2, 3, 3],
        targets: vec![1, 3, 3],
        labels: vec![8, 0, 11],
    };
    let mut comparisons = ExtraComparisons::new();
    let extra = [
        0, 0, 0, 3, 0, 0, 0, 0, 0, 255, 0, 0, 0, 2, 11, 1, 0, 0, 0, 1, 0, 0, 0, 2, 11, 255,
    ];
    for n in 0..extra.len() {
        assert!(expand_parallel(&mut csr, &extra[..n], &mut ExtraComparisons::new()).is_err());
    }
    expand_parallel(&mut csr, &extra, &mut comparisons).unwrap();
    assert_eq!(csr.offsets, [0, 3, 3, 6, 6]);
    assert_eq!(csr.targets, [1, 1, 3, 3, 3, 3]);
    assert_eq!(csr.labels, [8, 0, 0, 11, 11, 11]);
    let back = build_backward_csr(&csr);
    assert_eq!(back.targets, [0, 0, 0, 2, 2, 2]);
    let (targets, _) = back.neighbors(3);
    assert_eq!(parallel_index(targets, 2), 1);
    assert_eq!(parallel_index(targets, 3), 2);
    assert_eq!(comparisons.len(), 1);
    let c = comparisons[&(2, 3, 1)];
    assert_eq!((c.op.name(), c.comparand), ("NE", 1));
}
