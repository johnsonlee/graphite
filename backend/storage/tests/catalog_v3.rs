//! Qualified inventory retention in current and legacy directories and archives.
use graphite_schema::{projection::PublishedProjection, qualification::Item};
use graphite_storage::{
    container,
    facts::{
        DatasetSpec, FactError, FactInventory, FactStore, FactWriter, QualificationCounts,
        QualificationInventory, CATALOG_NAME, QUALIFICATION_NAME, SEAL_NAME,
    },
    interchange::import_json,
    GraphSource,
};
use serde_json::Value;
use std::{fs, path::Path};

fn dataset(dir: &Path) -> DatasetSpec {
    import_json(
        br#"{"version":1,"methods":[],"nodes":[],"edges":[]}"#.as_slice(),
        dir,
    )
    .unwrap();
    DatasetSpec {
        scope: "S".into(),
        base_binding: FactStore::base_binding(&GraphSource::capture(dir).unwrap()).unwrap(),
        dependencies: vec![],
        runs: vec![],
        coverage: vec![],
        families: vec![],
        qualification: None,
        projections: vec![],
        projection_applicability: Vec::new(),
    }
}
fn q(runs: u64) -> QualificationInventory {
    QualificationInventory {
        version: 1,
        counts: QualificationCounts {
            runs,
            ..Default::default()
        },
    }
}
fn run() -> Item {
    serde_json::from_str(
        include_str!("../../schema/tests/fixtures/qualification_v1.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap()
}
fn future() -> PublishedProjection {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../schema/tests/fixtures/projection_v1.json"
    ))
    .unwrap();
    serde_json::from_value(fixture["future"].clone()).unwrap()
}
fn save(dir: &Path, spec: DatasetSpec, items: Vec<Item>) -> Result<(), FactError> {
    FactWriter::write_qualified_controlled(dir, spec, [], items.into_iter().map(Ok), &[], &())
}
fn load(path: &Path) -> FactStore {
    FactStore::open(&GraphSource::capture(path).unwrap())
        .unwrap()
        .unwrap()
}
fn assert_no_facts(dir: &Path) {
    assert!(fs::read_dir(dir).unwrap().all(|p| !p
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with("graph.facts.")));
}
#[test]
fn qualified_snapshots_reopen_on_either_medium_and_retain_unsupported_projection_parameters() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("with-qualifications");
    let mut spec = dataset(&dir);
    spec.qualification = Some(q(1));
    spec.projections = vec![future()];
    assert!(FactWriter::write(&dir, spec.clone(), []).is_err());
    assert_no_facts(&dir);
    save(&dir, spec.clone(), vec![run()]).unwrap();
    let catalog: Value =
        serde_json::from_slice(&fs::read(dir.join(CATALOG_NAME)).unwrap()).unwrap();
    assert_eq!(catalog["version"], 4);
    assert_eq!(
        catalog["qualification_payload"]["bytes"],
        fs::metadata(dir.join(QUALIFICATION_NAME)).unwrap().len()
    );
    for version in [4, 3] {
        if version == 3 {
            // This fixture has no family records. The qualification payload uses
            // the same wire format in both catalogue versions.
            rewrite_catalog(&dir, |c| c["version"] = version.into());
        }
        let archive = tmp
            .path()
            .join(format!("with-qualifications-v{version}.graphite"));
        container::pack(&dir, &archive).unwrap();
        for path in [&dir, &archive] {
            let store = load(path);
            assert_eq!(store.spec(), &spec);
            let mut rows = Vec::new();
            assert_eq!(
                store
                    .scan_qualification_controlled(&(), &mut |item| {
                        rows.push(item.clone());
                        Ok(())
                    })
                    .unwrap(),
                Some(1)
            );
            assert_eq!(rows, [run()]);
        }
    }
}
#[test]
fn undeclared_empty_and_explicit_empty_are_distinct_and_old_catalogues_stay_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, present, projection, legacy_version) in [
        ("legacy", false, false, 1),
        ("declared-empty", true, false, 3),
        ("view-only", false, true, 3),
    ] {
        let dir = tmp.path().join(name);
        let mut spec = dataset(&dir);
        if present {
            spec.qualification = Some(q(0));
        }
        if projection {
            spec.projections = vec![future()];
        }
        if present {
            assert!(FactWriter::write(&dir, spec.clone(), []).is_err());
        }
        save(&dir, spec, vec![]).unwrap();
        let cat: Value =
            serde_json::from_slice(&fs::read(dir.join(CATALOG_NAME)).unwrap()).unwrap();
        assert_eq!(cat["version"], 4);
        assert_eq!(cat.get("qualification_payload").is_some(), present);
        assert_eq!(cat["spec"].get("projections").is_some(), projection);
        assert_eq!(cat["spec"].get("qualification").is_some(), present);
        assert_eq!(dir.join(QUALIFICATION_NAME).exists(), present);
        for version in [4, legacy_version] {
            if version == legacy_version {
                rewrite_catalog(&dir, |c| c["version"] = version.into());
            }
            let catalog_path = dir.join(CATALOG_NAME);
            let original = fs::read(&catalog_path).unwrap();
            assert_eq!(
                load(&dir)
                    .scan_qualification_controlled(&(), &mut |_| panic!("empty"))
                    .unwrap(),
                present.then_some(0)
            );
            assert_eq!(fs::read(catalog_path).unwrap(), original);
        }
    }
}
#[test]
fn mismatched_per_kind_inventory_rolls_back_and_a_damaged_sealed_stream_never_finishes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("graph");
    let mut spec = dataset(&dir);
    assert!(save(&dir, spec.clone(), vec![run()]).is_err());
    assert_no_facts(&dir);
    spec.qualification = Some(QualificationInventory {
        version: 1,
        counts: QualificationCounts {
            batches: 1,
            ..Default::default()
        },
    });
    assert!(save(&dir, spec.clone(), vec![run()]).is_err());
    assert_no_facts(&dir);
    spec.qualification = Some(q(2));
    assert!(save(&dir, spec.clone(), vec![run()]).is_err());
    assert_no_facts(&dir);
    spec.qualification = Some(q(1));
    save(&dir, spec, vec![run()]).unwrap();
    let file = dir.join(QUALIFICATION_NAME);
    let mut bytes = fs::read(&file).unwrap();
    let p = bytes.windows(5).position(|x| x == b"run-a").unwrap();
    bytes[p + 4] = b'b';
    fs::write(&file, bytes).unwrap();
    let store = load(&dir); // Opening ordinary inventory does not scan qualification frames.
    assert!(matches!(
        store.scan_qualification_controlled(&(), &mut |_| Ok(())),
        Err(FactError::Integrity(_))
    ));
    fs::remove_file(file).unwrap();
    assert!(FactStore::open(&GraphSource::capture(&dir).unwrap()).is_err());
    assert!(dir.join(SEAL_NAME).is_file());
}

fn rewrite_catalog(dir: &Path, edit: impl FnOnce(&mut Value)) {
    use sha2::{Digest, Sha256};
    let path = dir.join(CATALOG_NAME);
    let mut catalog: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut catalog);
    let bytes = serde_json::to_vec(&catalog).unwrap();
    let hex = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::write(path, bytes).unwrap();
    fs::write(dir.join(SEAL_NAME), format!("{hex}\n")).unwrap();
}

#[test]
fn an_old_version_cannot_hide_new_capabilities_and_a_correct_total_cannot_hide_a_missing_kind() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("changed");
    let mut spec = dataset(&dir);
    spec.qualification = Some(q(1));
    save(&dir, spec, vec![run()]).unwrap();
    rewrite_catalog(&dir, |c| c["version"] = Value::from(2));
    assert!(matches!(
        FactStore::open(&GraphSource::capture(&dir).unwrap()),
        Err(FactError::Unsupported(_))
    ));
    rewrite_catalog(&dir, |c| {
        c["version"] = 3.into();
        let counts = &mut c["spec"]["qualification"]["counts"];
        counts["runs"] = 0.into();
        counts["bases"] = 1.into();
    });
    let store = load(&dir);
    assert!(matches!(
        store.scan_qualification_controlled(&(), &mut |_| panic!(
            "a wrong-kind item must not be emitted"
        )),
        Err(FactError::Integrity(_))
    ));
    rewrite_catalog(&dir, |c| {
        c.as_object_mut().unwrap().remove("qualification_payload");
    });
    assert!(matches!(
        FactStore::open(&GraphSource::capture(&dir).unwrap()),
        Err(FactError::Integrity(_))
    ));
}

fn occurrence(scope: &str, id: &str) -> graphite_schema::FactRecord {
    serde_json::from_value(serde_json::json!({
        "reference":{"scope":scope,"definition":{"namespace":"test","name":"occurrence","version":"1"},"id":id},
        "roles":{}
    })).unwrap()
}

fn observations(path: &Path, scope: &str, count: u64, counts: QualificationCounts) -> DatasetSpec {
    let mut spec = dataset(path);
    spec.scope = scope.into();
    spec.families.push(graphite_storage::facts::FamilySpec {
        definition: graphite_schema::Definition {
            id: occurrence(scope, "row").reference.definition,
            meaning: "Stored observation".into(),
            roles: Default::default(),
            dependencies: Default::default(),
            identity: Vec::new(),
        },
        count,
    });
    spec.qualification = Some(QualificationInventory { version: 1, counts });
    spec
}

fn item(value: Value) -> Item {
    serde_json::from_value(value).unwrap()
}

#[test]
fn actual_foreign_occurrence_support_is_resolved_through_direct_dependency_only() {
    use graphite_schema::qualification::Support;
    use graphite_storage::facts::qualification::{qualified_view, QualifiedView};
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("B");
    let spec = observations(
        &source,
        "B",
        1,
        QualificationCounts {
            runs: 1,
            bases: 1,
            assignments: 1,
            ..Default::default()
        },
    );
    let b = occurrence("B", "sample");
    let items = [
        run(),
        item(
            json!({"kind":"basis","id":"direct","source":{"kind":"direct","run":{"scope":"B","id":"run-a"},"locator":null}}),
        ),
        item(
            json!({"kind":"assignment","target":{"kind":"scope"},"mode":"append","bases":[{"scope":"B","id":"direct"}]}),
        ),
    ];
    FactWriter::write_qualified_controlled(
        &source,
        spec,
        [Ok(b.clone())],
        items.into_iter().map(Ok),
        &[],
        &(),
    )
    .unwrap();
    let bs = load(&source);
    let a_path = temp.path().join("A");
    let counts = QualificationCounts {
        bases: 1,
        assignments: 1,
        ..Default::default()
    };
    let mut spec = observations(&a_path, "A", 2, counts.clone());
    spec.dependencies.push(bs.snapshot());
    let a = occurrence("A", "sample");
    let other = occurrence("A", "other");
    let derived = item(
        json!({"kind":"basis","id":"rule","source":{"kind":"derived","rule":a.reference.definition,"premises":[{"kind":"record","reference":b.reference}],"context":{"definition":a.reference.definition,"roles":{}},"run":null}}),
    );
    let assign = |r: &graphite_schema::RecordRef| {
        item(
            json!({"kind":"assignment","target":{"kind":"record","reference":r},"mode":"replace","bases":[{"scope":r.scope,"id":"rule"}]}),
        )
    };
    FactWriter::write_qualified_controlled(
        &a_path,
        spec,
        [Ok(a.clone()), Ok(other.clone())],
        [Ok(derived.clone()), Ok(assign(&a.reference))],
        &[&bs],
        &(),
    )
    .unwrap();
    let archive = temp.path().join("A.graphite");
    container::pack(&a_path, &archive).unwrap();
    let a_store = load(&archive);
    let view = qualified_view(&[&a_store, &bs], "A", &()).unwrap();
    assert_eq!(
        view.qualify_record(&a.reference).unwrap().support,
        Support::Grounded
    );
    assert_eq!(
        view.qualify_record(&other.reference).unwrap().support,
        Support::Unknown
    );
    assert!(view
        .qualify_record(&occurrence("A", "missing").reference)
        .is_err());
    assert!(qualified_view(&[&a_store], "A", &()).is_err());
    let c_path = temp.path().join("C");
    let mut c_spec = observations(&c_path, "C", 1, counts);
    c_spec.dependencies.push(a_store.snapshot());
    let c = occurrence("C", "sample");
    let write_c = |spec| {
        FactWriter::write_qualified_controlled(
            &c_path,
            spec,
            [Ok(c.clone())],
            [Ok(derived.clone()), Ok(assign(&c.reference))],
            &[&bs, &a_store],
            &(),
        )
    };
    assert!(write_c(c_spec.clone()).is_err());
    assert_no_facts(&c_path);
    c_spec.dependencies.push(bs.snapshot());
    write_c(c_spec).unwrap();
    let cs = load(&c_path);
    assert_eq!(
        qualified_view(&[&a_store, &cs, &bs], "C", &())
            .unwrap()
            .qualify_record(&c.reference)
            .unwrap()
            .support,
        Support::Grounded
    );
}

#[test]
fn exact_legacy_coverage_bridge_preserves_a_narrower_exception() {
    use graphite_schema::{qualification::DomainKey, Coverage};
    use graphite_storage::facts::qualification::{qualified_view, QualifiedView};
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("domain");
    let mut spec = observations(
        &path,
        "S",
        1,
        QualificationCounts {
            domains: 2,
            claims: 2,
            ..Default::default()
        },
    );
    let r = occurrence("S", "method");
    let d = &r.reference.definition;
    let record_domain = DomainKey::Record {
        reference: r.reference.clone(),
    };
    let claims = [
        json!({"kind":"complete"}),
        json!({"kind":"partial","gaps":["unavailable method body"]}),
    ];
    let mut items = vec![
        item(json!({"kind":"domain","id":"all","key":{"kind":"scope"},"parent":null,"split":null})),
        item(
            json!({"kind":"domain","id":"method","key":record_domain,"parent":"all","split":null}),
        ),
    ];
    for (i, coverage) in claims.iter().enumerate() {
        let id = ["all", "method"][i];
        let opaque = format!("historical/{id}");
        spec.coverage.push(serde_json::from_value(json!({"scope":"S","definition":d,"domain":opaque,"conditions":{},"coverage":coverage})).unwrap());
        items.push(item(json!({"kind":"claim","id":id,"domain":id,"definition":d,"conditions":{},"coverage":coverage,"bases":[],"legacy_index":i,"legacy_domain":opaque})));
    }
    let mut wrong = spec.clone();
    wrong.coverage[0].domain = "another domain".into();
    let write = |s| {
        FactWriter::write_qualified_controlled(
            &path,
            s,
            [Ok(r.clone())],
            items.iter().cloned().map(Ok),
            &[],
            &(),
        )
    };
    assert!(write(wrong).is_err());
    assert_no_facts(&path);
    write(spec).unwrap();
    let store = load(&path);
    let v = qualified_view(&[&store], "S", &()).unwrap();
    let broad = v
        .effective_coverage(d, &DomainKey::Scope, &Default::default())
        .unwrap()
        .unwrap();
    assert!(!broad.closed());
    assert_eq!(broad.exceptions[0].id, "method");
    let child = v
        .effective_coverage(d, &record_domain, &Default::default())
        .unwrap()
        .unwrap();
    assert!(matches!(child.state, Coverage::Partial { .. }));
}

#[test]
fn a_node_locator_uses_a_real_bound_base_and_qualification_cancellation_propagates() {
    use graphite_schema::qualification::Support;
    use graphite_storage::facts::qualification::{qualified_view, QualifiedView};
    use serde_json::json;
    use std::cell::Cell;
    let tmp = tempfile::tempdir().unwrap();
    let nodes = tmp.path().join("nodes");
    import_json(br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"IntConstant","value":5}],"edges":[]}"#.as_slice(),&nodes).unwrap();
    let qualified = tmp.path().join("observations");
    let mut spec = observations(
        &qualified,
        "observations",
        1,
        QualificationCounts {
            runs: 1,
            bases: 1,
            assignments: 1,
            ..Default::default()
        },
    );
    let nspec = DatasetSpec {
        scope: "nodes".into(),
        base_binding: FactStore::base_binding(&GraphSource::capture(&nodes).unwrap()).unwrap(),
        families: vec![],
        qualification: None,
        ..spec.clone()
    };
    FactWriter::write(&nodes, nspec, []).unwrap();
    let nstore = load(&nodes);
    spec.dependencies.push(nstore.snapshot());
    let row = occurrence("observations", "read");
    let save = |scope: &str, id| {
        let basis = item(
            json!({"kind":"basis","id":"located","source":{"kind":"direct","run":{"scope":"observations","id":"run-a"},"locator":{"subject":{"kind":"node","reference":{"scope":scope,"id":id}},"details":{"definition":row.reference.definition,"roles":{}}}}}),
        );
        let assignment = item(
            json!({"kind":"assignment","target":{"kind":"scope"},"mode":"replace","bases":[{"scope":"observations","id":"located"}]}),
        );
        FactWriter::write_qualified_controlled(
            &qualified,
            spec.clone(),
            [Ok(row.clone())],
            [Ok(run()), Ok(basis), Ok(assignment)],
            &[&nstore],
            &(),
        )
    };
    assert!(save("nodes", 0).is_err());
    assert!(save(&nstore.spec().base_binding, 1).is_err());
    assert_no_facts(&qualified);
    save(&nstore.spec().base_binding, 0).unwrap();
    let store = load(&qualified);
    let stop = Cell::new(false);
    let control = |_, _| {
        if stop.get() {
            Err(FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    let v = qualified_view(&[&store, &nstore], "observations", &control).unwrap();
    stop.set(true);
    assert!(matches!(
        v.qualify_record(&row.reference),
        Err(FactError::Interrupted)
    ));
    stop.set(false);
    assert_eq!(
        v.qualify_record(&row.reference).unwrap().support,
        Support::Grounded
    );
}
