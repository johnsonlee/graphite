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
async fn reloading_a_dangling_relationship_validates_the_new_generation_and_keeps_old_leases() {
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
    let old = state.registry.query_graph("g").unwrap().unwrap();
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
    // Read the original generation via both registry access paths.
    check("/api/cypher", true).await;
    check("/api/cypher/graphs", true).await;
    graphite_storage::manifest::GraphManifest::write_dir(&replacement).unwrap();
    let new = state.registry.load("g", &replacement, None).unwrap();
    // Failure must come from relationship validation, not a damaged node domain.
    new.graph
        .validate_node_records(None, || Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(new.graph.forward.neighbors(0).0, &[2]);
    assert!(new.graph.node_offset(2).is_none());
    assert_ne!(old.generation, new.generation);
    assert!(!Arc::ptr_eq(&old.graph, &new.graph));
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
        0,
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

// The five graphs were persisted by the JVM producer. A missing frame and a
// malformed frame are distinct from a well-framed but out-of-range string ID.
#[tokio::test]
async fn relationship_answers_validate_only_the_endpoint_contents_they_use() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/endpoint-dependencies");
    let cases: Vec<(String, String)> = serde_json::from_str(include_str!(
        "../tests/fixtures/endpoint-dependencies/queries.json"
    ))
    .unwrap();
    for variant in ["good", "sid", "missing", "frame", "isolated"] {
        let state = Arc::new(AppState::new(
            Arc::new(GraphRegistry::new(root.clone(), LoadMode::Mapped)),
            Arc::new(CypherGuard::new(2, 60_000)),
            "test".into(),
            false,
        ));
        state
            .registry
            .load(
                "standalone",
                &root.join(format!("{variant}.graphite")),
                None,
            )
            .unwrap();
        for (name, query) in &cases {
            let response = router(state.clone())
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/api/graphs/standalone/cypher")
                        .body(Body::from(json!({"query":query}).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body: J =
                serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                    .unwrap();
            let label = format!("{variant}/{name}: {body}");
            let required_error = match variant {
                "missing" if name == "reverse_call" => false,
                "missing" | "frame" => !matches!(
                    name.as_str(),
                    "nonmatching"
                        | "isolated"
                        | "node_identity"
                        | "zero_origin"
                        | "reverse_data"
                        | "forward_data"
                ),
                "sid" => matches!(
                    name.as_str(),
                    "property"
                        | "return_target"
                        | "nested_target"
                        | "rebound_property"
                        | "whole_path"
                ),
                _ => false,
            };
            if required_error {
                assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{label}");
                assert_eq!(body["code"], "cypher_integrity_failed", "{label}");
                assert!(body.get("rows").is_none(), "{label}");
                continue;
            }
            let count = if variant == "isolated" { 1 } else { 2 };
            let kinds = ["DATAFLOW", "CALL"];
            let unique_nodes = [
                json!({"id":1, "type":"StringConstant", "value":"valid"}),
                json!({"id":2, "type":"StringConstant", "value":"tested"}),
            ];
            let expected: Vec<J> = match name.as_str() {
                "zero_origin" | "reverse_data" | "forward_data" | "reverse_call" => vec![json!({"c":0})],
                "path_id" | "path_labels" | "path_length" | "whole_path" if variant == "isolated" => vec![],
                "path_id" => vec![json!({"v":2})],
                "path_labels" => vec![json!({"v":["StringConstant","Constant"]})],
                "path_length" => vec![json!({"v":1})],
                "whole_path" => vec![json!({"v":[{"id":0,"type":"IntConstant","value":7},{"from":0,"to":2,"type":"CALL","virtual":false,"dynamic":false},unique_nodes[1]]})],
                "rel_residual" => vec![],
                "node_identity" => {
                    let n = if matches!(variant, "missing" | "frame") { 1 } else { 2 };
                    (1..=n).map(|id| json!({"names":["StringConstant","Constant"],"node":id})).collect()
                }
                "rebound_identity" if variant == "isolated" => vec![],
                "rebound_identity" => vec![json!({"names":["StringConstant","Constant"],"node":2})],
                "absent_property" | "absent_subscript" | "absent_declared" if variant == "isolated" => vec![],
                "absent_property" | "absent_subscript" => vec![json!({})],
                "absent_declared" => vec![json!({"v":true})],
                "rebound_property" if variant == "isolated" => vec![],
                "rebound_property" => vec![json!({"value":"tested"})],
                "count" => vec![json!({"c":count})],
                "isolated" => vec![json!({"c":0})],
                "labels" | "histogram" => kinds[..count].iter().map(|kind| {
                    let mut row=json!({"a":["IntConstant","Constant"],"b":["StringConstant","Constant"],"t":kind});
                    if name == "histogram" { row["c"]=json!(1) }
                    row
                }).collect(),
                "property" if count==1 => vec![],
                "property" => vec![json!({"v":"tested"})],
                "nonmatching" => vec![json!({"v":"valid"})],
                "count_target" => vec![json!({"v":count})],
                "id_target" => (1..=count).map(|id|json!({"v":id})).collect(),
                "type_edge" => kinds[..count].iter().map(|kind|json!({"v":kind})).collect(),
                "return_edge" => [
                    json!({"v":{"from":0,"to":1,"type":"DATAFLOW","kind":"ASSIGN"}}),
                    json!({"v":{"from":0,"to":2,"type":"CALL","virtual":false,"dynamic":false}})
                ][..count].to_vec(),
                "return_target" => unique_nodes[..count].iter().map(|n|json!({"v":n})).collect(),
                "nested_target" => unique_nodes[..count].iter().map(|n|json!({"v":{"nested":[n]}})).collect(),
                other => panic!("unknown test query {other}"),
            };
            assert_eq!(status, StatusCode::OK, "{label}");
            if matches!(
                name.as_str(),
                "absent_property" | "absent_subscript" | "absent_declared"
            ) {
                // Null projected values omit their row key under the existing HTTP
                // contract, while the declared result column must remain present.
                assert_eq!(body["columns"], json!(["v"]), "{label}");
            }
            assert_eq!(body["rows"], json!(expected), "{label}");
            assert_eq!(body["rowCount"], expected.len(), "{label}");
        }
    }
}

async fn get_node_response(state: Arc<AppState>, id: &str) -> (StatusCode, String) {
    let response = router(state)
        .oneshot(
            axum::http::Request::builder()
                .uri(format!("/api/graphs/standalone/node/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn get_node_fixture(variant: &str) -> Arc<AppState> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/endpoint-dependencies");
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(root.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60_000)),
        "test".into(),
        false,
    ));
    state
        .registry
        .load(
            "standalone",
            &root.join(format!("{variant}.graphite")),
            None,
        )
        .unwrap();
    state
}

// JVM ExploreNodeIntegrityTest already requires typed errors for direct node GETs.
#[tokio::test]
async fn get_node_rejects_malformed_frame() {
    let (status, body) = get_node_response(get_node_fixture("frame"), "2").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let body: J = serde_json::from_str(&body).unwrap();
    assert_eq!(body["code"], "cypher_integrity_failed");
    assert!(body.get("type").is_none());
}

#[tokio::test]
async fn get_node_rejects_invalid_string_id() {
    let (status, body) = get_node_response(get_node_fixture("sid"), "2").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let body: J = serde_json::from_str(&body).unwrap();
    assert_eq!(body["code"], "cypher_integrity_failed");
    assert!(body.get("value").is_none());
}

#[tokio::test]
async fn get_node_preserves_json_absence_and_invalid_id() {
    let state = get_node_fixture("good");
    let (status, body) = get_node_response(state.clone(), "2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<J>(&body).unwrap(),
        json!({"id":2,"type":"StringConstant","value":"tested","label":"\"tested\""})
    );
    assert_eq!(
        get_node_response(state, "invalid").await,
        (StatusCode::BAD_REQUEST, "Invalid node ID".into())
    );
    assert_eq!(
        get_node_response(get_node_fixture("missing"), "2").await,
        (StatusCode::NOT_FOUND, "Node not found".into())
    );
}

#[tokio::test]
async fn get_node_rejects_unknown_kind_and_preserves_lookup_alias() {
    let root =
        Fixture(std::env::temp_dir().join(format!("graphite-node-get-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&root.0).unwrap();
    let input = br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":42},{"id":1,"kind":"IntConstant","value":9}],"edges":[]}"#;
    for unknown in [false, true] {
        let path = root.0.join(if unknown { "unknown" } else { "alias" });
        graphite_storage::interchange::import_json(&input[..], &path).unwrap();
        let mut offsets = std::fs::read(path.join("graph.nodeoffsets")).unwrap();
        let first = offsets[8..16].to_vec();
        let start = u64::from_be_bytes(first.as_slice().try_into().unwrap()) as usize - 1;
        if unknown {
            let mut data = std::fs::read(path.join("graph.nodedata")).unwrap();
            data[start + 4] = 255;
            std::fs::write(path.join("graph.nodedata"), data).unwrap();
        } else {
            offsets[16..24].copy_from_slice(&first);
            std::fs::write(path.join("graph.nodeoffsets"), offsets).unwrap();
        }
        let state = Arc::new(AppState::new(
            Arc::new(GraphRegistry::new(root.0.clone(), LoadMode::Mapped)),
            Arc::new(CypherGuard::new(2, 60_000)),
            "test".into(),
            false,
        ));
        state.registry.load("standalone", &path, None).unwrap();
        let (status, body) =
            get_node_response(state.clone(), if unknown { "0" } else { "1" }).await;
        let expected = if unknown {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            StatusCode::OK
        };
        assert_eq!(status, expected, "{body}");
        let body: J = serde_json::from_str(&body).unwrap();
        if unknown {
            assert_eq!(body["code"], "cypher_unsupported");
            assert!(body.get("type").is_none());
            let (status, sibling) = get_node_response(state, "1").await;
            assert_eq!(status, StatusCode::OK, "{sibling}");
            assert_eq!(
                serde_json::from_str::<J>(&sibling).unwrap(),
                json!({"id":1,"type":"IntConstant","value":9,"label":"9"})
            );
        } else {
            // Legacy REST exposes the stored header ID, even through a lookup alias.
            assert_eq!(
                body,
                json!({"id":0,"type":"IntConstant","value":42,"label":"42"})
            );
        }
    }
}

#[tokio::test]
async fn get_node_all_kinds_match_original_http_responses() {
    let root = Fixture(
        std::env::temp_dir().join(format!("graphite-node-get-golden-{}", uuid::Uuid::new_v4())),
    );
    std::fs::create_dir_all(&root.0).unwrap();
    let files: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(
        "../../../frontend/jvm/explore/src/test/resources/legacy-explore-graph.json"
    ))
    .unwrap();
    for (name, hex) in files {
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        std::fs::write(root.0.join(name), bytes).unwrap();
    }
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(root.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60_000)),
        "test".into(),
        false,
    ));
    state.registry.load("standalone", &root.0, None).unwrap();
    let expected: J = serde_json::from_str(include_str!(
        "../../../frontend/jvm/explore/src/test/resources/legacy-explore-native.json"
    ))
    .unwrap();
    for (id, oracle) in expected["nodes"].as_array().unwrap().iter().enumerate() {
        let (status, body) = get_node_response(state.clone(), &id.to_string()).await;
        assert_eq!(status, StatusCode::OK, "node {id}: {body}");
        assert_eq!(
            &serde_json::from_str::<J>(&body).unwrap(),
            oracle,
            "node {id}"
        );
    }
}

async fn subgraph_response(variant: &str, center: u32, depth: u32) -> (StatusCode, String) {
    let response = router(get_node_fixture(variant)).oneshot(
        axum::http::Request::builder()
            .uri(format!("/api/graphs/standalone/subgraph?center={center}&depth={depth}&direction=outgoing"))
            .body(Body::empty()).unwrap()).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn subgraph_rejects_consumed_malformed_frames_without_partial_nodes() {
    for (center, depth) in [(2, 0), (0, 1)] {
        let (status, body) = subgraph_response("frame", center, depth).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        let body: J = serde_json::from_str(&body).unwrap();
        assert_eq!(body["code"], "cypher_integrity_failed");
        assert!(body.get("nodes").is_none());
        assert!(body.get("edges").is_none());
    }
}

#[tokio::test]
async fn subgraph_rejects_consumed_invalid_string_ids_without_partial_nodes() {
    for (center, depth) in [(2, 0), (0, 1)] {
        let (status, body) = subgraph_response("sid", center, depth).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        let body: J = serde_json::from_str(&body).unwrap();
        assert_eq!(body["code"], "cypher_integrity_failed");
        assert!(body.get("nodes").is_none());
        assert!(body.get("edges").is_none());
    }
}

#[tokio::test]
async fn subgraph_preserves_absent_centers_good_json_and_depth_boundary() {
    let (status, body) = subgraph_response("missing", 2, 0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<J>(&body).unwrap(),
        json!({"nodes":[],"edges":[]})
    );
    let (status, body) = subgraph_response("good", 2, 0).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<J>(&body).unwrap(),
        json!({"nodes":[
        {"id":2,"type":"StringConstant","value":"tested","label":"\"tested\""}],"edges":[]})
    );
    let good = subgraph_response("good", 0, 0).await;
    assert_eq!(good.0, StatusCode::OK);
    for variant in ["frame", "sid"] {
        assert_eq!(subgraph_response(variant, 0, 0).await, good);
    }
}

fn c4_main_fixture(variant: &str) -> (Fixture, Arc<AppState>) {
    let root = Fixture(
        std::env::temp_dir().join(format!("graphite-c4-integrity-{}", uuid::Uuid::new_v4())),
    );
    let main = json!({"declaringClass":"example.app.Main","name":"main","parameterTypes":["java.lang.String[]"],"returnType":"void"});
    let work = json!({"declaringClass":"example.app.Worker","name":"run","parameterTypes":[],"returnType":"void"});
    let input = json!({"version":1,"methods":[main, work],"nodes":[
        {"id":0,"kind":"CallSite","caller":main,"callee":work,"line":1,"receiver":null,"arguments":[]}],"edges":[]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &root.0).unwrap();
    if variant != "good" {
        let graph = graphite_storage::Graph::load(&root.0).unwrap();
        let start = graph.node_offset(0).unwrap();
        drop(graph);
        let mut data = std::fs::read(root.0.join("graph.nodedata")).unwrap();
        let at = if variant == "frame" {
            start + 49
        } else {
            start + 5
        };
        if variant == "frame" {
            assert_eq!(&data[at..at + 4], &0i32.to_be_bytes());
        }
        data[at..at + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        std::fs::write(root.0.join("graph.nodedata"), data).unwrap();
    }
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(root.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60_000)),
        "test".into(),
        false,
    ));
    state.registry.load("standalone", &root.0, None).unwrap();
    (root, state)
}

async fn c4_response(state: Arc<AppState>) -> (StatusCode, String) {
    let response = router(state)
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/graphs/standalone/architecture/c4?level=context&format=json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn c4_rejects_consumed_malformed_callsite_instead_of_omitting_reachability() {
    let (_good, state) = c4_main_fixture("good");
    let (status, good) = c4_response(state).await;
    assert_eq!(status, StatusCode::OK, "{good}");
    let good: J = serde_json::from_str(&good).unwrap();
    // Without the main-to-worker call, only one internal class is reachable and
    // the subject is a library. Two reachable classes establish an application.
    assert!(
        good["model"]["softwareSystems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|system| system["id"] == "system:application"),
        "{good}"
    );
    let (_bad, state) = c4_main_fixture("frame");
    let generation = state
        .registry
        .acquire("standalone")
        .unwrap()
        .unwrap()
        .generation;
    let permits = state.c4_builds.available_permits();
    let (status, body) = c4_response(state.clone()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let body: J = serde_json::from_str(&body).unwrap_or_else(|error| panic!("{error}: {body}"));
    assert_eq!(body["code"], "cypher_integrity_failed", "{body}");
    assert!(body.get("model").is_none());
    assert!(!state.c4.is_warm(generation));
    assert_eq!(state.c4_builds.available_permits(), permits);
    let (status, again) = c4_response(state.clone()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{again}");
    assert_eq!(
        serde_json::from_str::<J>(&again).unwrap()["code"],
        "cypher_integrity_failed"
    );
    assert!(!state.c4.is_warm(generation));
    let loaded = state.registry.load("standalone", &_good.0, None).unwrap();
    let (status, recovered) = c4_response(state.clone()).await;
    assert_eq!(status, StatusCode::OK, "{recovered}");
    assert_eq!(serde_json::from_str::<J>(&recovered).unwrap(), good);
    assert!(state.c4.is_warm(loaded.generation));
    assert_eq!(state.c4_builds.available_permits(), permits);
}

#[tokio::test]
async fn c4_rejects_invalid_caller_sid_with_typed_error() {
    let (_bad, state) = c4_main_fixture("sid");
    let (status, body) = c4_response(state).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let body: J = serde_json::from_str(&body).unwrap_or_else(|error| panic!("{error}: {body}"));
    assert_eq!(body["code"], "cypher_integrity_failed", "{body}");
    assert!(body.get("model").is_none());
}

#[tokio::test]
async fn c4_warm_failure_does_not_cache_and_queue_continues_to_valid_graph() {
    let (_bad, mut state) = c4_main_fixture("frame");
    Arc::get_mut(&mut state).unwrap().c4_warm_quiet = std::time::Duration::ZERO;
    let bad_generation = state
        .registry
        .acquire("standalone")
        .unwrap()
        .unwrap()
        .generation;
    let (good, _unused_state) = c4_main_fixture("good");
    let valid = state.registry.load("zz-valid", &good.0, None).unwrap();
    let permits = state.c4_builds.available_permits();
    state.warm_c4_graphs(["standalone".to_string(), "zz-valid".to_string()]);
    let workers: Vec<_> = state.c4_warm_workers.lock().drain(..).collect();
    assert_eq!(workers.len(), 1);
    tokio::task::spawn_blocking(move || {
        for worker in workers {
            worker
                .join()
                .expect("warm queue must survive invalid CallSite");
        }
    })
    .await
    .unwrap();
    assert!(!state.c4.is_warm(bad_generation));
    assert!(state.c4.is_warm(valid.generation));
    assert_eq!(state.c4_builds.available_permits(), permits);
    assert!(!state.c4_warm.lock().running);
    assert!(state.c4_warm.lock().pending.is_empty());
}

fn c4_method_metadata_fixture(
    bad_field: Option<usize>,
    unrelated_annotation: bool,
) -> (Fixture, Arc<AppState>) {
    let root = Fixture(std::env::temp_dir().join(format!(
        "graphite-c4-method-metadata-{}",
        uuid::Uuid::new_v4()
    )));
    let method = json!({"declaringClass":"example.app.Main","name":"main","parameterTypes":["java.lang.String[]"],"returnType":"void"});
    let input = json!({"version":1,"methods":[method],"nodes":[],"edges":[]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &root.0).unwrap();
    let mut bytes = std::fs::read(root.0.join("graph.metadata")).unwrap();
    assert_eq!(&bytes[4..8], &1i32.to_be_bytes());
    if let Some(at) = bad_field {
        bytes[at..at + 4].copy_from_slice(&i32::MAX.to_be_bytes());
    }
    if unrelated_annotation {
        // Existing annotation and branch inventories are empty. Add a non-mapping
        // annotation with a valid key/name and an invalid, unconsumed text value.
        assert_eq!(&bytes[bytes.len() - 8..], &[0; 8]);
        bytes.truncate(bytes.len() - 8);
        for word in [1i32, 0, 1, 0, 1, 0] {
            bytes.extend(word.to_be_bytes());
        }
        bytes.push(2); // legacy string literal
        bytes.extend(i32::MAX.to_be_bytes());
        bytes.extend(0i32.to_be_bytes()); // branch scopes
    }
    std::fs::write(root.0.join("graph.metadata"), bytes).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(&root.0).unwrap();
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(root.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60_000)),
        "test".into(),
        false,
    ));
    let loaded = state.registry.load("standalone", &root.0, None).unwrap();
    assert_eq!(
        loaded.graph.node_count(),
        0,
        "independent method inventory has no CallSites"
    );
    (root, state)
}

#[tokio::test]
async fn c4_independent_method_metadata_rejects_each_consumed_string_id() {
    let mut observed = Vec::new();
    // Literal GRM byte positions: owner, name, sole parameter, return type.
    for (field, at) in [
        ("owner", 8),
        ("name", 12),
        ("parameter", 20),
        ("return", 24),
    ] {
        let (_root, state) = c4_method_metadata_fixture(Some(at), false);
        let (status, body) = c4_response(state).await;
        let code = serde_json::from_str::<J>(&body)
            .ok()
            .and_then(|j| j["code"].as_str().map(str::to_string));
        observed.push((field, status, code, body));
    }
    assert!(
        observed.iter().all(
            |(_, status, code, _)| *status == StatusCode::INTERNAL_SERVER_ERROR
                && code.as_deref() == Some("cypher_integrity_failed")
        ),
        "{observed:?}"
    );
}

#[tokio::test]
async fn c4_independent_method_metadata_does_not_consume_unrelated_annotation_values() {
    let (_good, state) = c4_method_metadata_fixture(None, false);
    let baseline = c4_response(state).await;
    assert_eq!(baseline.0, StatusCode::OK, "{}", baseline.1);
    let (_unrelated, state) = c4_method_metadata_fixture(None, true);
    assert_eq!(c4_response(state).await, baseline);
}

async fn method_cypher_response(state: Arc<AppState>, query: &str) -> (StatusCode, J) {
    let response = router(state)
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/cypher/graphs")
                .body(Body::from(
                    json!({"graphs":["standalone"],"query":query}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let json = serde_json::from_slice(&body).unwrap_or_else(|error| {
        panic!("HTTP {status}: {error}: {}", String::from_utf8_lossy(&body))
    });
    (status, json)
}

#[tokio::test]
async fn method_http_rejects_corruption_in_consumed_values_and_nested_results() {
    for (field, projections) in [
        (
            8,
            vec!["m", "[m]", "properties(m)", "m.class", "elementId(m)"],
        ),
        (12, vec!["m.name"]),
        (20, vec!["m.parameter_types"]),
        (24, vec!["m.return_type", "elementId(m)"]),
    ] {
        let (_fixture, state) = c4_method_metadata_fixture(Some(field), false);
        for projection in projections {
            let query = format!("MATCH (m:Method) RETURN {projection} AS v");
            let (status, body) = method_cypher_response(state.clone(), &query).await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{query}: {body}");
            assert_eq!(body["code"], "cypher_integrity_failed", "{query}: {body}");
            assert!(
                body.get("rows").is_none() && body.get("results").is_none(),
                "{body}"
            );
        }
    }
}

#[tokio::test]
async fn method_http_preserves_answers_that_do_not_read_the_invalid_field() {
    for (field, projection, expected) in [
        (8, "count(*)", json!(1)),
        (8, "m.graphId", json!("standalone")),
        (8, "m.unknown_property", J::Null),
        (8, "m.generic_return_type IS NULL", json!(true)),
        (8, "m.name", json!("main")),
        (
            24,
            "m.signature",
            json!("example.app.Main.main(java.lang.String[])"),
        ),
    ] {
        let (_fixture, state) = c4_method_metadata_fixture(Some(field), false);
        let query = format!("MATCH (m:Method) RETURN {projection} AS v");
        let (status, body) = method_cypher_response(state, &query).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        assert_eq!(body["columns"], json!(["v"]), "{body}");
        assert_eq!(body["rowCount"], 1, "{body}");
        if expected.is_null() {
            assert!(body["rows"][0].get("v").is_none(), "{body}");
        } else {
            assert_eq!(body["rows"][0]["v"], expected, "{query}: {body}");
        }
    }
}

fn explorer_annotation_fixture(bad: &str) -> (Fixture, Arc<AppState>) {
    let root = Fixture(std::env::temp_dir().join(format!(
        "graphite-explorer-annotation-{}",
        uuid::Uuid::new_v4()
    )));
    let main = json!({"declaringClass":"example.app.Main","name":"main","parameterTypes":["java.lang.String[]"],"returnType":"void"});
    let external = json!({"declaringClass":"vendor.client.Service","name":"call","parameterTypes":[],"returnType":"void"});
    let literals = [
        "example.app.Main#main",
        "org.springframework.web.bind.annotation.GetMapping",
        "value",
        "/hello",
    ];
    let mut nodes = vec![
        json!({"id":0,"kind":"CallSite","caller":main,"callee":external,"line":1,"receiver":null,"arguments":[]}),
    ];
    nodes.extend(
        literals
            .iter()
            .enumerate()
            .map(|(i, value)| json!({"id":i+1,"kind":"StringConstant","value":value})),
    );
    let input = json!({"version":1,"methods":[main],"nodes":nodes,"edges":[],"classOrigins":[{"className":"vendor.client.Service","origin":"service.jar"}]});
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &root.0).unwrap();
    let graph = graphite_storage::Graph::load(&root.0).unwrap();
    let sid = |value: &str| graph.strings().index_of(value).unwrap() as i32;
    let selected = |field: &str, value: &str| if bad == field { i32::MAX } else { sid(value) };
    let mut bytes = Vec::new();
    for word in [
        0x47524d03i32,
        1,
        sid("example.app.Main"),
        sid("main"),
        1,
        sid("java.lang.String[]"),
        sid("void"),
        0,
        0,
        0,
        1,
        sid("vendor.client.Service"),
        selected("origin", "service.jar"),
        0,
        1,
        selected("member-key", literals[0]),
        1,
        selected("fqn", literals[1]),
        1,
        sid("value"),
    ] {
        bytes.extend(word.to_be_bytes());
    }
    bytes.push(2);
    bytes.extend(selected("value", "/hello").to_be_bytes());
    bytes.extend(0i32.to_be_bytes());
    drop(graph);
    std::fs::write(root.0.join("graph.metadata"), bytes).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(&root.0).unwrap();
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(root.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60_000)),
        "test".into(),
        false,
    ));
    state.registry.load("standalone", &root.0, None).unwrap();
    (root, state)
}

async fn explorer_annotations_response(state: Arc<AppState>) -> (StatusCode, String) {
    let response = router(state)
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/graphs/standalone/annotations?class=example.app.Main&member=main")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn explorer_annotation_good_fixture_preserves_selected_data() {
    let (_fixture, state) = explorer_annotation_fixture("good");
    let (status, body) = explorer_annotations_response(state.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serde_json::from_str::<J>(&body).unwrap(),
        json!({"org.springframework.web.bind.annotation.GetMapping":{"value":"/hello"}})
    );
    let (status, body) = c4_response(state).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("artifact:service"), "{body}");
}

async fn assert_explorer_annotation_integrity(field: &str) {
    let (_fixture, state) = explorer_annotation_fixture(field);
    let (status, body) = explorer_annotations_response(state).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{field}: {body}");
    assert_eq!(
        serde_json::from_str::<J>(&body).unwrap()["code"],
        "cypher_integrity_failed"
    );
}

#[tokio::test]
async fn explorer_annotation_invalid_member_key_is_not_absence() {
    assert_explorer_annotation_integrity("member-key").await;
}

#[tokio::test]
async fn explorer_annotation_invalid_fqn_is_typed_error() {
    assert_explorer_annotation_integrity("fqn").await;
}

#[tokio::test]
async fn explorer_annotation_invalid_selected_value_is_typed_error() {
    assert_explorer_annotation_integrity("value").await;
}

#[tokio::test]
async fn explorer_annotation_c4_selected_origin_is_typed_error() {
    let (_fixture, state) = explorer_annotation_fixture("origin");
    let (status, body) = c4_response(state).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(
        serde_json::from_str::<J>(&body).expect(&body)["code"],
        "cypher_integrity_failed"
    );
}

#[tokio::test]
async fn explorer_annotation_endpoint_selection_propagates_typed_errors() {
    for variant in ["good", "member-key", "fqn", "value"] {
        let (_fixture, state) = explorer_annotation_fixture(variant);
        let response = router(state)
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/graphs/standalone/endpoints")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let body: J = serde_json::from_slice(&body).unwrap();
        if variant == "good" {
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["count"], 1);
            assert_eq!(body["endpoints"][0]["path"], "/hello");
            assert_eq!(body["endpoints"][0]["httpMethod"], "GET");
        } else {
            assert_eq!(
                status,
                StatusCode::INTERNAL_SERVER_ERROR,
                "{variant}: {body}"
            );
            assert_eq!(body["code"], "cypher_integrity_failed");
        }
    }
}

fn overview_fixture(variant: &str) -> (Fixture, Arc<AppState>) {
    let (root, initial) = c4_main_fixture(match variant {
        "frame" => "frame",
        "sid" => "sid",
        _ => "good",
    });
    if !variant.starts_with("cached") {
        assert!(initial
            .registry
            .acquire("standalone")
            .unwrap()
            .unwrap()
            .graph
            .class_overview
            .is_none());
        return (root, initial);
    }
    drop(initial);
    let graph = graphite_storage::Graph::load(&root.0).unwrap();
    let main = graph.strings().index_of("example.app.Main").unwrap() as i32;
    let worker = graph.strings().index_of("example.app.Worker").unwrap() as i32;
    drop(graph);
    let second = if variant == "cached-unselected" {
        i32::MAX
    } else {
        worker
    };
    let first = if variant == "cached-class" {
        i32::MAX
    } else {
        main
    };
    let mut words = vec![0x4752_4f00, 1, 2, first, 1, second, 1];
    if variant == "cached-unselected" {
        words.push(0);
    } else {
        words.extend([
            1,
            main,
            if variant == "cached-edge" {
                i32::MAX
            } else {
                worker
            },
            1,
        ]);
    }
    let bytes: Vec<_> = words.into_iter().flat_map(i32::to_be_bytes).collect();
    std::fs::write(root.0.join("graph.classoverview"), bytes).unwrap();
    let state = Arc::new(AppState::new(
        Arc::new(GraphRegistry::new(root.0.clone(), LoadMode::Mapped)),
        Arc::new(CypherGuard::new(2, 60_000)),
        "test".into(),
        false,
    ));
    state.registry.load("standalone", &root.0, None).unwrap();
    (root, state)
}

async fn overview_response(state: Arc<AppState>, uri: &str) -> (StatusCode, J) {
    let response = router(state)
        .oneshot(
            axum::http::Request::builder()
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn overview_rejects_consumed_corruption_without_partial_grouped_success() {
    for variant in ["frame", "sid", "cached-class", "cached-edge"] {
        let (_fixture, state) = overview_fixture(variant);
        for uri in ["/api/graphs/standalone/overview", "/api/overview"] {
            let (status, body) = overview_response(state.clone(), uri).await;
            assert_eq!(
                status,
                StatusCode::INTERNAL_SERVER_ERROR,
                "{variant} {uri}: {body}"
            );
            assert_eq!(body["code"], "cypher_integrity_failed", "{body}");
            assert!(
                body.get("nodes").is_none() && body.get("results").is_none(),
                "{body}"
            );
        }
    }
}

#[tokio::test]
async fn overview_preserves_cached_fallback_answers_and_unconsumed_class_rows() {
    let expected = json!({"nodes":[
        {"id":"example.app.Main","type":"Class","label":"Main","fullName":"example.app.Main","callSites":1},
        {"id":"example.app.Worker","type":"Class","label":"Worker","fullName":"example.app.Worker","callSites":1}
    ],"edges":[{"from":"example.app.Main","to":"example.app.Worker","type":"Call","weight":1}]});
    for variant in ["good", "cached-good"] {
        let (_fixture, state) = overview_fixture(variant);
        let (status, body) = overview_response(state, "/api/graphs/standalone/overview").await;
        assert_eq!(status, StatusCode::OK, "{variant}: {body}");
        assert_eq!(body, expected, "{variant}");
    }
    let (_fixture, state) = overview_fixture("cached-unselected");
    let (status, body) = overview_response(state, "/api/graphs/standalone/overview?limit=1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"nodes":[expected["nodes"][0]],"edges":[]}));
}
