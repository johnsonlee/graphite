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
