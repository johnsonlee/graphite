//! A framework producer references stored call sites in three independently sealed fact snapshots.
use crate::{
    facts_system_tests::{mcp, request},
    guard::CypherGuard,
    registry::{GraphRegistry, LoadMode},
    routes::{router, AppState},
};
use axum::http::StatusCode;
use graphite_storage::{
    facts::{DatasetSpec, FactStore, FactWriter, CATALOG_NAME, SEAL_NAME},
    GraphSource,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, sync::Arc};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn definition() -> Value {
    json!({"namespace":"acme.http","name":"Request","version":"1"})
}
impl Fixture {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("graphite-node-follow-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn save(&self, name: &str, line: i32) -> String {
        let dir = self.0.join(name);
        let method = json!({"declaringClass":"app.Client","name":"post","returnType":"void","parameterTypes":[]});
        let base = json!({"version":1,"methods":[method],"edges":[],"nodes":[{"id":0,"kind":"CallSite","caller":method,"callee":method,"line":line,"receiver":null,"arguments":[]}]});
        graphite_storage::interchange::import_json(&serde_json::to_vec(&base).unwrap()[..], &dir)
            .unwrap();
        let binding = FactStore::base_binding(&GraphSource::open(&dir).unwrap()).unwrap();
        let sites = json!({"kind":"list","ordered":true,"allow_duplicates":true,"element":{"kind":"node_ref"}});
        let spec: DatasetSpec = serde_json::from_value(json!({"scope":name,"base_binding":binding,"families":[{"count":1,"definition":{
            "id":definition(),"meaning":"A static HTTP request and the originating call sites observed for each binding.",
            "identity":[],"dependencies":[],"roles":{"sites":{"required":true,"value_type":{"kind":"list","ordered":true,"allow_duplicates":true,"element":sites}}}
        }}],"runs":[],"coverage":[]})).unwrap();
        let target = json!({"kind":"node_ref","value":{"scope":binding,"id":0}});
        let row = json!({"reference":{"scope":name,"definition":definition(),"id":"C7"},"roles":{"sites":{"kind":"list","value":[{"kind":"list","value":[target,target]}]}}});
        FactWriter::write(&dir, spec, [Ok(serde_json::from_value(row).unwrap())]).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&dir).unwrap();
        binding
    }

    fn app(&self, names: &[&str]) -> Arc<AppState> {
        let registry = Arc::new(GraphRegistry::new(self.0.clone(), LoadMode::Mapped));
        for name in names {
            registry.load(name, &self.0.join(name), None).unwrap();
        }
        Arc::new(AppState::new(
            registry,
            Arc::new(CypherGuard::new(2, 60_000)),
            "test".into(),
            false,
        ))
    }
}
fn query(names: &[&str], limit: u32) -> Value {
    json!({"graphs":names,"operation":{"kind":"select","selection":{"definition":definition(),"roles":["sites"]},"follow":["sites"],"limit":limit}})
}

#[tokio::test]
async fn qualification_queries_preserve_independent_support_and_narrow_coverage_exceptions() {
    let work = Fixture::new();
    let dir = work.0.join("qualified");
    graphite_storage::interchange::import_json(
        br#"{"version":1,"methods":[],"edges":[],"nodes":[]}"#.as_slice(),
        &dir,
    )
    .unwrap();
    let binding = FactStore::base_binding(&GraphSource::open(&dir).unwrap()).unwrap();
    let definition = json!({"namespace":"test","name":"occurrence","version":"1"});
    let spec: DatasetSpec = serde_json::from_value(json!({
        "scope":"S","base_binding":binding,"runs":[],"coverage":[],
        "families":[{"count":5,"definition":{"id":definition,"meaning":"an occurrence",
            "identity":[],"dependencies":[],"roles":{"text":{"required":true,"value_type":{"kind":"string"}}}}}],
        "qualification":{"version":1,"counts":{"runs":2,"bases":4,"batches":1,"batch_members":1,"assignments":7,"domains":3,"claims":2}}
    })).unwrap();
    let rows = ["direct", "empty", "batched", "derived", "cycle"].map(|id| {
        Ok(serde_json::from_value(
            json!({"reference":{"scope":"S","definition":definition,"id":id},
            "roles":{"text":{"kind":"string","value":id}}}),
        )
        .unwrap())
    });
    let items = include_str!("../../schema/tests/fixtures/qualification_v1.jsonl")
        .lines()
        .map(|line| Ok(serde_json::from_str(line).unwrap()));
    FactWriter::write_qualified_controlled(&dir, spec, rows, items, &[], &()).unwrap();
    work.save("other", 17);
    let app = work.app(&["qualified", "other"]);
    let qualification_items: Vec<Value> =
        include_str!("../../schema/tests/fixtures/qualification_v1.jsonl")
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    for (kind, id) in [
        ("basis", "A"),
        ("basis", "AND"),
        ("run", "run-a"),
        ("claim", "method-partial"),
        ("domain", "left"),
    ] {
        let explanation = both(
            &app,
            &json!({"graphs":["qualified"],"operation":{
                "kind":"qualification","scope":"S","item_kind":kind,"id":id
            }}),
        )
        .await;
        let expected = qualification_items
            .iter()
            .find(|item| item["kind"] == kind && item["id"] == id)
            .unwrap();
        assert_eq!(&explanation["result"], expected);
        if kind == "run" {
            assert_eq!(
                explanation["run_provenance"],
                expected["source"]["provenance"]
            );
        }
    }
    let (status, missing) = request(
        &app,
        &json!({"graphs":["qualified"],"operation":{
            "kind":"qualification","scope":"S","item_kind":"run","id":"A"
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(missing["execution_complete"], false);
    assert!(missing.get("result").is_none());
    for (id, support, bases) in [
        (
            "direct",
            "grounded",
            json!([{"scope":"S","id":"A"},{"scope":"S","id":"B"}]),
        ),
        ("empty", "unknown", json!([])),
        ("derived", "unknown", json!([{"scope":"S","id":"AND"}])),
        ("cycle", "cyclic", json!([{"scope":"S","id":"LOOP"}])),
    ] {
        let body = both(
            &app,
            &json!({"graphs":["qualified","other"],"operation":{
                "kind":"evidence","record":{"scope":"S","definition":definition,"id":id}
            }}),
        )
        .await;
        assert_eq!(body["qualification_available"], true);
        assert_eq!(body["result"]["support"], support);
        assert_eq!(body["result"]["bases"], bases);
    }
    let query = json!({"graphs":["qualified","other"],"operation":{
        "kind":"coverage","scope":"S","definition":definition,"domain":{"kind":"scope"},"conditions":{"env":"prod"}
    }});
    let body = both(&app, &query).await;
    assert_eq!(body["result"]["state"]["kind"], "partial");
    assert_eq!(
        body["result"]["exceptions"],
        json!([{"scope":"S","id":"method-partial"}])
    );
    let mut missing_domain = query.clone();
    missing_domain["operation"]["domain"] = json!({"kind":"named","key":{
        "definition":definition,"roles":{"text":{"kind":"string","value":"unmapped"}}
    }});
    let unknown = both(&app, &missing_domain).await;
    assert!(unknown["result"].is_null());
    assert_eq!(unknown["qualification_available"], true);
    let absent = both(&app, &json!({"graphs":["other"],"operation":{
        "kind":"evidence","record":{"scope":"other","definition":super::facts_node_tests::definition(),"id":"C7"}
    }})).await;
    assert_eq!(absent["qualification_available"], false);
    assert_eq!(absent["result"]["support"], "unknown");
    let (status, body) = request(
        &app,
        &json!({"graphs":["qualified"],"operation":{
            "kind":"evidence","record":{"scope":"S","definition":definition,"id":"missing"}
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["execution_complete"], false);
    assert!(body.get("result").is_none());

    let qualification_path = dir.join(graphite_storage::facts::QUALIFICATION_NAME);
    let mut damaged = fs::read(&qualification_path).unwrap();
    damaged.push(0);
    fs::write(qualification_path, damaged).unwrap();
    let corrupted = work.app(&["qualified", "other"]);
    let (status, body) = request(&corrupted, &query).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "facts_integrity_failed");
    assert_eq!(body["execution_complete"], false);
    assert!(body.get("result").is_none());
}
async fn both(app: &Arc<AppState>, q: &Value) -> Value {
    let (status, body) = request(app, q).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reply = mcp(&crate::mcp::McpServer::new(router(app.clone())), q).await;
    assert_ne!(reply["result"]["isError"], true, "{reply}");
    let parsed: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body, parsed);
    body
}

#[tokio::test]
async fn published_projection_discovery_reports_executable_and_unknown_operations() {
    let work = Fixture::new();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../schema/tests/fixtures/projection_v1.json"
    ))
    .unwrap();
    for name in ["one", "two"] {
        let dir = work.0.join(name);
        let base = json!({"version":1,"methods":[],"edges":[],"nodes":[]});
        graphite_storage::interchange::import_json(&serde_json::to_vec(&base).unwrap()[..], &dir)
            .unwrap();
        let binding = FactStore::base_binding(&GraphSource::open(&dir).unwrap()).unwrap();
        let spec: DatasetSpec = serde_json::from_value(json!({
            "scope":name,"base_binding":binding,
            "families":[{"count":2,"definition":fixture["source"]}],
            "runs":[],"coverage":[],"projections":[fixture["projection"],fixture["future"]]
        }))
        .unwrap();
        let records = fixture["records"].as_array().unwrap().iter().map(|row| {
            let mut row = row.clone();
            row["reference"]["scope"] = json!(name);
            Ok(serde_json::from_value(row).unwrap())
        });
        FactWriter::write(&dir, spec, records).unwrap();
    }
    let app = work.app(&["one", "two"]);
    let body = both(
        &app,
        &json!({"graphs":["one","two"],"operation":{"kind":"projections"}}),
    )
    .await;
    assert_eq!(body["payloads_validated"], false);
    assert_eq!(body["sources"].as_array().unwrap().len(), 2);
    for (index, name) in ["one", "two"].iter().enumerate() {
        let source = &body["sources"][index];
        assert_eq!(source["graph"], *name);
        assert_eq!(source["snapshot"]["scope"], *name);
        let entries = &source["projections"];
        assert_eq!(entries[0]["declaration"], fixture["projection"]);
        assert_eq!(entries[0]["capability"]["supported"], true);
        assert_eq!(entries[1]["declaration"], fixture["future"]);
        assert_eq!(entries[1]["capability"]["supported"], false);
        assert_eq!(
            entries[1]["capability"]["bindings"][0]["unsupported_operations"],
            json!([{"namespace":"acme.future","name":"normalize","version":"9"}])
        );
    }
    let mut query = json!({"graphs":["one","two"],"operation":{
        "kind":"project","projection":fixture["projection"]["id"],"limit":1
    }});
    for name in ["one", "two"] {
        let body = both(&app, &query).await;
        assert_eq!(
            body["summary"],
            json!({"records_matched":2,"records_returned":1})
        );
        assert_eq!(body["records"][0]["graph"], name);
        let mut expected = fixture["expected"][0].clone();
        expected["source"]["scope"] = json!(name);
        assert_eq!(body["records"][0]["record"], expected);
        if name == "one" {
            assert!(body["next"].is_object());
            query["operation"]["after"] = body["next"].clone();
            let mut changed = query.clone();
            changed["graphs"] = json!(["two", "one"]);
            let (status, mismatch) = request(&app, &changed).await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(mismatch["code"], "facts_cursor_mismatch");
        } else {
            assert!(body["next"].is_null());
        }
    }
    query["operation"]["projection"] = fixture["future"]["id"].clone();
    query["operation"].as_object_mut().unwrap().remove("after");
    let (status, body) = request(&app, &query).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "facts_unsupported");
    assert_eq!(body["execution_complete"], false);
    assert!(body.get("records").is_none());

    let catalog_path = work.0.join("two").join(CATALOG_NAME);
    let original = fs::read(&catalog_path).unwrap();
    let mut catalog: Value = serde_json::from_slice(&original).unwrap();
    catalog["spec"]["projections"][0]["meaning"] =
        json!("A conflicting meaning for the same revision.");
    let changed = serde_json::to_vec(&catalog).unwrap();
    fs::write(&catalog_path, &changed).unwrap();
    let seal_path = work.0.join("two").join(SEAL_NAME);
    fs::write(&seal_path, format!("{}\n", digest(&changed))).unwrap();
    query["operation"]["projection"] = fixture["projection"]["id"].clone();
    let conflicting = work.app(&["one", "two"]);
    let (status, body) = request(&conflicting, &query).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"]
        .as_str()
        .unwrap()
        .contains("conflicting immutable projection"));
    assert!(body.get("records").is_none());

    fs::write(&catalog_path, &original).unwrap();
    fs::write(&seal_path, format!("{}\n", digest(&original))).unwrap();
    let payload = work.0.join("two").join("graph.facts.00000000");
    let mut bytes = fs::read(&payload).unwrap();
    bytes.push(0);
    fs::write(&payload, bytes).unwrap();
    let corrupted = work.app(&["one", "two"]);
    let (status, body) = request(&corrupted, &query).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "facts_integrity_failed");
    assert_eq!(body["execution_complete"], false);
    assert!(body.get("records").is_none());
    assert!(body.get("next").is_none());
}

#[tokio::test]
async fn projection_discovery_does_not_infer_declarations_from_families() {
    let work = Fixture::new();
    work.save("one", 17);
    let app = work.app(&["one"]);
    let body = both(
        &app,
        &json!({"graphs":["one"],"operation":{"kind":"projections"}}),
    )
    .await;
    assert_eq!(body["sources"][0]["projections"], json!([]));
    assert_eq!(body["sources"][0]["snapshot"]["scope"], "one");
    assert_eq!(body["payloads_validated"], false);
}

#[tokio::test]
async fn persisted_projection_cannot_treat_dangling_node_constant_as_a_successful_empty_page() {
    let work = Fixture::new();
    let base = work.save("one", 17);
    let dir = work.0.join("one");
    let mut catalog: Value =
        serde_json::from_slice(&fs::read(dir.join(CATALOG_NAME)).unwrap()).unwrap();
    let projection_id = json!({"namespace":"acme","name":"bad-constant","revision":"1"});
    catalog["version"] = json!(3);
    catalog["spec"]["projections"] = json!([{
        "id":projection_id,"meaning":"A persisted predicate with a dangling typed reference.",
        "fields":{},"dependencies":[],"bindings":[{"id":"request","source":definition(),"required":[],
            "plan":{"operation":{"namespace":"graphite.structural","name":"select-map","version":"1"},
                "parameters":{"kind":"record","value":{
                    "roles":{"kind":"record","value":{}},
                    "predicates":{"kind":"list","value":[{"kind":"record","value":{
                        "op":{"kind":"string","value":"equals"},
                        "role":{"kind":"string","value":"sites"},
                        "value":{"kind":"node_ref","value":{"scope":base,"id":777}}
                    }}]}
                }}
            }
        }]
    }]);
    let bytes = serde_json::to_vec(&catalog).unwrap();
    fs::write(dir.join(CATALOG_NAME), &bytes).unwrap();
    fs::write(dir.join(SEAL_NAME), format!("{}\n", digest(&bytes))).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(&dir).unwrap();
    let app = work.app(&["one"]);
    let query = json!({"graphs":["one"],"operation":{"kind":"project","projection":projection_id,"limit":0}});
    let (status, body) = request(&app, &query).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "facts_invalid");
    assert_eq!(body["execution_complete"], false);
    assert!(body.get("records").is_none());
    assert!(body.get("next").is_none());
    let reply = mcp(&crate::mcp::McpServer::new(router(app)), &query).await;
    assert_eq!(reply["result"]["isError"], true);
}

#[tokio::test]
async fn common_projection_uses_explicit_snapshot_applicability_across_input_profiles() {
    let work = Fixture::new();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../schema/tests/fixtures/projection_v1.json"
    ))
    .unwrap();
    let mut native = fixture["source"].clone();
    native["id"]["namespace"] = json!("native.http");
    let mut projection = fixture["projection"].clone();
    let mut second = projection["bindings"][0].clone();
    second["id"] = json!("native-request");
    second["source"] = native["id"].clone();
    projection["bindings"].as_array_mut().unwrap().push(second);
    for (name, source, active, inactive) in [
        ("jvm", &fixture["source"], "acme-request", "native-request"),
        ("native", &native, "native-request", "acme-request"),
        (
            "unknown",
            &fixture["source"],
            "acme-request",
            "native-request",
        ),
        (
            "undeclared",
            &fixture["source"],
            "acme-request",
            "native-request",
        ),
    ] {
        let dir = work.0.join(name);
        graphite_storage::interchange::import_json(
            br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#.as_slice(),
            &dir,
        )
        .unwrap();
        let binding = FactStore::base_binding(&GraphSource::open(&dir).unwrap()).unwrap();
        let mut states = serde_json::Map::new();
        states.insert(active.into(), json!({"status":"applicable"}));
        states.insert(inactive.into(), if name == "unknown" {
            json!({"status":"unknown","reason":"input profile not classified"})
        } else { json!({"status":"inapplicable","reason":"this snapshot was extracted from the other input profile"}) });
        let mut spec = json!({"scope":name,"base_binding":binding,"families":[{"count":2,"definition":source}],
        "runs":[],"coverage":[],"projections":[projection],"projection_applicability":[{
            "projection":projection["id"],"scope":name,"bindings":states
        }]});
        if name == "undeclared" {
            spec.as_object_mut()
                .unwrap()
                .remove("projection_applicability");
        }
        let rows = fixture["records"].as_array().unwrap().iter().map(|row| {
            let mut row = row.clone();
            row["reference"]["scope"] = json!(name);
            row["reference"]["definition"] = source["id"].clone();
            Ok(serde_json::from_value(row).unwrap())
        });
        FactWriter::write(&dir, serde_json::from_value(spec).unwrap(), rows).unwrap();
    }
    let app = work.app(&["jvm", "native", "unknown", "undeclared"]);
    let query = json!({"graphs":["jvm","native"],"operation":{"kind":"project","projection":projection["id"]}});
    let body = both(&app, &query).await;
    assert_eq!(body["summary"]["records_matched"], 2);
    for (index, (graph, binding, definition)) in [
        ("jvm", "acme-request", &fixture["source"]["id"]),
        ("native", "native-request", &native["id"]),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(body["records"][index]["graph"], graph);
        let row = &body["records"][index]["record"];
        assert_eq!(row["binding"], binding);
        assert_eq!(row["source"]["definition"], *definition);
        assert_eq!(row["roles"], fixture["expected"][0]["roles"]);
    }
    let discovery = both(
        &app,
        &json!({"graphs":["jvm","native"],"operation":{"kind":"projections"}}),
    )
    .await;
    for source in discovery["sources"].as_array().unwrap() {
        assert_eq!(source["projections"][0]["capability"]["supported"], true);
    }
    for name in ["unknown", "undeclared"] {
        let mut query = query.clone();
        query["graphs"] = json!(["jvm", name]);
        let (status, body) = request(&app, &query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["execution_complete"], false);
        assert!(body.get("records").is_none());
    }
}

#[tokio::test]
async fn node_follow_pages_keep_occurrences_and_all_attributions_for_each_exact_base() {
    let work = Fixture::new();
    let binding = work.save("one", 17);
    assert_eq!(binding, work.save("two", 17));
    let other = work.save("three", 28);
    assert_ne!(binding, other);
    let names = ["one", "two", "three"];
    let app = work.app(&names);
    let mut q = query(&names, 2);
    for (expected, base, line) in [(&names[..2], &binding, 17), (&names[2..], &other, 28)] {
        let body = both(&app, &q).await;
        assert_eq!(body["execution_complete"], true);
        assert_eq!(body["summary"]["records_matched"], 3);
        assert_eq!(body["related_nodes"].as_array().unwrap().len(), 1);
        assert_eq!(body["summary"]["related_nodes"], 1);
        let target = &body["related_nodes"][0];
        assert_eq!(target["reference"], json!({"scope":base,"id":0}));
        assert_eq!(
            target["record"]["reference"],
            json!({"scope":base,"definition":{"namespace":"graphite.legacy.node","name":"CallSiteNode","version":"1"},"id":"0"})
        );
        assert_eq!(
            target["record"]["roles"]["line_number"],
            json!({"kind":"i32","value":line})
        );
        let records = body["records"].as_array().unwrap();
        let sources = target["sources"].as_array().unwrap();
        assert_eq!(sources.len(), expected.len());
        assert_eq!(records.len(), expected.len());
        for (name, row) in expected.iter().zip(records) {
            assert_eq!(row["graph"], *name);
            let source = sources
                .iter()
                .find(|source| source["graph"] == *name)
                .unwrap();
            assert_eq!(source["base_binding"], *base);
            assert_eq!(
                source["generation"],
                row["generation"].as_u64().unwrap().to_string()
            );
            let values = row["record"]["roles"]["sites"]["value"][0]["value"]
                .as_array()
                .unwrap();
            assert_eq!(values.len(), 2);
            assert_eq!(values[0], values[1]);
            assert_eq!(values[0]["value"], target["reference"]);
        }
        if line == 17 {
            assert_eq!(body["next"]["matched_offset"], "2");
            q["operation"]["after"] = body["next"].clone();
        } else {
            assert_eq!(body["next"], Value::Null);
        }
    }
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}

#[tokio::test]
async fn dangling_node_in_later_source_cannot_publish_an_earlier_page_or_completed_join() {
    let work = Fixture::new();
    work.save("good", 17);
    work.save("bad", 28);
    let dir = work.0.join("bad");
    let file = dir.join("graph.facts.00000000");
    let raw = fs::read(&file).unwrap();
    let mut row: Value = serde_json::from_slice(&raw[4..]).unwrap();
    row["roles"]["sites"]["value"][0]["value"][1]["value"]["id"] = json!(9);
    let row = serde_json::to_vec(&row).unwrap();
    let mut framed = (row.len() as u32).to_be_bytes().to_vec();
    framed.extend(row);
    fs::write(file, &framed).unwrap();
    // Valid framing, digests and declared family count isolate the missing-target failure.
    let mut catalog: Value =
        serde_json::from_slice(&fs::read(dir.join(CATALOG_NAME)).unwrap()).unwrap();
    catalog["payloads"][0] = json!({"bytes":framed.len(),"sha256":digest(&framed)});
    let bytes = serde_json::to_vec(&catalog).unwrap();
    fs::write(dir.join(CATALOG_NAME), &bytes).unwrap();
    fs::write(dir.join(SEAL_NAME), format!("{}\n", digest(&bytes))).unwrap();
    let app = work.app(&["good", "bad"]);
    let q = query(&["good", "bad"], 1);
    let (status, body) = request(&app, &q).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("unknown reference"),
        "{body}"
    );
    assert_eq!(body["execution_complete"], false);
    assert!(body.get("records").is_none());
    assert!(body.get("related_nodes").is_none());
    assert!(body.get("next").is_none());
    let reply = mcp(&crate::mcp::McpServer::new(router(app)), &q).await;
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    let message = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        message.contains(body["code"].as_str().unwrap()),
        "{message}"
    );
}

#[tokio::test]
async fn gcp1_qualifies_only_local_recorded_body_facts_of_the_exact_stored_method() {
    use std::io::Write;
    let work = Fixture::new();
    let methods = ["void", "int", "long", "short", "byte"].map(|returns|
        json!({"declaringClass":"app.C","name":"run","parameterTypes":["int[]"],"returnType":returns}));
    let graph = json!({"version":1,"methods":methods,"edges":[],"nodes":[]});
    for alias in ["body", "copy", "old"] {
        let dir = work.0.join(alias);
        graphite_storage::interchange::import_json(graph.to_string().as_bytes(), &dir).unwrap();
        if alias == "old" {
            continue;
        }
        let layout = Sha256::digest(fs::read(dir.join("graph.nodedata")).unwrap());
        let mut bytes = 0x47435001_i32.to_be_bytes().to_vec();
        bytes.extend_from_slice(&layout);
        bytes.extend(include_bytes!(
            "../../../frontend/jvm/webgraph/src/test/resources/method-body-gcp1.gz"
        ));
        let digest = Sha256::digest(&bytes);
        bytes.extend_from_slice(&digest);
        fs::write(dir.join("graph.completeness"), bytes).unwrap();
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        writeln!(
            fs::OpenOptions::new()
                .append(true)
                .open(dir.join("forward.properties"))
                .unwrap(),
            "\ngraphite.nodeLayout.sha256={}\ngraphite.completeness.sha256={}",
            hex(&layout),
            hex(&digest)
        )
        .unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&dir).unwrap();
    }
    let app = work.app(&["body", "copy", "old"]);
    let discovery = both(
        &app,
        &json!({"legacy":true,"graphs":["body","copy","old"],"operation":{"kind":"inventory"}}),
    )
    .await;
    let rule = &discovery["coverage_rules"][0];
    assert_eq!(rule["id"], "graphite.jvm.gcp.method_body/1");
    let base = &discovery["inventories"][0]["inventory"]["scope"];
    let old = &discovery["inventories"][2]["inventory"]["scope"];
    assert_ne!(base, old);
    let query = |binding: &Value, method: u8, family: usize| {
        json!({"legacy":true,"graphs":["body","copy","old"],"operation":{
            "kind":"coverage","scope":binding,"definition":rule["definitions"][family],
            "domain":{"kind":"record","reference":{"scope":binding,"definition":rule["domain_definition"],"id":method.to_string()}},
            "conditions":rule["conditions"]
        }})
    };
    for (id, family, status, state) in [
        (0, 0, "ANALYZED", "complete"),
        (0, 1, "ANALYZED", "complete"),
        (1, 0, "ANALYZED_WITHOUT_CONTROL_FLOW", "complete"),
        (1, 1, "ANALYZED_WITHOUT_CONTROL_FLOW", "partial"),
        (2, 0, "INCOMPLETE", "partial"),
        (3, 0, "NATIVE", "unknown"),
        (4, 1, "RESOLUTION_FAILED", "partial"),
    ] {
        let response = both(&app, &query(base, id, family)).await;
        let result = &response["result"];
        assert_eq!(response["qualification_available"], true);
        assert_eq!(result["state"]["kind"], state);
        assert_eq!(result["status"], status);
        assert_eq!(result["rule"], rule["id"]);
        assert_eq!(result["interpretation"], rule["meaning"]);
        if state == "partial" {
            assert_eq!(result["state"]["gaps"], json!([status]));
        }
        let premises = result["premises"].as_array().unwrap();
        assert!(premises.iter().all(|r| r["scope"] == *base));
        assert!(premises
            .iter()
            .any(|r| r["definition"]["name"] == "AnalysisScope" && r["id"] == "0"));
        assert_eq!(
            premises
                .iter()
                .any(|r| r["definition"]["name"] == "MethodEvidence"),
            id != 0
        );
        assert_eq!(
            premises
                .iter()
                .any(|r| r["definition"]["name"] == "AnalysisEvidenceCode"),
            id != 0
        );
        let inventories = result["inventories"].as_array().unwrap();
        assert!(inventories
            .iter()
            .any(|r| r["definition"]["name"] == "MethodEvidence" && r["count"] == 4));
        assert!(inventories
            .iter()
            .any(|r| r["definition"]["name"] == "AnalysisScopeOption" && r["count"] == 3));
        assert_eq!(response["snapshots"][0]["graph"], "body");
        assert_eq!(response["snapshots"][1]["graph"], "copy");
    }
    let absent = both(&app, &query(old, 0, 0)).await;
    assert_eq!(absent["result"]["state"], json!({"kind":"unknown"}));
    assert_eq!(absent["qualification_available"], false);
    let component = &absent["result"]["premises"][1];
    let selected_component = both(
        &app,
        &json!({"legacy":true,"graphs":["old"],"operation":{
            "kind":"select","selection":{"definition":component["definition"],"predicates":[{
                "op":"equals","role":"name","value":{"kind":"string","value":"graph.completeness"}
            }]}
        }}),
    )
    .await;
    let stored = &selected_component["records"][0]["record"];
    assert_eq!(&stored["reference"], component);
    assert_eq!(stored["roles"]["present"]["value"], false);
    assert_eq!(stored["roles"]["attached"]["value"], false);
    let body = both(&app, &query(base, 1, 1)).await;
    let options = both(&app, &json!({"legacy":true,"graphs":["body"],"operation":{
        "kind":"select","selection":{"definition":body["result"]["inventories"][0]["definition"]},"follow":["scope"]
    }})).await;
    assert_eq!(options["records"].as_array().unwrap().len(), 3);
    assert_eq!(
        options["related_records"][0]["record"]["reference"],
        body["result"]["premises"][2]
    );
    assert_eq!(
        options["records"][0]["record"]["roles"]["value"]["value"]["text"]["value"],
        "app"
    );
    let mut timed = query(base, 0, 0);
    timed["timeout_ms"] = json!(0);
    let (status, error) = request(&app, &timed).await;
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(error["code"], "facts_timeout");
    assert_eq!(error["execution_complete"], false);
    assert!(error.get("result").is_none());
    // Exhaust a work budget after validating the method declaration, during the GCP scan.
    let store = graphite_storage::facts::LegacyFactStore::open(
        &GraphSource::open(&work.0.join("body")).unwrap(),
    )
    .unwrap();
    let probe = &query(base, 1, 1)["operation"];
    let method: graphite_schema::RecordRef =
        serde_json::from_value(probe["domain"]["reference"].clone()).unwrap();
    let work_units = std::cell::Cell::new(0_u64);
    graphite_storage::facts::FactInventory::scan_controlled(
        &store,
        &method.definition,
        &|w, _| {
            work_units.set(work_units.get() + w);
            Ok(())
        },
        &mut |_| Ok(()),
    )
    .unwrap();
    let remaining = std::cell::Cell::new(work_units.get() + 5);
    let budget = |w, _| {
        remaining.set(
            remaining
                .get()
                .checked_sub(w)
                .ok_or(graphite_storage::facts::FactError::Interrupted)?,
        );
        Ok(())
    };
    let interrupted = store.method_body_coverage(
        &serde_json::from_value(probe["definition"].clone()).unwrap(),
        &method,
        &serde_json::from_value(probe["conditions"].clone()).unwrap(),
        &budget,
    );
    assert!(matches!(
        interrupted,
        Err(graphite_storage::facts::FactError::Interrupted)
    ));
    let valid = query(base, 0, 0);
    let mut wrong_conditions = valid.clone();
    wrong_conditions["operation"]["conditions"] = json!({"analysis":"dynamic_dispatch"});
    let mut wrong_family = valid.clone();
    wrong_family["operation"]["definition"] =
        json!({"namespace":"graphite.legacy.edge","name":"CallEdge","version":"1"});
    let mut foreign = valid;
    foreign["operation"]["domain"]["reference"]["scope"] = old.clone();
    for invalid in [query(base, 99, 0), wrong_conditions, wrong_family, foreign] {
        let (status, body) = request(&app, &invalid).await;
        assert!(!status.is_success());
        assert_eq!(body["execution_complete"], false);
        assert!(body.get("result").is_none());
    }
    let path = work.0.join("body/graph.completeness");
    let mut broken = fs::read(&path).unwrap();
    broken[40] ^= 1;
    fs::write(&path, broken).unwrap();
    let (status, error) = request(&app, &query(base, 0, 0)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(error["execution_complete"], false);
    assert!(error.get("result").is_none());
}
