use graphite_schema::{Definition, DefinitionId, FactRecord, RecordRef, Role, Value, ValueType};
use graphite_storage::{
    facts::{
        federate, DatasetSpec, FactError, FactFederation, FactInventory, FactStore, FactWriter,
        FamilySpec,
    },
    GraphSource,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
fn id(name: &str) -> DefinitionId {
    DefinitionId {
        namespace: "test.federation".into(),
        name: name.into(),
        version: "1".into(),
    }
}
fn definition(name: &str, role: &str, ty: ValueType, deps: Vec<DefinitionId>) -> Definition {
    Definition {
        id: id(name),
        meaning: format!("test {name}"),
        roles: BTreeMap::from([(
            role.into(),
            Role {
                value_type: ty,
                required: true,
            },
        )]),
        identity: vec![],
        dependencies: deps.into_iter().collect(),
    }
}
fn base(path: &Path, text: &str) {
    let data = serde_json::json!({"version":1,"methods":[],"nodes":[{"id":0,"kind":"StringConstant","value":text}],"edges":[]});
    graphite_storage::interchange::import_json(&serde_json::to_vec(&data).unwrap()[..], path)
        .unwrap();
}
fn spec(path: &Path, scope: &str, families: Vec<FamilySpec>) -> DatasetSpec {
    DatasetSpec {
        qualification: None,
        projections: Vec::new(),
        projection_applicability: Vec::new(),
        scope: scope.into(),
        base_binding: FactStore::base_binding(&GraphSource::open(path).unwrap()).unwrap(),
        families,
        runs: vec![],
        coverage: vec![],
        dependencies: vec![],
    }
}
fn row(scope: &str, family: &str, role: &str, value: Value) -> FactRecord {
    FactRecord {
        reference: RecordRef {
            scope: scope.into(),
            definition: id(family),
            id: "same-local-id".into(),
        },
        roles: BTreeMap::from([(role.into(), value)]),
    }
}
fn open(path: &Path) -> FactStore {
    FactStore::open(&GraphSource::capture(path).unwrap())
        .unwrap()
        .unwrap()
}

#[test]
fn persisted_external_refs_require_exact_dependencies_and_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    base(&source, "source");
    let observation = definition("Observation", "name", ValueType::String, vec![]);
    let source_row = row(
        "source-snapshot",
        "Observation",
        "name",
        Value::String("retained evidence".into()),
    );
    FactWriter::write(
        &source,
        spec(
            &source,
            "source-snapshot",
            vec![FamilySpec {
                definition: observation.clone(),
                count: 1,
            }],
        ),
        [Ok(source_row.clone())],
    )
    .unwrap();
    let source_store = open(&source);
    let derived = dir.path().join("derived");
    base(&derived, "derived");
    let conclusion = definition(
        "Conclusion",
        "premise",
        ValueType::RecordRef {
            definition: id("Observation"),
        },
        vec![id("Observation")],
    );
    let mut derived_spec = spec(
        &derived,
        "derived-snapshot",
        vec![
            FamilySpec {
                definition: observation,
                count: 0,
            },
            FamilySpec {
                definition: conclusion,
                count: 1,
            },
        ],
    );
    derived_spec.dependencies.push(source_store.snapshot());
    let derived_row = row(
        "derived-snapshot",
        "Conclusion",
        "premise",
        Value::RecordRef(source_row.reference.clone()),
    );
    FactWriter::write_with_dependencies(
        &derived,
        derived_spec.clone(),
        [Ok(derived_row.clone())],
        &[&source_store],
    )
    .unwrap();
    let catalog: serde_json::Value =
        serde_json::from_slice(&std::fs::read(derived.join("graph.facts.catalog.json")).unwrap())
            .unwrap();
    assert_eq!(catalog["version"], 4);
    assert_eq!(
        catalog["spec"]["dependencies"],
        serde_json::to_value(&derived_spec.dependencies).unwrap()
    );
    let catalog: serde_json::Value =
        serde_json::from_slice(&std::fs::read(source.join("graph.facts.catalog.json")).unwrap())
            .unwrap();
    assert_eq!(catalog["version"], 4);
    assert!(catalog["spec"].get("dependencies").is_none());
    let derived_store = open(&derived);
    assert!(matches!(
        derived_store.scan(&id("Conclusion"), &mut |_| Ok(())),
        Err(FactError::Unsupported(_))
    ));
    assert!(federate(&[&derived_store], &()).is_err());
    let federation = federate(&[&derived_store, &source_store], &()).unwrap();
    let mut found = vec![];
    assert_eq!(
        federation
            .scan("derived-snapshot", &id("Conclusion"), &(), &mut |row| {
                found.push(row.clone());
                Ok(())
            })
            .unwrap(),
        1
    );
    assert_eq!(found, vec![derived_row]);
    let mut found = vec![];
    federation
        .scan("source-snapshot", &id("Observation"), &(), &mut |row| {
            found.push(row.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(found, vec![source_row.clone()]);
    let archive = dir.path().join("derived.graphite");
    graphite_storage::container::pack(&derived, &archive).unwrap();
    let packed = open(&archive);
    federate(&[&packed, &source_store], &())
        .unwrap()
        .validate_all(&())
        .unwrap();
    // Same scope and base do not authorize changed evidence content.
    let replacement = dir.path().join("replacement");
    base(&replacement, "source");
    let changed = row(
        "source-snapshot",
        "Observation",
        "name",
        Value::String("different evidence".into()),
    );
    FactWriter::write(&replacement, source_store.spec().clone(), [Ok(changed)]).unwrap();
    let replacement = open(&replacement);
    assert_eq!(
        source_store.snapshot().base_binding,
        replacement.snapshot().base_binding
    );
    assert!(matches!(
        federate(&[&derived_store, &replacement], &()),
        Err(FactError::Integrity(_))
    ));
    // Failed dependency validation rolls back all newly created fact files.
    let bad = dir.path().join("bad");
    base(&bad, "derived");
    assert!(FactWriter::write_with_dependencies(
        &bad,
        derived_spec,
        [Ok(row(
            "derived-snapshot",
            "Conclusion",
            "premise",
            Value::RecordRef(source_row.reference)
        ))],
        &[&replacement]
    )
    .is_err());
    assert!(!bad.join("graph.facts.catalog.json").exists());
    assert!(bad.join("graph.nodedata").exists());
}

#[test]
fn providing_a_snapshot_without_declaring_it_does_not_authorize_references() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    base(&source, "source");
    let observation = definition("Observation", "name", ValueType::String, vec![]);
    let target = row("source", "Observation", "name", Value::String("x".into()));
    FactWriter::write(
        &source,
        spec(
            &source,
            "source",
            vec![FamilySpec {
                definition: observation.clone(),
                count: 1,
            }],
        ),
        [Ok(target.clone())],
    )
    .unwrap();
    let source = open(&source);
    let output = dir.path().join("output");
    base(&output, "output");
    let conclusion = definition(
        "Conclusion",
        "premise",
        ValueType::RecordRef {
            definition: id("Observation"),
        },
        vec![id("Observation")],
    );
    let specification = spec(
        &output,
        "output",
        vec![
            FamilySpec {
                definition: observation,
                count: 0,
            },
            FamilySpec {
                definition: conclusion,
                count: 1,
            },
        ],
    );
    assert!(FactWriter::write_with_dependencies(
        &output,
        specification,
        [Ok(row(
            "output",
            "Conclusion",
            "premise",
            Value::RecordRef(target.reference)
        ))],
        &[&source]
    )
    .is_err());
    assert!(!output.join("graph.facts.catalog.json").exists());
    assert!(federate(&[&source], &|_, _| Err(FactError::Interrupted)).is_err());
    let scopes: BTreeSet<_> = source
        .spec()
        .dependencies
        .iter()
        .map(|dependency| &dependency.scope)
        .collect();
    assert!(scopes.is_empty());
}

fn family(definition: &Definition, count: u64) -> FamilySpec {
    FamilySpec {
        definition: definition.clone(),
        count,
    }
}
fn endpoint(path: &Path, scope: &str, definition: &Definition) -> (FactStore, FactRecord) {
    base(path, scope);
    let record = row(
        scope,
        &definition.id.name,
        "name",
        Value::String(scope.into()),
    );
    FactWriter::write(
        path,
        spec(path, scope, vec![family(definition, 1)]),
        [Ok(record.clone())],
    )
    .unwrap();
    (open(path), record)
}
fn premise(name: &str, target: &Definition) -> Definition {
    definition(
        name,
        "premise",
        ValueType::RecordRef {
            definition: target.id.clone(),
        },
        vec![target.id.clone()],
    )
}

#[test]
fn unrelated_conflicting_and_corrupt_sources_do_not_participate_in_a_selected_closure() {
    let tmp = tempfile::tempdir().unwrap();
    let observation = definition("Observation", "name", ValueType::String, vec![]);
    let (b, evidence) = endpoint(&tmp.path().join("b"), "B", &observation);
    let conclusion = premise("Conclusion", &observation);
    let a = tmp.path().join("a");
    base(&a, "A");
    let mut a_spec = spec(
        &a,
        "A",
        vec![family(&observation, 0), family(&conclusion, 1)],
    );
    a_spec.dependencies.push(b.snapshot());
    let record = row(
        "A",
        "Conclusion",
        "premise",
        Value::RecordRef(evidence.reference),
    );
    FactWriter::write_with_dependencies(&a, a_spec, [Ok(record.clone())], &[&b]).unwrap();
    let a = open(&a);
    let mut conflict = observation.clone();
    conflict.meaning = "Incompatible meaning".into();
    let (c, _) = endpoint(&tmp.path().join("c"), "C", &conflict);
    // D has the same definition as B. Its corruption must still be detected when
    // D is the selected source even after A completed successfully.
    let d_path = tmp.path().join("d");
    let (d, _) = endpoint(&d_path, "D", &observation);
    std::fs::write(d_path.join("graph.facts.00000000"), b"corrupt").unwrap();
    let fed = federate(&[&d, &a, &c, &b], &()).unwrap();
    let mut rows = Vec::new();
    assert_eq!(
        fed.scan("A", &id("Conclusion"), &(), &mut |r| {
            rows.push(r.clone());
            Ok(())
        })
        .unwrap(),
        1
    );
    assert_eq!(rows, [record]);
    assert!(fed
        .scan("D", &id("Observation"), &(), &mut |_| panic!(
            "unverified D row"
        ))
        .is_err());
}

#[test]
fn direct_reference_authority_is_not_inherited_through_a_dependency_chain() {
    let tmp = tempfile::tempdir().unwrap();
    let evidence = definition("Evidence", "name", ValueType::String, vec![]);
    let (c, c_row) = endpoint(&tmp.path().join("c"), "C", &evidence);
    let b_path = tmp.path().join("b");
    base(&b_path, "B");
    let intermediate = premise("Intermediate", &evidence);
    let mut b_spec = spec(
        &b_path,
        "B",
        vec![family(&evidence, 0), family(&intermediate, 1)],
    );
    b_spec.dependencies.push(c.snapshot());
    let b_row = row(
        "B",
        "Intermediate",
        "premise",
        Value::RecordRef(c_row.reference.clone()),
    );
    FactWriter::write_with_dependencies(&b_path, b_spec, [Ok(b_row.clone())], &[&c]).unwrap();
    let b = open(&b_path);
    let path = tmp.path().join("a");
    base(&path, "A");
    let direct = premise("Direct", &evidence);
    let mut a_spec = spec(&path, "A", vec![family(&direct, 1), family(&evidence, 0)]);
    a_spec.dependencies.push(b.snapshot());
    let row_c = row("A", "Direct", "premise", Value::RecordRef(c_row.reference));
    assert!(FactWriter::write_with_dependencies(
        &path,
        a_spec.clone(),
        [Ok(row_c.clone())],
        &[&b, &c]
    )
    .is_err());
    assert!(!path.join("graph.facts.catalog.json").exists());
    a_spec.dependencies.push(c.snapshot());
    FactWriter::write_with_dependencies(&path, a_spec, [Ok(row_c)], &[&b, &c]).unwrap();
    let direct_store = open(&path);
    federate(&[&direct_store, &b, &c], &())
        .unwrap()
        .validate_all(&())
        .unwrap();

    let path = tmp.path().join("indirect");
    base(&path, "A-via-B");
    let indirect = premise("Indirect", &intermediate);
    let mut via_b = spec(
        &path,
        "A-via-B",
        vec![
            family(&evidence, 0),
            family(&intermediate, 0),
            family(&indirect, 1),
        ],
    );
    via_b.dependencies.push(b.snapshot());
    let row_b = row(
        "A-via-B",
        "Indirect",
        "premise",
        Value::RecordRef(b_row.reference),
    );
    FactWriter::write_with_dependencies(&path, via_b, [Ok(row_b.clone())], &[&b, &c]).unwrap();
    let indirect_store = open(&path);
    let fed = federate(&[&b, &c, &indirect_store], &()).unwrap();
    assert_eq!(
        fed.scan("A-via-B", &id("Indirect"), &(), &mut |r| {
            assert_eq!(r, &row_b);
            Ok(())
        })
        .unwrap(),
        1
    );
}

#[test]
fn foreign_legacy_nodes_require_the_exact_authorized_base_and_physical_membership() {
    use graphite_schema::NodeRef;
    let tmp = tempfile::tempdir().unwrap();
    let evidence = definition("Observation", "name", ValueType::String, vec![]);
    let (b, _) = endpoint(&tmp.path().join("b"), "B", &evidence);
    let (c, _) = endpoint(&tmp.path().join("c"), "C", &evidence);
    let path = tmp.path().join("a");
    base(&path, "A");
    let link = definition("CodeSite", "node", ValueType::NodeRef, vec![]);
    let mut specification = spec(&path, "A", vec![family(&link, 1)]);
    specification.dependencies.push(b.snapshot());
    let target = |scope: &str, id| {
        row(
            "A",
            "CodeSite",
            "node",
            Value::NodeRef(NodeRef {
                scope: scope.into(),
                id,
            }),
        )
    };
    for bad in [
        target("B", 0),
        target(&c.spec().base_binding, 0),
        target(&b.spec().base_binding, 7),
    ] {
        assert!(FactWriter::write_with_dependencies(
            &path,
            specification.clone(),
            [Ok(bad)],
            &[&b, &c]
        )
        .is_err());
        assert!(!path.join("graph.facts.00000000").exists());
    }
    let valid = target(&b.spec().base_binding, 0);
    FactWriter::write_with_dependencies(&path, specification, [Ok(valid.clone())], &[&b]).unwrap();
    let a = open(&path);
    let fed = federate(&[&a, &b], &()).unwrap();
    let visits = std::cell::Cell::new(0);
    let stop_after_visit = |_, _| {
        if visits.get() > 0 {
            Err(FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        fed.scan("A", &id("CodeSite"), &stop_after_visit, &mut |_| {
            visits.set(visits.get() + 1);
            Ok(())
        }),
        Err(FactError::Interrupted)
    ));
    assert_eq!(visits.get(), 1);
    let stop_at_read = |_, bytes| {
        if bytes > 0 {
            Err(FactError::Interrupted)
        } else {
            Ok(())
        }
    };
    assert!(matches!(
        fed.scan("A", &id("CodeSite"), &stop_at_read, &mut |_| panic!(
            "interrupted before verified row"
        )),
        Err(FactError::Interrupted)
    ));
    assert_eq!(
        fed.scan("A", &id("CodeSite"), &(), &mut |r| {
            assert_eq!(r, &valid);
            Ok(())
        })
        .unwrap(),
        1
    );
}

#[test]
fn controlled_write_cancels_during_final_validation_and_rolls_back_for_retry() {
    use std::cell::Cell;
    let tmp = tempfile::tempdir().unwrap();
    let source_path = tmp.path().join("source");
    base(&source_path, "source");
    let observed = definition("Observation", "name", ValueType::String, vec![]);
    let source_row = row(
        "source",
        "Observation",
        "name",
        Value::String("evidence".into()),
    );
    FactWriter::write(
        &source_path,
        spec(
            &source_path,
            "source",
            vec![FamilySpec {
                definition: observed.clone(),
                count: 1,
            }],
        ),
        [Ok(source_row.clone())],
    )
    .unwrap();
    let source = open(&source_path);
    for dependent in [false, true] {
        let measured = tmp.path().join(format!("measured-{dependent}"));
        let interrupted = tmp.path().join(format!("interrupted-{dependent}"));
        base(&measured, "same output base");
        base(&interrupted, "same output base");
        let (families, record) = if dependent {
            let conclusion = definition(
                "Conclusion",
                "premise",
                ValueType::RecordRef {
                    definition: id("Observation"),
                },
                vec![id("Observation")],
            );
            (
                vec![
                    FamilySpec {
                        definition: observed.clone(),
                        count: 0,
                    },
                    FamilySpec {
                        definition: conclusion,
                        count: 1,
                    },
                ],
                row(
                    "output",
                    "Conclusion",
                    "premise",
                    Value::RecordRef(source_row.reference.clone()),
                ),
            )
        } else {
            (
                vec![FamilySpec {
                    definition: observed.clone(),
                    count: 1,
                }],
                row(
                    "output",
                    "Observation",
                    "name",
                    Value::String("local".into()),
                ),
            )
        };
        let mut specification = spec(&measured, "output", families);
        let dependencies = if dependent { vec![&source] } else { vec![] };
        if dependent {
            specification.dependencies.push(source.snapshot());
        }
        FactWriter::write_with_dependencies_controlled(
            &measured,
            specification.clone(),
            [Ok(record.clone())],
            &dependencies,
            &(),
        )
        .unwrap();
        let validation_started = Cell::new(false);
        let binding =
            FactStore::base_binding(&GraphSource::capture(&interrupted).unwrap()).unwrap();
        let error = FactWriter::write_with_dependencies_controlled(
            &interrupted,
            specification.clone(),
            [Ok(record.clone())],
            &dependencies,
            &|work, bytes| {
                // The four-byte frame-prefix read belongs to final payload validation,
                // after the catalogue and seal have been written. Do not calibrate a
                // checkpoint ordinal across runs: randomized key-index collisions and
                // dependency caches legitimately change the amount of work performed.
                if work == 1 && bytes == 4 {
                    assert!(interrupted
                        .join(graphite_storage::facts::CATALOG_NAME)
                        .is_file());
                    assert!(interrupted
                        .join(graphite_storage::facts::SEAL_NAME)
                        .is_file());
                    validation_started.set(true);
                    Err(FactError::Interrupted)
                } else {
                    Ok(())
                }
            },
        )
        .unwrap_err();
        assert!(matches!(error, FactError::Interrupted));
        assert!(validation_started.get());
        assert!(!std::fs::read_dir(&interrupted).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("graph.facts.")));
        assert_eq!(
            FactStore::base_binding(&GraphSource::capture(&interrupted).unwrap()).unwrap(),
            binding
        );
        FactWriter::write_with_dependencies_controlled(
            &interrupted,
            specification,
            [Ok(record)],
            &dependencies,
            &(),
        )
        .unwrap();
        assert_eq!(open(&interrupted).snapshot(), open(&measured).snapshot());
    }
}

#[test]
fn published_plan_parameters_require_real_nodes_and_records_in_direct_snapshots() {
    use graphite_schema::{projection::PublishedProjection, NodeRef, TreeToken};
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    base(&source, "source");
    let occurrence = definition("Occurrence", "label", ValueType::String, vec![]);
    let source_row = row("source", "Occurrence", "label", Value::String("one".into()));
    FactWriter::write(
        &source,
        spec(
            &source,
            "source",
            vec![FamilySpec {
                definition: occurrence,
                count: 1,
            }],
        ),
        [Ok(source_row.clone())],
    )
    .unwrap();
    let upstream = open(&source);
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../schema/tests/fixtures/projection_v1.json"
    ))
    .unwrap();
    for (name, node, record, declare, valid) in [
        ("ok", 0, "same-local-id", true, true),
        ("missing-node", 777, "same-local-id", true, false),
        ("missing-record", 0, "missing", true, false),
        ("not-authorized", 0, "same-local-id", false, false),
    ] {
        let dir = tmp.path().join(name);
        base(&dir, name);
        let mut output = spec(&dir, name, vec![]);
        let mut projection: PublishedProjection =
            serde_json::from_value(fixture["future"].clone()).unwrap();
        let node = Value::NodeRef(NodeRef {
            scope: upstream.spec().base_binding.clone(),
            id: node,
        });
        let record = Value::RecordRef(RecordRef {
            id: record.into(),
            ..source_row.reference.clone()
        });
        let params = Value::ListTree(vec![TreeToken::Leaf {
            variant: "nested".into(),
            value: Value::List(vec![node, record]),
        }]);
        projection.bindings[0].plan.parameters = params;
        output.projections.push(projection.clone());
        if declare {
            output.dependencies.push(upstream.snapshot());
        }
        let result = FactWriter::write_with_dependencies(&dir, output, [], &[&upstream]);
        if valid {
            result.unwrap();
            let stored = open(&dir);
            let federation = federate(&[&upstream, &stored], &()).unwrap();
            federation
                .validate_projection(name, &projection.id, &())
                .unwrap();
            assert_eq!(stored.spec().projections, [projection]);
            federation.validate_all(&()).unwrap();
        } else {
            assert!(result.is_err(), "{name}");
            assert!(!std::fs::read_dir(&dir).unwrap().any(|item| item
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("graph.facts.")));
        }
    }
}
