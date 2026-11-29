use super::*;
use crate::{
    facts::{FactInventory, LegacyFactStore},
    GraphSource,
};
use graphite_schema::{NodeRef, Value};
use std::{fs, path::Path};

/// Bytes from it.unimi.dsi:webgraph:3.6.12, BVGraph.store(...,7,3,4,3,0,1).
/// Rows include 111 copied, 50 intervalized and 8 residual arcs. The independent
/// generating adjacency below is also the oracle for every decoded endpoint.
fn java_graph(dir: &Path) -> Vec<(u32, u32)> {
    let n = 18u32;
    let nodes = (0..n)
        .map(|id| serde_json::json!({"id":id,"kind":"NullConstant"}))
        .collect::<Vec<_>>();
    let doc = serde_json::json!({"version":1,"methods":[],"nodes":nodes,"edges":[]});
    crate::interchange::import_json(&serde_json::to_vec(&doc).unwrap()[..], dir).unwrap();
    let arcs = (0..n)
        .flat_map(|s| {
            (0..n)
                .filter(move |t| (2..=9).contains(t) || (s + t) % 7 == 0)
                .map(move |t| (s, t))
        })
        .collect::<Vec<_>>();
    assert_eq!(arcs.len(), 169);
    let hex="17452c4c2a99564554aaa2a915445d10cb629426ae2e85194c580c500c500c500c580c500c580c580c500c500c500c";
    let bytes = hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| u8::from_str_radix(std::str::from_utf8(s).unwrap(), 16).unwrap())
        .collect::<Vec<_>>();
    fs::write(dir.join("forward.graph"), bytes).unwrap();
    fs::write(dir.join("forward.properties"),"graphclass=it.unimi.dsi.webgraph.BVGraph\nversion=0\nnodes=18\narcs=169\nwindowsize=7\nmaxrefcount=3\nminintervallength=4\nzetak=3\ncompressionflags=\n").unwrap();
    fs::write(
        dir.join("graph.labels"),
        (0..arcs.len())
            .map(|i| [0, 25, 2, 3, 4][i % 5])
            .collect::<Vec<_>>(),
    )
    .unwrap();
    // Keep the old empty graph's offset cache; it cannot guide authoritative decoding.
    arcs
}
fn comparison(dir: &Path, entries: &[(u32, u32, i32, u32)]) {
    let mut bytes = (MAGIC_COMPARISONS | 3).to_be_bytes().to_vec();
    bytes.extend((entries.len() as u32).to_be_bytes());
    for (s, t, op, x) in entries {
        bytes.extend(s.to_be_bytes());
        bytes.extend(t.to_be_bytes());
        bytes.extend(op.to_be_bytes());
        bytes.extend(x.to_be_bytes());
    }
    fs::write(dir.join("graph.comparisons"), bytes).unwrap();
}
#[test]
fn java_reference_blocks_intervals_residuals_and_comparisons_project_all_five_families() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    let arcs = java_graph(&dir);
    let (a, b) = arcs[3];
    let (c, d) = arcs[8];
    comparison(&dir, &[(c, d, 0, 17), (a, b, 1, 0)]);
    let store = LegacyFactStore::open(&GraphSource::Dir(dir)).unwrap();
    let spec = store.spec();
    let node = |id| {
        Value::NodeRef(NodeRef {
            scope: spec.base_binding.clone(),
            id,
        })
    };
    for (family, def) in edge_projection::definitions().iter().enumerate() {
        let mut seen = Vec::new();
        let count = store
            .scan(&def.id, &mut |row| {
                let pos = row.reference.id.parse::<usize>().unwrap();
                let (s, t) = arcs[pos];
                assert_eq!(row.roles["source"], node(s));
                assert_eq!(row.roles["target"], node(t));
                assert_eq!(row.reference.scope, spec.scope);
                if family == 1 {
                    assert_eq!(row.roles["virtual"], Value::Bool(true));
                    assert_eq!(row.roles["dynamic"], Value::Bool(true));
                }
                if pos == 3 || pos == 8 {
                    let Value::Record(fields) = &row.roles["comparison"] else {
                        panic!("missing comparison")
                    };
                    assert_eq!(
                        fields["operator"],
                        Value::String(if pos == 3 { "NE" } else { "EQ" }.into())
                    );
                    assert_eq!(fields["comparand"], node(if pos == 3 { 0 } else { 17 }));
                } else {
                    assert!(!row.roles.contains_key("comparison"));
                }
                seen.push(pos);
                Ok(())
            })
            .unwrap();
        assert_eq!(seen, (family..arcs.len()).step_by(5).collect::<Vec<_>>());
        assert_eq!(count, seen.len() as u64);
        assert_eq!(spec.families[crate::node::TAG_COUNT + family].count, count);
    }
    store.validate_all().unwrap();
}

#[test]
fn strict_scan_rejects_corrupt_adjacency_labels_comparisons_and_unsupported_properties() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    let arcs = java_graph(&dir);
    let open = || LegacyFactStore::open(&GraphSource::Dir(dir.clone()));
    let scan = || open()?.scan(&edge_projection::definitions()[3].id, &mut |_| Ok(()));
    let (a, b) = arcs[3];
    for bad in [
        vec![(a, b, -1, 0)],
        vec![(a, b, 0, 18)],
        vec![(a, b, 0, 0), (a, b, 0, 0)],
        vec![(17, 17, 0, 0)],
    ] {
        comparison(&dir, &bad);
        assert!(scan().is_err());
    }
    comparison(&dir, &[]);
    let graph = dir.join("forward.graph");
    let raw = fs::read(&graph).unwrap();
    let mut suffix = raw.clone();
    suffix.push(0);
    for bad in [&raw[..raw.len() - 1], &[0; 24][..], &suffix, &[255; 40][..]] {
        fs::write(&graph, bad).unwrap();
        assert!(scan().is_err());
    }
    fs::write(&graph, raw).unwrap();
    let labels = dir.join("graph.labels");
    let raw = fs::read(&labels).unwrap();
    fs::write(&labels, &raw[..raw.len() - 1]).unwrap();
    assert!(open().is_err());
    let mut changed = raw.clone();
    changed[6] = 0xff;
    fs::write(&labels, changed).unwrap();
    assert!(open().is_err());
    fs::write(&labels, raw).unwrap();
    let props = dir.join("forward.properties");
    let raw = fs::read_to_string(&props).unwrap();
    for bad in [
        raw.replace("arcs=169", "arcs=x"),
        raw.replace("compressionflags=", "compressionflags=FUTURE_GAMMA"),
        raw.replace("version=0", "version=5"),
    ] {
        fs::write(&props, bad).unwrap();
        assert!(open().is_err());
    }
}

#[test]
fn copied_and_residual_duplicate_endpoints_keep_separate_arc_occurrences() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("g");
    super::super::tests::base(&dir);
    fs::write(dir.join("forward.properties"),"graphclass=it.unimi.dsi.webgraph.BVGraph\nversion=0\nnodes=2\narcs=3\nwindowsize=1\nminintervallength=0\ncompressionflags=RESIDUALS_GAMMA\n").unwrap();
    // Row 0: gamma(1), unary(0), gamma(2) -> [1].
    // Row 1: gamma(2), unary(1), gamma(0) copies [1], gamma(0) adds residual 1.
    // Bits 010 1 011 011 01 1 1, zero alignment.
    fs::write(dir.join("forward.graph"), [0b01010110, 0b11011100]).unwrap();
    fs::write(dir.join("graph.labels"), [0, 0, 3]).unwrap();
    comparison(&dir, &[(1, 1, 3, 0)]);
    let open = || LegacyFactStore::open(&GraphSource::Dir(dir.clone())).unwrap();
    let store = open();
    let mut positions = Vec::new();
    for (index, expected) in [(0, 2), (3, 1)] {
        assert_eq!(
            store
                .scan(&edge_projection::definitions()[index].id, &mut |r| {
                    positions.push(r.reference.id.clone());
                    Ok(())
                })
                .unwrap(),
            expected
        );
    }
    assert_eq!(positions, ["0", "1", "2"]);
    fs::write(dir.join("graph.labels"), [0, 3, 3]).unwrap();
    assert!(open().validate_all().is_err());
}
