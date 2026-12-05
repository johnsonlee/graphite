use super::*;
use graphite_storage::Graph;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(damaged: Option<usize>) -> (Fixture, Arc<Graph>) {
    fixture_with_completeness(damaged, false)
}

fn fixture_with_completeness(damaged: Option<usize>, completeness: bool) -> (Fixture, Arc<Graph>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "graphite-used-dependencies-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let method = serde_json::json!({"declaringClass":"Owner","name":"work","parameterTypes":[],"returnType":"void"});
    let mut input = serde_json::json!({"version":1,"methods":[method],"nodes":[
        {"id":0,"kind":"CallSite","caller":method,"callee":method,"line":1,"receiver":null,"arguments":[]},
        {"id":1,"kind":"CallSite","caller":method,"callee":method,"line":2,"receiver":null,"arguments":[]}
    ],"edges":[]});
    if completeness {
        input["completeness"] = serde_json::json!({
            "classes": [{"className":"Owner", "status":"ANALYZED"}],
            "methods": [], "callSiteGaps": []
        });
    }
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &path).unwrap();
    if let Some(field) = damaged {
        let graph = Graph::load(&path).unwrap();
        let offset = graph.node_offset(1).unwrap() + field;
        drop(graph);
        let file = path.join("graph.nodedata");
        let mut bytes = std::fs::read(&file).unwrap();
        bytes[offset..offset + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(file, bytes).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&path).unwrap();
    }
    let graph = Arc::new(Graph::load(&path).unwrap());
    (Fixture(path), graph)
}

fn rows(graph: &Arc<Graph>, query: &str) -> CypherResult<Vec<serde_json::Value>> {
    let ex = Executor::single("used", graph.clone());
    let result = ex.execute(query, None)?;
    let rows = result
        .rows
        .into_iter()
        .map(|row| crate::materialize::materialize(&Value::map(row), &ex))
        .collect();
    ex.check_access_failure()?;
    Ok(rows)
}

#[test]
fn selected_and_unselected_call_site_sids_are_distinct_for_predicates_and_grouping() {
    let (_control, control) = fixture(None);
    let (_unused, unused) = fixture(Some(9)); // caller.name; caller.class remains valid
    let (_selected, selected) = fixture(Some(5));
    for query in [
        "MATCH (n:CallSite) RETURN n.caller_class AS value",
        "MATCH (n:CallSite) RETURN n.caller_class AS value, count(*) AS count",
        "MATCH (n:CallSite) RETURN DISTINCT n.caller_class AS value",
        "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'Owner' RETURN n.caller_class AS value",
        "MATCH (n:CallSite) WHERE n.caller_class CONTAINS 'never-present-needle' RETURN n.caller_class AS value",
        "MATCH (n) WHERE n.caller_class CONTAINS 'never-present-needle' RETURN n.caller_class AS value",
    ] {
        assert_eq!(rows(&unused, query).unwrap(), rows(&control, query).unwrap(), "{query}");
        assert!(matches!(rows(&selected, query), Err(CypherError::Integrity { node: Some(1), reason, .. }) if reason.contains("invalid string ID")), "{query}");
    }
}

#[test]
fn whole_node_and_properties_keep_sibling_integrity_while_bounded_selection_is_lazy() {
    let (_saved, graph) = fixture(Some(9));
    for query in [
        "MATCH (n:CallSite) RETURN n",
        "MATCH (n:CallSite) RETURN properties(n)",
    ] {
        assert!(
            matches!(rows(&graph, query), Err(CypherError::Integrity { .. })),
            "{query}"
        );
    }
    assert_eq!(
        rows(
            &graph,
            "MATCH (n:CallSite) RETURN n.caller_name AS name LIMIT 1"
        )
        .unwrap()
        .len(),
        1
    );
    assert!(matches!(
        rows(&graph, "MATCH (n:CallSite) RETURN n.caller_name AS name"),
        Err(CypherError::Integrity { .. })
    ));
}

#[test]
fn descriptor_and_signature_dependencies_do_not_validate_each_others_unused_fields() {
    let (_control, control) = fixture(None);
    let (_name, name) = fixture(Some(9));
    let descriptor = "MATCH (n:CallSite) RETURN n.caller_descriptor AS value";
    assert_eq!(
        rows(&name, descriptor).unwrap(),
        rows(&control, descriptor).unwrap()
    );
    assert!(matches!(
        rows(&name, "MATCH (n:CallSite) RETURN n.caller_signature"),
        Err(CypherError::Integrity { .. })
    ));
    let (_return_type, return_type) = fixture(Some(17));
    let signature = "MATCH (n:CallSite) RETURN n.caller_signature AS value";
    assert_eq!(
        rows(&return_type, signature).unwrap(),
        rows(&control, signature).unwrap()
    );
    assert!(matches!(
        rows(&return_type, descriptor),
        Err(CypherError::Integrity { .. })
    ));
}

#[test]
fn selected_reads_preserve_cancel_budget_and_structural_failure() {
    let (_saved, graph) = fixture(Some(9));
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(matches!(
        Executor::single("used", graph.clone())
            .with_cancel(cancel)
            .execute("MATCH (n:CallSite) RETURN n.caller_class", None),
        Err(CypherError::Cancelled)
    ));
    let budget = CancelToken::child_with_limits(CancelToken::new(), 60_000, 0);
    assert!(matches!(
        Executor::single("used", graph.clone())
            .with_cancel(budget)
            .execute("MATCH (n:CallSite) RETURN n.caller_class", None),
        Err(CypherError::BudgetExceeded(0))
    ));
    // Bad list count is framing corruption, independently of the selected field.
    let (saved, graph) = fixture(None);
    let offset = graph.node_offset(1).unwrap();
    drop(graph);
    let path = saved.0.join("graph.nodedata");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[offset + 45..offset + 49].copy_from_slice(&i32::MAX.to_be_bytes());
    std::fs::write(path, bytes).unwrap();
    graphite_storage::manifest::GraphManifest::write_dir(&saved.0).unwrap();
    let graph = Arc::new(Graph::load(&saved.0).unwrap());
    assert!(matches!(
        rows(&graph, "MATCH (n:CallSite) RETURN n.caller_class"),
        Err(CypherError::Integrity { .. })
    ));
}

#[test]
fn analysis_status_reads_only_callee_identity_when_completeness_exists() {
    let query = "MATCH (n:CallSite) RETURN analysisStatus(n) AS status";
    let (_control, control) = fixture_with_completeness(None, true);
    let expected = rows(&control, query).unwrap();
    assert_eq!(expected, vec![serde_json::json!({"status":"ANALYZED"}); 2]);
    let (_caller, caller) = fixture_with_completeness(Some(5), true);
    assert_eq!(rows(&caller, query).unwrap(), expected);
    let (_callee, callee) = fixture_with_completeness(Some(21), true);
    let result = rows(&callee, query);
    assert!(
        matches!(&result, Err(CypherError::Integrity { reason, .. }) if reason.contains("invalid method string ID 4294967295")),
        "{result:?}"
    );
    // Without recorded evidence the function cannot answer a status and need
    // not read either identity. Structural framing remains required.
    for damaged in [None, Some(5), Some(21)] {
        let (_saved, graph) = fixture_with_completeness(damaged, false);
        assert_eq!(
            rows(&graph, query).unwrap(),
            vec![serde_json::json!({"status":null}); 2]
        );
    }
}

#[test]
fn folded_graph_identity_checks_used_columns_before_dictionary_absence() {
    let (_saved, control) = fixture(None);
    let (_used, used) = fixture(Some(5));
    let (_unused, unused) = fixture(Some(9));
    let run = |graph: &Arc<Graph>, query: &str| {
        let ex = Executor::new(
            vec![Source {
                id: "used".into(),
                graph: graph.clone(),
            }],
            true,
        );
        let result = ex.execute(query, None)?;
        let values = result
            .rows
            .into_iter()
            .map(|r| crate::materialize::materialize(&Value::map(r), &ex))
            .collect::<Vec<_>>();
        ex.check_access_failure()?;
        Ok::<_, CypherError>(values)
    };
    for needle in ["Owner", "absent-needle"] {
        let query = format!("MATCH (n:CallSite) WHERE n.graphId CONTAINS 'used' AND n.caller_class CONTAINS '{needle}' RETURN n.id AS id");
        for _ in 0..2 {
            let expected = run(&control, &query).unwrap();
            assert_eq!(run(&unused, &query).unwrap(), expected);
            assert!(
                matches!(run(&used, &query), Err(CypherError::Integrity { node: Some(1), reason, .. }) if reason.contains("4294967295"))
            );
        }
    }
    // Folding a false graph identity still agrees with the valid public control.
    let query = "MATCH (n:CallSite) WHERE n.graphId CONTAINS 'other' AND n.caller_class CONTAINS 'absent-needle' RETURN n.id AS id";
    assert!(run(&control, query).unwrap().is_empty());
}
