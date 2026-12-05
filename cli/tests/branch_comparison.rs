use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn run_query(graph: &Path, query: &str, format: &str) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_graphite"))
        .arg("query")
        .arg(graph)
        .args([query, "--format", format])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn branch_comparisons_preserve_operator_and_operand_in_cypher_and_cli_rendering() {
    let root = tempfile::tempdir().unwrap();
    let graph = root.path().join("graph");
    let input = json!({
        "version":1,"methods":[],
        "nodes":(0..3).map(|id| json!({"id":id,"kind":"IntConstant","value":id})).collect::<Vec<_>>(),
        "edges":[{"from":0,"to":1,"kind":"BRANCH_TRUE"},{"from":1,"to":0,"kind":"BRANCH_FALSE"}]
    });
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &graph).unwrap();
    // GRC03, count, endpoint pair, GT ordinal, comparand node distinct from both endpoints.
    let words = [0x4752_4303_i32, 1, 0, 1, 4, 2];
    fs::write(
        graph.join("graph.comparisons"),
        words
            .into_iter()
            .flat_map(i32::to_be_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap();

    let present = "ControlFlowEdge(from=node#0, to=node#1, kind=BRANCH_TRUE, comparison=BranchComparison(operator=GT, comparandNodeId=node#2))";
    let absent = "ControlFlowEdge(from=node#1, to=node#0, kind=BRANCH_FALSE, comparison=null)";
    let scalar_rows = |q| {
        let result: Value = serde_json::from_slice(&run_query(&graph, q, "json")).unwrap();
        result["rows"].clone()
    };
    assert_eq!(
        scalar_rows("MATCH ()-[e:CONTROL_FLOW {kind: 'BRANCH_TRUE'}]->() RETURN e.type AS t, e.kind AS k, e.comparison IS NULL AS c, e.virtual IS NULL AS v"),
        json!([{"t":"CONTROL_FLOW","k":"BRANCH_TRUE","c":true,"v":true}])
    );
    assert_eq!(
        scalar_rows("MATCH ()-[e {type: 'CONTROL_FLOW'}]->() RETURN e.kind AS k"),
        json!([])
    );
    let render = "MATCH (n)-[e:CONTROL_FLOW]->() RETURN e, toString(e) AS rendered ORDER BY id(n)";
    let result: Value = serde_json::from_slice(&run_query(&graph, render, "json")).unwrap();
    assert_eq!(
        result["rows"],
        json!([
            {"e":{"from":0,"to":1,"kind":"BRANCH_TRUE","comparison":{"operator":"GT","comparandNodeId":2}},"rendered":present},
            {"e":{"from":1,"to":0,"kind":"BRANCH_FALSE"},"rendered":absent}
        ])
    );
    let csv = String::from_utf8(run_query(&graph, render, "csv")).unwrap();
    assert_eq!(csv.matches(present).count(), 2);
    assert_eq!(csv.matches(absent).count(), 2);
}
