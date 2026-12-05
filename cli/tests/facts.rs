use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Output};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_graphite"))
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) -> Vec<u8> {
    let out = cli(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}
fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn unfamiliar_facts_survive_directory_archive_export_and_reimport() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("base");
    graphite_storage::interchange::import_json(
        &br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"StringConstant","value":"legacy"}],"edges":[]}"#[..], &base,
    ).unwrap();
    let binding = String::from_utf8(success(&["facts", "binding", path(&base)]))
        .unwrap()
        .trim()
        .to_string();
    let id = json!({"namespace":"test.framework","name":"unused-declaration","version":"1"});
    let empty_id = json!({"namespace":"test.framework","name":"empty-inventory","version":"1"});
    let definition = |id: &Value| {
        json!({
            "id":id,"meaning":"A declaration retained independently of uses",
            "roles":{"name":{"value_type":{"kind":"string"},"required":true}},
            "identity":["name"],"dependencies":[]
        })
    };
    let spec = json!({
        "scope":"snapshot-test","base_binding":binding,
        "families":[{"definition":definition(&id),"count":1},{"definition":definition(&empty_id),"count":0}],
        "runs":[],"coverage":[{"scope":"snapshot-test","definition":empty_id,
          "domain":"all declarations","conditions":{},"coverage":{"kind":"complete"}}]
    });
    let row = json!({"reference":{"scope":"snapshot-test","definition":id,"id":"decl-1"},
       "roles":{"name":{"kind":"string","value":"no callers"}}});
    let spec_file = root.path().join("spec.json");
    let rows_file = root.path().join("records.ndjson");
    std::fs::write(&spec_file, serde_json::to_vec(&spec).unwrap()).unwrap();
    std::fs::write(&rows_file, serde_json::to_vec(&row).unwrap()).unwrap();
    for name in ["directory", "packed.graphite"] {
        let output = root.path().join(name);
        success(&[
            "facts",
            "import",
            path(&base),
            "--spec",
            path(&spec_file),
            "--records",
            path(&rows_file),
            "-o",
            path(&output),
        ]);
        let inventory: Value =
            serde_json::from_slice(&success(&["facts", "inventory", path(&output)])).unwrap();
        assert_eq!(inventory["inventory"], spec);
        let selected = success(&[
            "facts",
            "select",
            path(&output),
            "--namespace",
            "test.framework",
            "--name",
            "unused-declaration",
            "--version",
            "1",
        ]);
        let lines: Vec<Value> = String::from_utf8(selected)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines[0]["record"], row);
        assert_eq!(lines[1]["execution_complete"], true);
        assert_eq!(lines[1]["truncated"], false);
        for (wanted, limit, matched, emitted, truncated) in [
            ("no callers", "1", 1, 1, false),
            ("no callers", "0", 1, 0, true),
            ("not present", "0", 0, 0, false),
        ] {
            let predicate =
                json!({"op":"equals","role":"name","value":{"kind":"string","value":wanted}})
                    .to_string();
            let selected = success(&[
                "facts",
                "select",
                path(&output),
                "--namespace",
                "test.framework",
                "--name",
                "unused-declaration",
                "--version",
                "1",
                "--predicate",
                &predicate,
                "--limit",
                limit,
            ]);
            let rows: Vec<Value> = String::from_utf8(selected)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            let summary = rows.last().unwrap();
            assert_eq!(summary["records_scanned"], 1);
            assert_eq!(summary["records_matched"], matched);
            assert_eq!(summary["records_emitted"], emitted);
            assert_eq!(summary["truncated"], truncated);
            assert_eq!(summary["execution_complete"], true);
            if emitted == 1 {
                assert_eq!(rows[0]["record"], row);
            }
        }
        let invalid = cli(&[
            "facts",
            "select",
            path(&output),
            "--namespace",
            "test.framework",
            "--name",
            "unused-declaration",
            "--version",
            "1",
            "--predicate",
            r#"{"op":"equals","role":"name","value":{"kind":"i32","value":1}}"#,
        ]);
        assert!(!invalid.status.success());
        assert!(invalid.stdout.is_empty());

        assert_eq!(lines[1]["coverage"], json!([]));
        let exported = root.path().join(format!("{name}-export"));
        success(&["facts", "export", path(&output), "-o", path(&exported)]);
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(exported.join("spec.json")).unwrap())
                .unwrap(),
            spec
        );
        assert_eq!(
            serde_json::from_slice::<Value>(
                &std::fs::read(exported.join("records.ndjson")).unwrap()
            )
            .unwrap(),
            row
        );
        let restored = root.path().join(format!("{name}-restored"));
        success(&[
            "facts",
            "import",
            path(&base),
            "--spec",
            path(&exported.join("spec.json")),
            "--records",
            path(&exported.join("records.ndjson")),
            "-o",
            path(&restored),
        ]);
        let original = graphite_storage::Graph::load(&base).unwrap();
        let reopened = graphite_storage::Graph::load(&restored).unwrap();
        assert_eq!(original.node_count(), reopened.node_count());
        let graphite_storage::NodeKind::StringConstant(text) = reopened.node(0).unwrap().kind
        else {
            panic!("legacy node lost")
        };
        assert_eq!(reopened.str(text), "legacy");
    }
    // No partial graph becomes visible when the producer's declared count is wrong.
    std::fs::write(&rows_file, b"").unwrap();
    let failed = root.path().join("failed");
    let result = cli(&[
        "facts",
        "import",
        path(&base),
        "--spec",
        path(&spec_file),
        "--records",
        path(&rows_file),
        "-o",
        path(&failed),
    ]);
    assert!(!result.status.success());
    assert!(!failed.exists());
    assert!(graphite_storage::Graph::load(&base).is_ok());
}

#[test]
fn multi_graph_selection_preserves_scopes_and_rejects_conflicting_meaning_before_output() {
    use graphite_storage::facts::{DatasetSpec, FactStore, FactWriter};
    use graphite_storage::GraphSource;
    let root = tempfile::tempdir().unwrap();
    let definition = json!({
        "id":{"namespace":"framework","name":"request","version":"1"},
        "meaning":"An observed request", "roles":{"route":{"value_type":{"kind":"string"},"required":true}},
        "identity":[],"dependencies":[]
    });
    let make = |name: &str, meaning: &str| {
        let graph = root.path().join(name);
        graphite_storage::interchange::import_json(
            &br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#[..],
            &graph,
        )
        .unwrap();
        let mut def = definition.clone();
        def["meaning"] = json!(meaning);
        let binding = FactStore::base_binding(&GraphSource::open(&graph).unwrap()).unwrap();
        let spec: DatasetSpec = graphite_schema::decode_item(
            &serde_json::to_vec(&json!({
                "scope":name,"base_binding":binding,"families":[{"definition":def,"count":1}],
                "runs":[],"coverage":[]
            }))
            .unwrap(),
        )
        .unwrap();
        let row = graphite_schema::decode_record(
            &serde_json::to_vec(&json!({
                "reference":{"scope":name,"definition":definition["id"],"id":"same-local-id"},
                "roles":{"route":{"kind":"string","value":format!("/{name}")}}
            }))
            .unwrap(),
        )
        .unwrap();
        FactWriter::write(&graph, spec, [Ok(row)]).unwrap();
        graph
    };
    let orders = make("orders", "An observed request");
    let billing = make("billing", "An observed request");
    let conflict = make("conflict", "A resolved request target");
    let args = |other: &Path| {
        vec![
            "facts".to_string(),
            "select".into(),
            path(&orders).into(),
            "--graph".into(),
            path(other).into(),
            "--namespace".into(),
            "framework".into(),
            "--name".into(),
            "request".into(),
            "--version".into(),
            "1".into(),
        ]
    };
    let good_args = args(&billing);
    let result = success(&good_args.iter().map(String::as_str).collect::<Vec<_>>());
    let rows: Vec<Value> = String::from_utf8(result)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows[0]["record"]["reference"]["scope"], "orders");
    assert_eq!(rows[0]["record"]["roles"]["route"]["value"], "/orders");
    assert_eq!(rows[1]["record"]["reference"]["scope"], "billing");
    assert_eq!(rows[1]["record"]["roles"]["route"]["value"], "/billing");
    assert_eq!(rows[2]["records_scanned"], 2);
    assert_eq!(rows[2]["execution_complete"], true);
    for invalid in [&conflict, &orders] {
        let invalid_args = args(invalid);
        let result = cli(&invalid_args.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(!result.status.success());
        assert!(
            result.stdout.is_empty(),
            "incompatible composition leaked output"
        );
    }
    let mut limited_args = good_args;
    limited_args.extend(["--limit".into(), "1".into()]);
    let limited = success(&limited_args.iter().map(String::as_str).collect::<Vec<_>>());
    let rows: Vec<Value> = String::from_utf8(limited)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["records_scanned"], 2);
    assert_eq!(rows[1]["records_emitted"], 1);
    assert_eq!(rows[1]["truncated"], true);
}

#[test]
fn existing_nodes_use_generic_definitions_without_conflating_class_literals_and_strings() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().join("base");
    graphite_storage::interchange::import_json(
        &br#"{"version":1,"methods":[],"nodes":[
          {"id":0,"kind":"StringConstant","value":"Lsample/Payload;"},
          {"id":1,"kind":"ClassConstant","value":"Lsample/Payload;"},
          {"id":2,"kind":"IntConstant","value":-7},
          {"id":3,"kind":"NullConstant"}],"edges":[]}"#[..],
        &base,
    )
    .unwrap();
    let archive = root.path().join("base.graphite");
    graphite_storage::container::pack(&base, &archive).unwrap();
    for (source, label) in [(&base, "directory"), (&archive, "archive")] {
        let inventory: Value =
            serde_json::from_slice(&success(&["facts", "inventory", path(source), "--legacy"]))
                .unwrap();
        let families = inventory["inventory"]["families"].as_array().unwrap();
        let node_families: Vec<_> = families
            .iter()
            .filter(|family| family["definition"]["id"]["namespace"] == "graphite.legacy.node")
            .collect();
        assert_eq!(node_families.len(), 17);
        assert_eq!(
            node_families
                .iter()
                .map(|f| f["count"].as_u64().unwrap())
                .sum::<u64>(),
            4
        );
        assert_eq!(inventory["inventory"]["coverage"], json!([]));
        let select = |graph: &Path, legacy: bool, name: &str| {
            let mut args = vec![
                "facts",
                "select",
                path(graph),
                "--namespace",
                "graphite.legacy.node",
                "--name",
                name,
                "--version",
                "1",
            ];
            if legacy {
                args.push("--legacy");
            }
            let bytes = success(&args);
            String::from_utf8(bytes)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .collect::<Vec<_>>()
        };
        let class = select(source, true, "ClassConstant");
        let string = select(source, true, "StringConstant");
        assert_eq!(
            class[0]["record"]["reference"]["definition"]["name"],
            "ClassConstant"
        );
        assert_eq!(
            string[0]["record"]["reference"]["definition"]["name"],
            "StringConstant"
        );
        assert_eq!(
            string[0]["record"]["roles"]["value"],
            json!({"kind":"string","value":"Lsample/Payload;"})
        );
        assert_eq!(class[0]["record"]["roles"]["source_node"]["value"]["id"], 1);
        assert_eq!(
            class[0]["record"]["roles"]["descriptor"],
            json!({"kind":"string","value":"Lsample/Payload;"})
        );
        assert_eq!(class[1]["execution_complete"], true);
        let exported = root.path().join(format!("{label}-export"));
        success(&[
            "facts",
            "export",
            path(source),
            "--legacy",
            "-o",
            path(&exported),
        ]);
        let attached = root.path().join(format!("{label}-attached.graphite"));
        success(&[
            "facts",
            "import",
            path(source),
            "--spec",
            path(&exported.join("spec.json")),
            "--records",
            path(&exported.join("records.ndjson")),
            "-o",
            path(&attached),
        ]);
        for name in [
            "ClassConstant",
            "StringConstant",
            "IntConstant",
            "NullConstant",
        ] {
            let native = select(source, true, name);
            let generic = select(&attached, false, name);
            assert_eq!(generic[0]["record"], native[0]["record"], "{label}: {name}");
            assert_eq!(generic[1]["execution_complete"], true);
        }
    }
}

#[test]
fn explicit_snapshot_dependencies_survive_cli_import_select_and_export() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let base = root.path().join("base");
    for (directory, value) in [(&source, "evidence"), (&base, "derived")] {
        let input = json!({"version":1,"methods":[],"nodes":[{"id":0,"kind":"StringConstant","value":value}],"edges":[]});
        graphite_storage::interchange::import_json(
            &serde_json::to_vec(&input).unwrap()[..],
            directory,
        )
        .unwrap();
    }
    let evidence = json!({"namespace":"example","name":"Evidence","version":"1"});
    let conclusion = json!({"namespace":"example","name":"Conclusion","version":"1"});
    let evidence_definition = json!({"id":evidence,"meaning":"recorded evidence","roles":{},"identity":[],"dependencies":[]});
    let source_ref = json!({"scope":"evidence-snapshot","definition":evidence,"id":"e1"});
    let binding = |directory: &Path| {
        graphite_storage::facts::FactStore::base_binding(
            &graphite_storage::GraphSource::capture(directory).unwrap(),
        )
        .unwrap()
    };
    let spec = json!({"scope":"evidence-snapshot","base_binding":binding(&source),"families":[{"definition":evidence_definition,"count":1}],"coverage":[],"runs":[]});
    graphite_storage::facts::FactWriter::write(
        &source,
        serde_json::from_value(spec).unwrap(),
        [Ok(serde_json::from_value(
            json!({"reference":source_ref,"roles":{}}),
        )
        .unwrap())],
    )
    .unwrap();
    let inventory: Value =
        serde_json::from_slice(&success(&["facts", "inventory", path(&source)])).unwrap();
    let dependency = inventory["snapshot"].clone();
    assert_eq!(dependency["scope"], "evidence-snapshot");
    assert_eq!(dependency["catalog_sha256"].as_str().unwrap().len(), 64);
    let spec = json!({"scope":"derived-snapshot","base_binding":binding(&base),"dependencies":[dependency],"families":[
        {"definition":evidence_definition,"count":0},
        {"definition":{"id":conclusion,"meaning":"derived claim","roles":{"premise":{"value_type":{"kind":"record_ref","definition":evidence},"required":true}},"identity":[],"dependencies":[evidence]},"count":1}
    ],"coverage":[],"runs":[]});
    let row = json!({"reference":{"scope":"derived-snapshot","definition":conclusion,"id":"claim"},"roles":{"premise":{"kind":"record_ref","value":source_ref}}});
    let specification = root.path().join("spec.json");
    let records = root.path().join("records.ndjson");
    std::fs::write(&specification, serde_json::to_vec(&spec).unwrap()).unwrap();
    std::fs::write(&records, serde_json::to_vec(&row).unwrap()).unwrap();
    let missing = root.path().join("missing");
    let failed = cli(&[
        "facts",
        "import",
        path(&base),
        "--spec",
        path(&specification),
        "--records",
        path(&records),
        "-o",
        path(&missing),
    ]);
    assert!(!failed.status.success());
    assert!(!missing.exists());
    let output = root.path().join("derived.graphite");
    success(&[
        "facts",
        "import",
        path(&base),
        "--spec",
        path(&specification),
        "--records",
        path(&records),
        "--dependency",
        path(&source),
        "-o",
        path(&output),
    ]);
    let selection = [
        "facts",
        "select",
        path(&output),
        "--namespace",
        "example",
        "--name",
        "Conclusion",
        "--version",
        "1",
    ];
    let failed = cli(&selection);
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    let mut selected = selection.to_vec();
    selected.extend(["--dependency", path(&source)]);
    let rows: Vec<Value> = String::from_utf8(success(&selected))
        .unwrap()
        .lines()
        .map(|row| serde_json::from_str(row).unwrap())
        .collect();
    assert_eq!(rows[0]["record"], row);
    assert_eq!(rows[1]["execution_complete"], true);
    let exported = root.path().join("exported");
    success(&[
        "facts",
        "export",
        path(&output),
        "--dependency",
        path(&source),
        "-o",
        path(&exported),
    ]);
    let exported_spec: Value =
        serde_json::from_slice(&std::fs::read(exported.join("spec.json")).unwrap()).unwrap();
    assert_eq!(exported_spec, spec);
    let exported_rows: Vec<Value> = std::fs::read_to_string(exported.join("records.ndjson"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(exported_rows, vec![row]);
    let republished = root.path().join("republished");
    success(&[
        "facts",
        "import",
        path(&base),
        "--spec",
        path(&exported.join("spec.json")),
        "--records",
        path(&exported.join("records.ndjson")),
        "--dependency",
        path(&source),
        "-o",
        path(&republished),
    ]);
}

#[test]
fn qualified_export_requires_and_restores_a_separate_even_empty_stream() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("base");
    graphite_storage::interchange::import_json(
        br#"{"version":1,"nodes":[],"edges":[],"methods":[]}"#.as_slice(),
        &base,
    )
    .unwrap();
    let binding = String::from_utf8(success(&["facts", "binding", path(&base)])).unwrap();
    let spec = tmp.path().join("spec.json");
    let rows = tmp.path().join("records.ndjson");
    let items = tmp.path().join("items");
    std::fs::write(&rows, "").unwrap();
    let future: Value = serde_json::from_str(include_str!(
        "../../backend/schema/tests/fixtures/projection_v1.json"
    ))
    .unwrap();
    let run = include_str!("../../backend/schema/tests/fixtures/qualification_v1.jsonl")
        .lines()
        .next()
        .unwrap();
    for count in [0, 1] {
        let value = json!({"scope":"S","base_binding":binding.trim(),"families":[],"runs":[],"coverage":[],"projections":[future["future"]],"qualification":{"version":1,"counts":{"runs":count,"bases":0,"batches":0,"batch_members":0,"assignments":0,"domains":0,"claims":0}}});
        std::fs::write(&spec, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::write(&items, if count == 0 { "" } else { run }).unwrap();
        let out = tmp.path().join(format!("out-{count}.graphite"));
        let mut args = vec![
            "facts",
            "import",
            path(&base),
            "--spec",
            path(&spec),
            "--records",
            path(&rows),
            "-o",
            path(&out),
        ];
        assert!(!cli(&args).status.success());
        assert!(!out.exists());
        args.extend(["--qualification", path(&items)]);
        success(&args);
        let exported = tmp.path().join(format!("export-{count}"));
        success(&["facts", "export", path(&out), "-o", path(&exported)]);
        let qs = std::fs::read_to_string(exported.join("qualification.ndjson")).unwrap();
        assert_eq!(qs.lines().count(), count);
        if count == 1 {
            assert_eq!(
                serde_json::from_str::<Value>(&qs).unwrap(),
                serde_json::from_str::<Value>(run).unwrap()
            );
        }
        let restored = tmp.path().join(format!("restored-{count}"));
        success(&[
            "facts",
            "import",
            path(&base),
            "--spec",
            path(&exported.join("spec.json")),
            "--records",
            path(&exported.join("records.ndjson")),
            "--qualification",
            path(&exported.join("qualification.ndjson")),
            "-o",
            path(&restored),
        ]);
        assert_eq!(
            success(&["facts", "inventory", path(&out)]),
            success(&["facts", "inventory", path(&restored)])
        );
    }
}
