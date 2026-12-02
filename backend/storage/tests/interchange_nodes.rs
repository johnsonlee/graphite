//! The 11 original JSON kind spellings. SHA-256 values were captured from the
//! production importer built from a65c8cb6704fd476c4dc9965e5d48116b48d0228,
//! using the raw fixture unchanged. They are independent of the catalogue.
use graphite_storage::interchange::import_json;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[test]
fn original_json_node_families_keep_v3_payload_bytes_under_v4_headers() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("graph");
    import_json(
        &include_bytes!("fixtures/interchange-v1-nodes.json")[..],
        &graph,
    )
    .unwrap();
    let expected: BTreeMap<_, _> = include_str!("fixtures/interchange-v1-nodes.sha256")
        .lines()
        .map(|s| {
            let (digest, name) = s.split_once("  ").unwrap();
            (name.to_owned(), digest.to_owned())
        })
        .collect();
    let source = graphite_storage::GraphSource::open(&graph).unwrap();
    assert!(graphite_storage::manifest::check_sizes(&source)
        .unwrap()
        .is_some());
    assert!(graphite_storage::manifest::verify(&source)
        .unwrap()
        .is_empty());
    let actual = std::fs::read_dir(graph)
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_name() != "graph.manifest")
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            let mut bytes = std::fs::read(entry.path()).unwrap();
            if [
                "graph.metadata",
                "graph.nodedata",
                "graph.nodeindex",
                "graph.nodeoffsets",
                "graph.typeindex",
            ]
            .contains(&name.as_str())
            {
                assert_eq!(bytes[3], 4, "{name}: current common header");
                // Compare the unchanged payload with the historical v3 hash oracle.
                // Only this in-memory comparison copy changes; saved bytes stay sealed v4.
                bytes[3] = 3;
            }
            let digest = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            (name, digest)
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(actual, expected);
}

#[test]
fn json_acceptance_and_diagnostics_match_the_original_reader() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("graph");
    let method = json!({"declaringClass":"C","name":"f","parameterTypes":[],"returnType":"V"});
    let variants="expected one of `IntConstant`, `StringConstant`, `DoubleConstant`, `BooleanConstant`, `NullConstant`, `ClassConstant`, `LocalVariable`, `Field`, `Parameter`, `Return`, `CallSite`";
    for (node, message) in [
        (json!({"kind":"LongConstant","value":1}), variants),
        (json!({"kind":"LocalVariableNode"}), variants),
        (
            json!({"kind":"CallSite","caller":method,"callee":method,"arguments":[],"ordinal":0}),
            "unknown field `ordinal`",
        ),
        (
            json!({"kind":"CallSite","caller":method,"callee":method,"arguments":[],"origin":0}),
            "unknown field `origin`",
        ),
        (
            json!({"kind":"CallSite","caller":method,"callee":method}),
            "missing field `arguments`",
        ),
        (
            json!({"kind":"Parameter","index":1,"paramType":"V","method":method}),
            "parameter index outside method signature",
        ),
        (
            json!({"kind":"Return","method":method,"actual_type":"V"}),
            "unknown field `actual_type`, expected `method` or `actualType`",
        ),
        (
            json!({"kind":"Field","declaringClass":"C","name":"x","fieldType":"V"}),
            "missing field `isStatic`",
        ),
        (
            json!({"kind":"ClassConstant","value":33}),
            "invalid type: integer `33`, expected a string",
        ),
    ] {
        let mut node = node;
        node["id"] = json!(0);
        let raw = json!({"version":1,"methods":[],"nodes":[node],"edges":[]}).to_string();
        let error = import_json(raw.as_bytes(), &graph).unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
        assert!(!graph.exists());
    }
    // The original serde internally tagged unit variant accepts extra members.
    let raw=br#"{"version":1,"methods":[],"edges":[],"nodes":[{"id":0,"kind":"NullConstant","other":0}]}"#;
    import_json(&raw[..], &graph).unwrap();
}
