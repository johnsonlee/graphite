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
async fn registered_adjacency_is_shared_by_implicit_and_explicit_routes_only_until_reload() {
    let path =
        Fixture(std::env::temp_dir().join(format!("graphite-adjacency-{}", uuid::Uuid::new_v4())));
    let nodes: Vec<_> = (0..1025)
        .map(|id| json!({"id":id,"kind":"IntConstant","value":0}))
        .collect();
    let input = json!({"version":1,"methods":[],"nodes":nodes,"edges":[]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path.0).unwrap();
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(path.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60000)),
        "test".into(),
        false,
    ));
    let load = || {
        let served = state.registry.load("g", &path.0, None).unwrap();
        // Isolate the adjacency proof: both generations already have a full node proof.
        served
            .graph
            .validate_node_records(None, || Ok::<_, ()>(()))
            .unwrap();
    };
    let check = |route: &'static str, limit, expected| {
        let state = state.clone();
        async move {
            let mut body = json!({"query":"MATCH (a)-->(b) RETURN count(*) AS n LIMIT 0", "maxIntegrityChecks":limit});
            if route == "/api/cypher/graphs" {
                body["graphs"] = json!(["g"]);
            }
            let response = router(state)
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(route)
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body: J =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            assert_eq!(status, expected, "{route}: {body}");
            if expected == StatusCode::OK {
                assert_eq!(body["columns"], json!(["n"]));
                assert_eq!(body["rows"], json!([]));
                assert_eq!(body["rowCount"], json!(0));
                assert_eq!(body["graphCount"], json!(1));
                assert!(
                    body.get("error").is_none() && body.get("code").is_none(),
                    "{body}"
                );
            } else {
                assert_eq!(body["code"], "cypher_integrity_budget_exceeded");
                assert_eq!(body["maxIntegrityChecks"], json!(limit));
                assert!(
                    body.get("rows").is_none() && body.get("rowCount").is_none(),
                    "{body}"
                );
            }
        }
    };
    // A warm request needs two node-proof checkpoints and one for each edge domain.
    load();
    check("/api/cypher/graphs", 4, StatusCode::TOO_MANY_REQUESTS).await;
    check("/api/cypher", 100, StatusCode::OK).await;
    check("/api/cypher/graphs", 4, StatusCode::OK).await;
    load();
    check("/api/cypher", 4, StatusCode::TOO_MANY_REQUESTS).await;
    check("/api/cypher/graphs", 100, StatusCode::OK).await;
    check("/api/cypher", 4, StatusCode::OK).await;
}

#[tokio::test]
async fn malformed_declared_domain_returns_integrity_error_without_rows_on_public_query_routes() {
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
        for query in [
            "MATCH (n:CallSite) WHERE id(n) < 2 RETURN n.caller_name LIMIT 1",
            "MATCH (n:CallSite) RETURN DISTINCT n.caller_name LIMIT 1",
            "MATCH (n:CallSite) RETURN count(*)",
            "MATCH (n:CallSite) WHERE id(n) = 2 RETURN n",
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
            assert_eq!(
                response.status(),
                StatusCode::INTERNAL_SERVER_ERROR,
                "{route} {query}"
            );
            let body: J =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            assert_eq!(body["code"], "cypher_integrity_failed");
            assert!(body.get("rows").is_none(), "{body}");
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
async fn integrity_budget_returns_429_without_partial_body_in_all_query_modes() {
    let (_fixture, state) = malformed_app();
    for (route, mode) in [
        ("/api/cypher", None),
        ("/api/graphs/bad/cypher", None),
        ("/api/cypher/graphs", Some("cross-graph")),
        ("/api/cypher/graphs", Some("fanout")),
    ] {
        let mut payload =
            json!({"query":"MATCH (n:CallSite) RETURN n LIMIT 1", "maxIntegrityChecks":1});
        if let Some(mode) = mode {
            payload["graphs"] = json!(["bad"]);
            payload["mode"] = json!(mode);
        }
        let response = router(state.clone())
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(route)
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS,
            "{route} {mode:?}"
        );
        let body: J =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(body["code"], "cypher_integrity_budget_exceeded");
        assert_eq!(body["maxIntegrityChecks"], 1);
        assert!(body.get("rows").is_none() && body.get("results").is_none());
    }
    for limit in [json!(0), json!(-1), json!(true), json!(100_000_001u64)] {
        let response = router(state.clone())
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/cypher")
                    .body(Body::from(
                        json!({"query":"RETURN 7 AS value", "maxIntegrityChecks":limit})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let response = router(state)
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/cypher?maxIntegrityChecks=1")
                .body(Body::from(json!({"query":"RETURN 7 AS value"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: J =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(body["rows"][0]["value"], 7);
    assert!(body.get("maxIntegrityChecks").is_none());
}

#[test]
fn integrity_cap_input_precedence_matches_timeout_for_valid_json_and_query_parameters() {
    let query = Params::from([("maxIntegrityChecks".into(), "2".into())]);
    assert_eq!(read_integrity_limit("", &query).ok(), Some(Some(2)));
    assert_eq!(
        read_integrity_limit(r#"{"maxIntegrityChecks":3}"#, &query).ok(),
        Some(Some(3))
    );
    assert_eq!(
        read_integrity_limit(r#"{"maxIntegrityChecks":null}"#, &query).ok(),
        Some(Some(2))
    );
    assert_eq!(
        read_integrity_limit(r#"{"maxIntegrityChecks":"4"}"#, &query).ok(),
        Some(Some(4))
    );
    assert_eq!(
        read_integrity_limit(r#"{"maxIntegrityChecks":100000000}"#, &query).ok(),
        Some(Some(100_000_000))
    );
    for body in [
        r#"{"maxIntegrityChecks":false}"#,
        r#"{"maxIntegrityChecks":1.5}"#,
        r#"{"maxIntegrityChecks":0}"#,
        r#"{"maxIntegrityChecks":100000001}"#,
    ] {
        assert!(read_integrity_limit(body, &query).is_err(), "{body}");
    }
}
