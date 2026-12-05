//! Small correctness fixtures using the production interchange writer. Preserve
//! queried method strings and legacy ID/occurrence order without copying unrelated
//! receiver/argument dependencies or pretending a filtered index is a complete graph.
use graphite_storage::{Graph, NodeKind};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn call_sites(graph: &Graph, path: &Path, ids: &[u32]) {
    let method = |method: graphite_storage::node::MethodDesc| {
        json!({
            "declaringClass": graph.str(method.declaring_class), "name":graph.str(method.name),
            "parameterTypes":method.parameter_types.iter().map(|&id|graph.str(id)).collect::<Vec<_>>(),
            "returnType":graph.str(method.return_type)
        })
    };
    let records = ids.iter().map(|&id| {
        let NodeKind::CallSite { caller, callee, line, .. } = graph.node(id).unwrap().kind else { panic!("CallSite fixture required") };
        (id, json!({"kind":"CallSite", "caller":method(caller), "callee":method(callee), "line":line, "receiver":null, "arguments":[]}))
    }).collect::<Vec<_>>();
    write(path, &records);
}

pub(super) fn write(path: &Path, records: &[(u32, Value)]) {
    let stage = path.with_extension("consistent-fixture");
    let nodes = records
        .iter()
        .enumerate()
        .map(|(id, (_, value))| {
            let mut value = value.clone();
            value["id"] = json!(id);
            value
        })
        .collect::<Vec<_>>();
    let input = json!({"version":1,"methods":[],"nodes":nodes,"edges":[]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &stage).unwrap();
    let graph = Graph::load(&stage).unwrap();
    let positions = (0..records.len())
        .map(|id| graph.node_offset(id as u32).unwrap())
        .collect::<Vec<_>>();
    drop(graph);
    let mut data = std::fs::read(stage.join("graph.nodedata")).unwrap();
    let capacity = records.iter().map(|r| r.0 as usize + 1).max().unwrap_or(0);
    let mut offsets = (graphite_storage::io::MAGIC_NODEOFFSETS | 3)
        .to_be_bytes()
        .to_vec();
    offsets.extend((capacity as i32).to_be_bytes());
    offsets.resize(8 + capacity * 8, 0);
    let mut index = std::fs::read(stage.join("graph.nodeindex")).unwrap();
    for (ordinal, ((id, _), &position)) in records.iter().zip(&positions).enumerate() {
        data[position..position + 4].copy_from_slice(&id.to_be_bytes());
        index[8 + ordinal * 13..12 + ordinal * 13].copy_from_slice(&id.to_be_bytes());
        offsets[8 + *id as usize * 8..16 + *id as usize * 8]
            .copy_from_slice(&(position as u64 + 1).to_be_bytes());
    }
    let mut types = std::fs::read(stage.join("graph.typeindex")).unwrap();
    let count = i32::from_be_bytes(types[4..8].try_into().unwrap()) as usize;
    for entry in 0..count {
        let at = 8 + entry * 13;
        let count = i32::from_be_bytes(types[at + 1..at + 5].try_into().unwrap()) as usize;
        let start = i64::from_be_bytes(types[at + 5..at + 13].try_into().unwrap()) as usize;
        for at in (start..start + count * 4).step_by(4) {
            let old = u32::from_be_bytes(types[at..at + 4].try_into().unwrap()) as usize;
            types[at..at + 4].copy_from_slice(&records[old].0.to_be_bytes());
        }
    }
    for (name, bytes) in [
        ("graph.nodedata", data),
        ("graph.nodeoffsets", offsets),
        ("graph.nodeindex", index),
        ("graph.typeindex", types),
    ] {
        std::fs::write(stage.join(name), bytes).unwrap();
    }
    graphite_storage::manifest::GraphManifest::write_dir(&stage).unwrap();
    // Install exactly the generated fixture inventory. In particular, never carry
    // original-graph CSR, ordinal, declaration, backward-edge or identity sidecars
    // into a fixture whose records/IDs/dictionary have changed. The importer emits
    // no persisted CallSite accelerator: Graph::load rebuilds it using remapped IDs.
    std::fs::remove_dir_all(path).unwrap();
    std::fs::rename(stage, path).unwrap();
}

#[test]
fn remapped_fixture_discards_stale_sidecars_and_rebuilds_a_certifiable_accelerator() {
    let path = std::env::temp_dir().join(format!(
        "graphite-fixture-inventory-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    for name in [
        "graph.callsite-string-index",
        "graph.callsite-string-content.identity",
        "graph.callsite-ordinals",
        "backward.graph",
        "graph.declared-keys",
    ] {
        std::fs::write(path.join(name), b"stale original sidecar").unwrap();
    }
    let method = json!({"declaringClass":"C","name":"m","parameterTypes":[],"returnType":"void"});
    let node = json!({"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]});
    write(&path, &[(17, node.clone()), (29, node)]);
    for name in [
        "graph.callsite-string-index",
        "graph.callsite-string-content.identity",
        "graph.callsite-ordinals",
        "backward.graph",
        "graph.declared-keys",
    ] {
        assert!(!path.join(name).exists(), "{name}");
    }
    let graph = Graph::load(&path).unwrap();
    assert_eq!(
        graph.ids_by_tag(graphite_storage::node::TAG_CALL_SITE_NODE),
        &[17, 29]
    );
    graph
        .validate_node_records(None, || Ok::<_, ()>(()))
        .unwrap();
    assert!(graph.type_index_layout_is_current_unique(None));
    assert_eq!(graph.call_site_index().unwrap().call_site_count(), 2);
    for field in 0..4 {
        assert!(graph
            .validated_ordered_call_site(field, || Ok::<_, ()>(()))
            .unwrap()
            .is_some());
    }
    for id in [17, 29] {
        let node = graph.node(id).unwrap();
        assert_eq!(node.id, id);
        assert_eq!(
            graph.str(graph.call_site_scalar_strings(id).unwrap().caller_name),
            "m"
        );
    }
    drop(graph);
    std::fs::remove_dir_all(path).unwrap();
}
