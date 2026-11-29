//! Baseline responses captured from a65c8cb6 via /api/graphs/legacy/node/{id}
//! and /node/0/outgoing. All 17 kinds and five edge families share one fixture.
use graphite_explore::helpers::{edge_to_map, node_to_map};
use graphite_storage::Graph;
use serde_json::Value;
use std::collections::BTreeMap;
const FILES: &str =
    include_str!("../../../frontend/jvm/explore/src/test/resources/legacy-explore-graph.json");
const EXPECTED: &str =
    include_str!("../../../frontend/jvm/explore/src/test/resources/legacy-explore-native.json");
#[test]
fn public_node_and_edge_projections_match_original_http_responses() {
    let dir = std::env::temp_dir().join(format!("legacy-explore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    for (name, hex) in serde_json::from_str::<BTreeMap<String, String>>(FILES).unwrap() {
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        std::fs::write(dir.join(name), bytes).unwrap();
    }
    let graph = Graph::load(&dir).unwrap();
    let expected: Value = serde_json::from_str(EXPECTED).unwrap();
    for (id, oracle) in expected["nodes"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            &node_to_map(&graph, &graph.node(id as u32).unwrap()),
            oracle,
            "node {id}"
        );
    }
    let edges: Vec<_> = graph.outgoing(0).map(|e| edge_to_map(&e)).collect();
    assert_eq!(Value::Array(edges), expected["edges"]);
    drop(graph);
    std::fs::remove_dir_all(dir).unwrap();
}
