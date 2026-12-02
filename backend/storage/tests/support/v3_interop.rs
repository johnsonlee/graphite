//! The same versioned fixtures run through the two independent native and JVM storage implementations.
use graphite_schema::{qualification::Item, FactRecord};
use graphite_storage::facts::{DatasetSpec, FactInventory, FactStore, FactWriter};
use graphite_storage::{interchange::import_json, GraphSource};
use serde_json::{json, Value};
use std::path::Path;

pub fn check(dir: &Path, write: bool) {
    if write {
        import_json(
            br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":17}],"edges":[]}"#
                .as_slice(),
            dir,
        )
        .unwrap();
    }
    let source = GraphSource::open(dir).unwrap();
    let binding = FactStore::base_binding(&source).unwrap();
    let id = json!({"namespace":"test","name":"occurrence","version":"1"});
    let projection: Value = serde_json::from_str(include_str!(
        "../../../schema/tests/fixtures/projection_v1.json"
    ))
    .unwrap();
    let spec: DatasetSpec = serde_json::from_value(json!({
        "scope":"S","base_binding":binding,"families":[{"count":5,"definition":{"id":id,"meaning":"an occurrence",
        "roles":{"text":{"required":true,"value_type":{"kind":"string"}}},"identity":[],"dependencies":[]}}],
        "projections":[projection["future"]],"projection_applicability":[{"projection":projection["future"]["id"],
        "scope":"S","bindings":{"acme-request":{"status":"unknown","reason":"adapter did not classify this binding"}}}],"runs":[],"coverage":[],
        "qualification":{"version":1,"counts":{"runs":2,"bases":4,"batches":1,"batch_members":1,
        "assignments":7,"domains":4,"claims":2}}
    })).unwrap();
    let mut items: Vec<Item> =
        include_str!("../../../schema/tests/fixtures/qualification_v1.jsonl")
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
    items.push(
        serde_json::from_value(
            json!({"kind":"domain","id":"node","parent":"all","key":{"kind":"node",
        "reference":{"scope":binding,"id":0}}}),
        )
        .unwrap(),
    );
    let rows: Vec<FactRecord> = ["direct", "empty", "batched", "derived", "cycle"]
        .into_iter()
        .map(|name| {
            serde_json::from_value(json!({"reference":{"scope":"S","definition":id,"id":name},
            "roles":{"text":{"kind":"string","value":name}}}))
            .unwrap()
        })
        .collect();
    if write {
        FactWriter::write_qualified_controlled(
            dir,
            spec.clone(),
            rows.iter().cloned().map(Ok),
            items.iter().cloned().map(Ok),
            &[],
            &(),
        )
        .unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(dir).unwrap();
    }
    let reopened = FactStore::open(&GraphSource::open(dir).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(reopened.spec(), &spec);
    reopened.validate_all().unwrap();
    graphite_storage::facts::qualification::validate_qualifications(&[&reopened], &()).unwrap();
    let mut actual = Vec::new();
    reopened
        .scan_qualification_controlled(&(), &mut |item| {
            actual.push(item.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(actual, items);
}
