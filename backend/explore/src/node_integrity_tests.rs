use super::*;
use axum::body::to_bytes;
use tower::ServiceExt;

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn malformed_app() -> (Fixture, Arc<AppState>) {
    let path =
        std::env::temp_dir().join(format!("graphite-integrity-http-{}", uuid::Uuid::new_v4()));
    let method =
        json!({"declaringClass":"Small","name":"small","parameterTypes":[],"returnType":"void"});
    let nodes: Vec<_> = (0..3).map(|id| json!({"id":id,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]})).collect();
    let input = json!({"version":1,"methods":[method],"nodes":nodes,"edges":[]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
    let graph = graphite_storage::Graph::load(&path).unwrap();
    let count = graph.node_offset(2).unwrap() + 45;
    drop(graph);
    let mut data = std::fs::read(path.join("graph.nodedata")).unwrap();
    assert_eq!(&data[count..count + 4], &0i32.to_be_bytes());
    data[count..count + 4].copy_from_slice(&i32::MAX.to_be_bytes());
    std::fs::write(path.join("graph.nodedata"), data).unwrap();
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(path.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60000)),
        "test".into(),
        false,
    ));
    state.registry.load("bad", &path, None).unwrap();
    (Fixture(path), state)
}

#[tokio::test]
async fn reloading_a_dangling_relationship_does_not_reuse_the_previous_generations_proof() {
    let root = Fixture(std::env::temp_dir().join(format!(
        "graphite-reload-integrity-{}",
        uuid::Uuid::new_v4()
    )));
    std::fs::create_dir_all(&root.0).unwrap();
    let original = root.0.join("original");
    let replacement = root.0.join("replacement");
    let input = br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":0},{"id":1,"kind":"IntConstant","value":1}],"edges":[{"from":0,"to":1,"kind":"ASSIGN"}]}"#;
    for path in [&original, &replacement] {
        graphite_storage::interchange::import_json(&input[..], path).unwrap();
    }
    // Keep both generations' node records valid. Replace only the new
    // generation's adjacency with an arc to a node absent from its node table.
    let edge_source = root.0.join("edge-source");
    let edge_input = br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":0},{"id":1,"kind":"IntConstant","value":1},{"id":2,"kind":"IntConstant","value":2}],"edges":[{"from":0,"to":2,"kind":"ASSIGN"}]}"#;
    graphite_storage::interchange::import_json(&edge_input[..], &edge_source).unwrap();
    for name in [
        "forward.graph",
        "forward.offsets",
        "forward.properties",
        "graph.labels",
    ] {
        std::fs::copy(edge_source.join(name), replacement.join(name)).unwrap();
    }
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(root.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60000)),
        "test".into(),
        false,
    ));
    state.registry.load("g", &original, None).unwrap();
    let old = state.registry.acquire("g").unwrap().unwrap();
    let query = "MATCH (a:IntConstant)-[:DATA_FLOW]->(b) RETURN b.value AS value";
    let check = |route: &'static str, valid: bool| {
        let state = state.clone();
        async move {
            let mut request = json!({"query":query});
            if route == "/api/cypher/graphs" {
                request["graphs"] = json!(["g"]);
            }
            let response = router(state)
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(route)
                        .body(Body::from(request.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body: J =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            if valid {
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(body["columns"], json!(["value"]));
                assert_eq!(
                    body["rows"],
                    json!([{"value":1,"$metadata":{"graphIds":["g"]}}])
                );
                assert_eq!(body["rowCount"], 1);
            } else {
                assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
                assert_eq!(body["code"], "cypher_integrity_failed");
                assert!(
                    body.get("rows").is_none() && body.get("results").is_none(),
                    "{body}"
                );
            }
        }
    };
    // Establish the original generation's proofs via both registry access paths.
    check("/api/cypher", true).await;
    check("/api/cypher/graphs", true).await;
    let new = state.registry.load("g", &replacement, None).unwrap();
    // Failure must come from relationship validation, not a damaged node domain.
    new.graph
        .validate_node_records(None, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(new.graph.forward.neighbors(0).0, &[2]);
    assert!(new.graph.node_offset(2).is_none());
    assert_ne!(old.generation, new.generation);
    assert!(!Arc::ptr_eq(&old.graph, &new.graph));
    assert!(!Arc::ptr_eq(&old.adjacency, &new.adjacency));
    check("/api/cypher", false).await;
    check("/api/cypher/graphs", false).await;
    // A retained lease must still read its old complete generation after reload.
    let response = run_cypher(
        state,
        CypherSources::Leases(vec![old]),
        false,
        query.into(),
        CypherDialect::Graphite,
        10,
        None,
        vec![],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: J =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(body["columns"], json!(["value"]));
    assert_eq!(body["rows"], json!([{"value":1}]));
    assert_eq!(body["rowCount"], 1);
}

#[tokio::test]
async fn public_routes_reject_required_corruption_but_preserve_unrelated_prefix_and_count() {
    let (_fixture, state) = malformed_app();
    for (route, selection) in [
        ("/api/cypher", json!({})),
        ("/api/graphs/bad/cypher", json!({})),
        ("/api/cypher/graphs", json!({"graphs":["bad"]})),
        (
            "/api/cypher/graphs",
            json!({"graphs":["bad"],"mode":"fanout"}),
        ),
    ] {
        for (query, expected) in [
            (
                "MATCH (n:CallSite) WHERE id(n) < 2 RETURN n.caller_name AS value LIMIT 1",
                Some((json!("small"), json!({"value":2,"relation":"gte"}))),
            ),
            (
                "MATCH (n:CallSite) RETURN count(*) AS value",
                Some((json!(3), json!({"value":1,"relation":"eq"}))),
            ),
            (
                "MATCH (n:CallSite) RETURN DISTINCT n.caller_name LIMIT 1",
                None,
            ),
            ("MATCH (n:CallSite) WHERE id(n) = 2 RETURN n", None),
        ] {
            let mut request = selection.clone();
            request["query"] = json!(query);
            let response = router(state.clone())
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(route)
                        .body(Body::from(request.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body: J =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            if let Some((value, total)) = expected {
                assert_eq!(status, StatusCode::OK, "{route} {query}: {body}");
                let mut row = json!({"value":value});
                if selection["mode"] == "fanout" {
                    row["graphId"] = json!("bad");
                } else if route != "/api/graphs/bad/cypher" {
                    row["$metadata"] = json!({"graphIds":["bad"]});
                }
                assert_eq!(body["rows"], json!([row]));
                assert_eq!(body["rowCount"], 1);
                assert_eq!(body["total"], total);
            } else {
                assert_eq!(
                    status,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "{route} {query}: {body}"
                );
                assert_eq!(body["code"], "cypher_integrity_failed");
                assert!(
                    body.get("rows").is_none() && body.get("results").is_none(),
                    "{body}"
                );
            }
            let recovered = router(state.clone())
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/api/cypher")
                        .body(Body::from(json!({"query":"RETURN 7 AS value"}).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(recovered.status(), StatusCode::OK);
            let recovered: J =
                serde_json::from_slice(&to_bytes(recovered.into_body(), 1024).await.unwrap())
                    .unwrap();
            assert_eq!(recovered["columns"], json!(["value"]));
            assert_eq!(
                recovered["rows"],
                json!([{"value":7,"$metadata":{"graphIds":[]}}])
            );
            assert_eq!(recovered["rowCount"], 1);
        }
    }
    let response = router(state)
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/cypher")
                .body(Body::from(json!({"query":"MATCH ("}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unsupported_data_has_a_distinct_error_code_and_rendering_cannot_publish_a_node_stub() {
    let error = CypherError::UnsupportedData {
        graph: "future".into(),
        node: Some(3),
        reason: "unknown tag".into(),
    };
    let response = cypher_error_response(&error, 1000);
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: J =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(body["code"], "cypher_unsupported");
    let ex = Executor::new(vec![], true);
    let result = QueryResult {
        columns: vec!["n".into()],
        rows: vec![indexmap::IndexMap::from([(
            "n".into(),
            graphite_cypher::Value::Node(graphite_cypher::value::NodeRef { source: 0, id: 7 }),
        )])],
        compact: None,
        more: false,
    };
    assert!(matches!(
        result_body(&result, &ex, &[]),
        Err(CypherError::Integrity { .. })
    ));
}

#[tokio::test]
async fn existing_control_errors_keep_distinct_codes_without_partial_rows() {
    for (error, status, code) in [
        (
            CypherError::BudgetExceeded(7),
            StatusCode::TOO_MANY_REQUESTS,
            "cypher_work_budget_exceeded",
        ),
        (
            CypherError::Timeout(1000),
            StatusCode::GATEWAY_TIMEOUT,
            "cypher_query_timeout",
        ),
        (
            CypherError::Cancelled,
            StatusCode::SERVICE_UNAVAILABLE,
            "cypher_query_cancelled",
        ),
    ] {
        let response = cypher_error_response(&error, 1000);
        assert_eq!(response.status(), status);
        let body: J =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
        assert_eq!(body["code"], code);
        assert!(body.get("rows").is_none() && body.get("results").is_none());
        if matches!(error, CypherError::Timeout(_)) {
            assert_eq!(body["timeoutMs"], 1000);
        }
    }
}
