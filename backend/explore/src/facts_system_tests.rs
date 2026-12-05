//! End-to-end calls through the actual router and MCP transport with published snapshots.
#[path = "../../storage/tests/support/system_view.rs"]
mod fixture;

use crate::{
    guard::CypherGuard,
    registry::{GraphRegistry, LoadMode},
    routes::{router, AppState},
};
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc};
use tower::ServiceExt;
struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn application() -> (Workspace, Arc<AppState>) {
    let work = Workspace(
        std::env::temp_dir().join(format!("graphite-system-api-{}", uuid::Uuid::new_v4())),
    );
    std::fs::create_dir(&work.0).unwrap();
    fixture::write_view_fixture(&work.0);
    let app = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(work.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(1, 60000)),
        "test".into(),
        false,
    ));
    for name in ["views", "deployments", "sdk"] {
        app.registry.load(name, &work.0.join(name), None).unwrap();
    }
    (work, app)
}
pub(super) async fn request(app: &Arc<AppState>, body: &Value) -> (StatusCode, Value) {
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/facts")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024 + 1)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
fn operation(name: &str, view: &str) -> Value {
    json!({"graphs":["views"],"dependencies":["deployments","sdk"],"operation":{"kind":name,"view":fixture::id("views","SystemView",view)}})
}
pub(super) async fn mcp(server: &crate::mcp::McpServer, args: &Value) -> Value {
    server.handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"facts","arguments":args}})).await.unwrap()
}

#[tokio::test]
async fn verified_system_rules_have_identical_http_and_mcp_results() {
    let (_work, app) = application();
    let server = crate::mcp::McpServer::new(router(app.clone()));
    let mut impact = operation("system_impact", "staging");
    impact["operation"]["service"] =
        json!(fixture::id("deployments", "ServiceRevision", "payments"));
    impact["operation"]["handler"] = json!(fixture::id("sdk", "Handler", "H1"));
    for args in [
        operation("system_resolve", "staging"),
        impact,
        operation("system_resolve", "production"),
    ] {
        let (status, response) = request(&app, &args).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(response["execution_complete"], true);
        assert_eq!(response["view"], args["operation"]["view"]);
        let env = args["operation"]["view"]["id"].as_str().unwrap();
        assert_eq!(response["environment"], env);
        assert_eq!(response["snapshots"].as_array().unwrap().len(), 3);
        for snapshot in response["snapshots"].as_array().unwrap() {
            assert!(snapshot["snapshot"]["catalog_sha256"]
                .as_str()
                .is_some_and(|s| s.len() == 64));
        }
        assert_eq!(response["memberships"].as_array().unwrap().len(), 4);
        assert_eq!(response["contributions"].as_array().unwrap().len(), 5);
        assert_eq!(response["attributions"].as_array().unwrap().len(), 5);
        assert_eq!(response["route_domains"].as_array().unwrap().len(), 1);
        assert!(response["coverage_bases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["anchor"]["id"] == "legacy"
                && b["family"]["name"] == "Request"
                && b["claim"].is_null()));
        let result = &response["result"]["value"];
        if args["operation"]["kind"] == "system_impact" {
            assert_eq!(result["confirmed_sites"].as_array().unwrap().len(), 2);
            assert!(result["exact_site_count"].is_null());
            assert_eq!(result["unresolved_sites"][0]["id"], "B2");
            assert_eq!(result["unexamined_services"][0]["id"], "legacy");
        } else {
            let rows = result.as_array().unwrap();
            assert_eq!(rows.len(), 3);
            let c7 = rows.iter().find(|r| r["request"]["id"] == "C7").unwrap();
            assert_eq!(
                c7["status"],
                if env == "staging" {
                    "bound"
                } else {
                    "candidates"
                }
            );
            assert_eq!(
                c7["candidates"][0]["service"]["id"],
                if env == "staging" {
                    "payments"
                } else {
                    "billing"
                }
            );
            assert_eq!(
                c7["candidates"][0]["handler"],
                json!(fixture::id("sdk", "Handler", "H1"))
            );
        }
        let via = mcp(&server, &args).await;
        assert_ne!(via["result"]["isError"], true, "{via}");
        let parsed: Value =
            serde_json::from_str(via["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed, response);
    }
}

#[tokio::test]
async fn impact_rejects_readable_non_handler_targets_in_http_and_mcp() {
    let (_work, app) = application();
    let server = crate::mcp::McpServer::new(router(app.clone()));
    let mut args = operation("system_impact", "staging");
    args["operation"]["service"] = json!(fixture::id("deployments", "ServiceRevision", "payments"));
    // Both records exist in the verified view. Existence alone is not a
    // valid handler type, even when the resolver would find no matching calls.
    for target in [
        fixture::id("views", "SystemView", "staging"),
        fixture::id("deployments", "ServiceRevision", "payments"),
    ] {
        args["operation"]["handler"] = json!(target);
        let (status, response) = request(&app, &args).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
        assert_eq!(response["code"], "facts_invalid");
        assert_eq!(response["execution_complete"], false);
        assert!(response.get("result").is_none());
        let via = mcp(&server, &args).await;
        assert_eq!(via["result"]["isError"], true, "{via}");
        assert!(via["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("facts_invalid"));
    }
}

#[tokio::test]
async fn impact_accepts_known_handler_without_a_provider_in_the_target_service() {
    let (_work, app) = application();
    let server = crate::mcp::McpServer::new(router(app.clone()));
    let mut args = operation("system_impact", "staging");
    args["operation"]["service"] = json!(fixture::id("deployments", "ServiceRevision", "orders"));
    args["operation"]["handler"] = json!(fixture::id("sdk", "Handler", "H1"));
    let (status, response) = request(&app, &args).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let result = &response["result"]["value"];
    assert_eq!(result["handler"], args["operation"]["handler"]);
    assert_eq!(result["service"], args["operation"]["service"]);
    assert_eq!(result["confirmed_sites"], json!([]));
    assert_eq!(result["possible_sites"], json!([]));
    assert_eq!(result["unresolved_sites"][0]["id"], "B2");
    assert_eq!(result["unexamined_services"][0]["id"], "legacy");
    assert!(result["exact_site_count"].is_null());
    let via = mcp(&server, &args).await;
    assert_ne!(via["result"]["isError"], true, "{via}");
    let parsed: Value =
        serde_json::from_str(via["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(parsed, response);
}

#[tokio::test]
async fn missing_or_unselected_view_sources_and_legacy_mode_never_return_partial_resolutions() {
    let (_work, app) = application();
    let server = crate::mcp::McpServer::new(router(app.clone()));
    let mut legacy = operation("system_resolve", "staging");
    legacy["legacy"] = json!(true);
    legacy["graphs"] = json!(["views", "deployments", "sdk"]);
    legacy["dependencies"] = json!([]);
    let mut missing = operation("system_resolve", "staging");
    missing["dependencies"] = json!(["deployments"]);
    let mut hidden = operation("system_resolve", "staging");
    hidden["graphs"] = json!(["deployments"]);
    hidden["dependencies"] = json!(["sdk", "views"]);
    for (args, expected, code) in [
        (
            legacy,
            StatusCode::UNPROCESSABLE_ENTITY,
            "facts_unsupported",
        ),
        (missing, StatusCode::BAD_REQUEST, "facts_invalid"),
        (hidden, StatusCode::BAD_REQUEST, "facts_invalid"),
    ] {
        let (status, response) = request(&app, &args).await;
        assert_eq!(status, expected, "{response}");
        assert_eq!(response["code"], code);
        assert_eq!(response["execution_complete"], false);
        assert!(response.get("result").is_none());
        let via = mcp(&server, &args).await;
        assert_eq!(via["result"]["isError"], true, "{via}");
        assert!(via["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(code));
    }
}
