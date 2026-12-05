#[path = "support/qualified_interop.rs"]
mod qualified_interop;

use graphite_schema::{DefinitionId, FactRecord, TreeToken, Value};
use graphite_storage::facts::{
    federate, DatasetSpec, FactFederation, FactInventory, FactStore, FactWriter,
};
use graphite_storage::GraphSource;
use serde_json::json;
use std::path::Path;

fn produce(base: &Path, indexed: bool) {
    graphite_storage::interchange::import_json(
        &br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":17}],"edges":[]}"#[..], base,
    ).unwrap();
    if !indexed {
        std::fs::remove_file(base.join("graph.nodeoffsets")).unwrap();
        assert!(matches!(
            graphite_storage::Graph::load(base),
            Err(graphite_storage::graph::GraphError::Integrity(message))
                if message.contains("graph.nodeoffsets") && message.contains("missing")
        ));
        // This export deliberately exercises the historical offsetless reader.
        std::fs::remove_file(base.join("graph.manifest")).unwrap();
    }
    let binding = FactStore::base_binding(&GraphSource::open(base).unwrap()).unwrap();
    let family = json!({"namespace":"interop.test","name":"external","version":"1"});
    let empty = json!({"namespace":"interop.test","name":"empty","version":"1"});
    let spec: DatasetSpec = serde_json::from_value(json!({
        "scope":"interchange-output","base_binding":binding,
        "families":[{"definition":{"id":family,"meaning":"External observation","roles":{"data":{"required":true,
            "value_type":{"kind":"list_tree","variants":{"node":{"kind":"node_ref"}}}}},"identity":[],"dependencies":[]},"count":1},
            {"definition":{"id":empty,"meaning":"Explicit empty family","roles":{},"identity":[],"dependencies":[]},"count":0}],
        "runs":[{"producer":"interop","inputs":[]}],"coverage":[{"scope":"interchange-output","definition":empty,"domain":"input",
            "conditions":{},"coverage":{"kind":"complete"}}]
    })).unwrap();
    let row: FactRecord = serde_json::from_value(json!({"reference":{"scope":"interchange-output","definition":family,"id":"r"},
        "roles":{"data":{"kind":"list_tree","value":[{"op":"begin_list"},{"op":"leaf","variant":"node","value":{
        "kind":"node_ref","value":{"scope":binding,"id":0}}},{"op":"end_list"}]}}})).unwrap();
    FactWriter::write(base, spec, [Ok(row)]).unwrap();
    if indexed {
        graphite_storage::manifest::GraphManifest::write_dir(base).unwrap();
    }
}

fn verify(dir: &Path) {
    let source = GraphSource::open(dir).unwrap();
    let store = FactStore::open(&source).unwrap().unwrap();
    store.validate_all().unwrap();
    assert_eq!(store.spec().scope, "interchange-output");
    assert_eq!(store.spec().families.len(), 2);
    assert_eq!(store.spec().families[1].count, 0);
    assert_eq!(store.spec().runs[0].producer.as_deref(), Some("interop"));
    assert!(matches!(
        store.spec().coverage[0].coverage,
        graphite_schema::Coverage::Complete
    ));
    let def = DefinitionId {
        namespace: "interop.test".into(),
        name: "external".into(),
        version: "1".into(),
    };
    assert_eq!(
        store
            .scan(&def, &mut |record| {
                let Value::ListTree(tokens) = &record.roles["data"] else {
                    panic!("expected list tree")
                };
                let [TreeToken::BeginList, TreeToken::Leaf {
                    variant,
                    value: Value::NodeRef(node),
                }, TreeToken::EndList] = &tokens[..]
                else {
                    panic!("mismatched nested reference");
                };
                assert_eq!(variant, "node");
                assert_eq!(node.scope, store.spec().base_binding);
                assert_eq!(node.id, 0);
                Ok(())
            })
            .unwrap(),
        1
    );
}

fn derived_payload(source: &FactStore, binding: &str) -> (DatasetSpec, FactRecord) {
    let target = &source.spec().families[0].definition;
    let id = json!({"namespace":"interop.test","name":"derived","version":"1"});
    let spec = serde_json::from_value(json!({
        "scope":"derived-output","base_binding":binding,"dependencies":[source.snapshot()],
        "runs":[],"coverage":[],"families":[{"definition":target,"count":0},{"count":1,"definition":{
        "id":id,"meaning":"External reference pair","identity":[],"dependencies":[target.id],"roles":{
            "premise":{"value_type":{"kind":"record_ref","definition":target.id},"required":true},
            "origin":{"value_type":{"kind":"node_ref"},"required":true}}}}]
    })).unwrap();
    let row = serde_json::from_value(json!({"reference":{"scope":"derived-output","definition":id,"id":"d"},
        "roles":{"premise":{"kind":"record_ref","value":{"scope":source.spec().scope,"definition":target.id,"id":"r"}},
        "origin":{"kind":"node_ref","value":{"scope":source.spec().base_binding,"id":0}}}})).unwrap();
    (spec, row)
}

fn derived(dir: &Path, write: bool) {
    let target = dir.with_extension("derived");
    let source = FactStore::open(&GraphSource::open(dir).unwrap())
        .unwrap()
        .unwrap();
    if write {
        graphite_storage::interchange::import_json(
            &br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":7}],"edges":[]}"#[..], &target,
        ).unwrap();
        let binding = FactStore::base_binding(&GraphSource::open(&target).unwrap()).unwrap();
        let (spec, row) = derived_payload(&source, &binding);
        FactWriter::write_with_dependencies(&target, spec, [Ok(row)], &[&source]).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&target).unwrap();
    }
    let store = FactStore::open(&GraphSource::open(&target).unwrap())
        .unwrap()
        .unwrap();
    let (spec, expected) = derived_payload(&source, &store.spec().base_binding);
    assert_eq!(store.spec(), &spec);
    assert!(store.validate_all().is_err());
    let federation = federate(&[&store, &source], &()).unwrap();
    let mut rows = Vec::new();
    federation
        .scan(
            &spec.scope,
            &expected.reference.definition,
            &(),
            &mut |row| {
                rows.push(row.clone());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(rows, vec![expected]);
}

#[test]
fn native_and_jvm_fact_writers_share_the_same_saved_graph() {
    let scratch = tempfile::tempdir().unwrap();
    let destination = std::env::var_os("GRAPHITE_RUST_FACT_FIXTURE_OUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| scratch.path().join("native"));
    for (path, indexed) in [
        (&destination, true),
        (&destination.with_extension("unindexed"), false),
    ] {
        assert!(!path.exists());
        produce(path, indexed);
        verify(path);
    }
    derived(&destination, true);
    qualified_interop::check(&destination.with_extension("v4"), true);
    if let Some(source) = std::env::var_os("GRAPHITE_JVM_FACT_FIXTURE") {
        qualified_interop::check(&Path::new(&source).with_extension("v3"), false);
        verify(Path::new(&source));
        derived(Path::new(&source), false);
        verify(&Path::new(&source).with_extension("unindexed"));
    }
}
