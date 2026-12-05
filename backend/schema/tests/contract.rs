use graphite_schema::*;
use std::collections::{BTreeMap, BTreeSet};

fn id(name: &str) -> DefinitionId {
    DefinitionId {
        namespace: "graphite.test".into(),
        name: name.into(),
        version: "1".into(),
    }
}

fn def(name: &str, roles: &[(&str, ValueType, bool)]) -> Definition {
    Definition {
        id: id(name),
        meaning: format!("Test meaning of {name}"),
        roles: roles
            .iter()
            .map(|(key, ty, required)| {
                (
                    (*key).into(),
                    Role {
                        value_type: ty.clone(),
                        required: *required,
                    },
                )
            })
            .collect(),
        identity: vec![],
        dependencies: BTreeSet::new(),
    }
}

fn record(name: &str, roles: &[(&str, Value)]) -> FactRecord {
    FactRecord {
        reference: RecordRef {
            scope: "snapshot-A".into(),
            definition: id(name),
            id: "7".into(),
        },
        roles: roles
            .iter()
            .map(|(name, v)| ((*name).into(), v.clone()))
            .collect(),
    }
}

#[test]
fn scalar_wire_preserves_bits_and_rejects_unknown_or_ambiguous_values() {
    let input = record(
        "fields",
        &[
            ("integer", Value::I64(i64::MIN)),
            ("unsigned", Value::U64(u64::MAX)),
            ("z", Value::F32((-0.0_f32).to_bits())),
            ("nan", Value::F64(0x7ff8_0000_0000_0001)),
        ],
    );
    let wire = encode_record(&input).unwrap();
    let text = std::str::from_utf8(&wire).unwrap();
    for expected in [
        "\"-9223372036854775808\"",
        "\"18446744073709551615\"",
        "\"80000000\"",
        "\"7ff8000000000001\"",
    ] {
        assert!(text.contains(expected));
    }
    assert_eq!(decode_record(&wire).unwrap(), input);
    for bad in [
        r#"{"kind":"i64","value":42}"#,
        r#"{"kind":"i64","value":"01"}"#,
        r#"{"kind":"f64","value":"0"}"#,
        r#"{"kind":"future","value":1}"#,
        r#"{"kind":"record","value":{"x":{"kind":"null"},"x":{"kind":"i32","value":0}}}"#,
    ] {
        assert!(decode_item::<Value>(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(decode_item::<Value>(b"null").is_err());
}

#[test]
fn scopes_are_resolved_and_unknown_external_refs_are_rejected() {
    let target = def("target", &[]);
    let reference_type = ValueType::RecordRef {
        definition: target.id.clone(),
    };
    let mut request = def(
        "request",
        &[
            ("site", ValueType::NodeRef, true),
            (
                "args",
                ValueType::List {
                    element: Box::new(reference_type),
                    ordered: true,
                    allow_duplicates: true,
                },
                true,
            ),
        ],
    );
    assert!(Registry::new([target.clone(), request.clone()]).is_err());
    request.dependencies.insert(target.id.clone());
    let registry = Registry::new([request, target]).unwrap();
    let target_record = record("target", &[]);
    let reference = Value::RecordRef(target_record.reference.clone());
    let mut row = record(
        "request",
        &[
            (
                "site",
                Value::NodeRef(NodeRef {
                    scope: "snapshot-A".into(),
                    id: 7,
                }),
            ),
            ("args", Value::List(vec![reference.clone(), reference])),
        ],
    );
    struct Resolve(RecordRef);
    impl ReferenceResolver for Resolve {
        fn has_record(&self, reference: &RecordRef) -> bool {
            reference == &self.0
        }
        fn has_node(&self, scope: &str, id: u32) -> bool {
            scope == "snapshot-A" && id == 7
        }
    }
    let source = Resolve(target_record.reference);
    registry.validate_record(&row, &source).unwrap();
    row.roles.insert(
        "site".into(),
        Value::NodeRef(NodeRef {
            scope: "snapshot-B".into(),
            id: 7,
        }),
    );
    registry.validate_structure(&row).unwrap();
    assert!(matches!(
        registry.validate_record(&row, &source),
        Err(SchemaError::MissingReference(_))
    ));
    if let Some(Value::List(args)) = row.roles.get_mut("args") {
        if let Value::RecordRef(r) = &mut args[1] {
            r.scope = "snapshot-B".into();
        }
    }
    row.roles.insert(
        "site".into(),
        Value::NodeRef(NodeRef {
            scope: "snapshot-A".into(),
            id: 7,
        }),
    );
    assert!(matches!(
        registry.validate_record(&row, &source),
        Err(SchemaError::MissingReference(_))
    ));
}

#[test]
fn closed_structure_distinguishes_absence_null_empty_and_wrong_grammar() {
    let registry = Registry::new([def(
        "case",
        &[
            (
                "attributes",
                ValueType::List {
                    element: Box::new(ValueType::String),
                    ordered: true,
                    allow_duplicates: false,
                },
                true,
            ),
            (
                "field",
                ValueType::Nullable {
                    inner: Box::new(ValueType::Opaque {
                        grammar: "jvm-descriptor".into(),
                    }),
                },
                false,
            ),
        ],
    )])
    .unwrap();
    let mut row = record("case", &[("attributes", Value::List(vec![]))]);
    registry.validate_structure(&row).unwrap();
    row.roles.insert("field".into(), Value::Null);
    registry.validate_structure(&row).unwrap();
    row.roles.insert(
        "field".into(),
        Value::Opaque(OpaqueValue {
            grammar: "other".into(),
            text: "I".into(),
        }),
    );
    assert!(registry.validate_structure(&row).is_err());
    row.roles.remove("field");
    row.roles.insert("future".into(), Value::Null);
    assert!(registry.validate_structure(&row).is_err());
    row.roles.clear();
    assert!(registry.validate_structure(&row).is_err());
    row.roles.insert("attributes".into(), Value::Null);
    assert!(registry.validate_structure(&row).is_err());
}

#[test]
fn declared_order_and_multiplicity_control_key_equality_without_mutating_the_record() {
    let bag = ValueType::List {
        element: Box::new(ValueType::I32),
        ordered: false,
        allow_duplicates: true,
    };
    let mut grouped = def(
        "group",
        &[
            ("bag", bag.clone(), true),
            (
                "groups",
                ValueType::List {
                    element: Box::new(bag),
                    ordered: true,
                    allow_duplicates: false,
                },
                false,
            ),
        ],
    );
    grouped.identity = vec!["bag".into()];
    let registry = Registry::new([grouped]).unwrap();
    let a = Value::List(vec![Value::I32(2), Value::I32(1), Value::I32(1)]);
    let b = Value::List(vec![Value::I32(1), Value::I32(2), Value::I32(1)]);
    let first = record("group", &[("bag", a.clone())]);
    let mut second = record("group", &[("bag", b.clone())]);
    assert_eq!(
        registry.identity_values(&first).unwrap(),
        registry.identity_values(&second).unwrap()
    );
    second
        .roles
        .insert("groups".into(), Value::List(vec![a, b]));
    assert!(registry.validate_structure(&second).is_err());
    assert_eq!(
        first.roles["bag"],
        Value::List(vec![Value::I32(2), Value::I32(1), Value::I32(1)])
    );
}

#[test]
fn composition_checks_selected_transitive_definitions_and_not_unrelated_conflicts() {
    let stable = def("stable", &[]);
    let mut core = def("core", &[]);
    let mut middle = def("middle", &[]);
    middle.dependencies.insert(core.id.clone());
    let mut top = def("top", &[]);
    top.dependencies.insert(middle.id.clone());
    let left = Registry::new([stable.clone(), core.clone(), middle.clone(), top.clone()]).unwrap();
    core.meaning = "a different claim".into();
    let right = Registry::new([core.clone(), stable.clone()]).unwrap();
    let common = Registry::compose(&[&left, &right], &[stable.id]).unwrap();
    assert_eq!(common.definitions().len(), 1);
    assert!(
        matches!(Registry::compose(&[&left,&right], &[top.id.clone()]),Err(SchemaError::Conflict(id)) if id == core.id)
    );
    assert!(
        matches!(Registry::new([top]),Err(SchemaError::MissingDefinition(id)) if id == middle.id)
    );
}

#[test]
fn missing_claim_status_is_unknown_and_partial_coverage_can_have_zero_observations() {
    let registry = Registry::new([def("case", &[])]).unwrap();
    let mut claim = CoverageClaim {
        scope: "A".into(),
        definition: id("case"),
        domain: "all classes".into(),
        conditions: BTreeMap::new(),
        coverage: Coverage::Complete,
    };
    let mut encoded = serde_json::to_value(&claim).unwrap();
    encoded.as_object_mut().unwrap().remove("coverage");
    assert_eq!(
        serde_json::from_value::<CoverageClaim>(encoded)
            .unwrap()
            .coverage,
        Coverage::Unknown
    );
    claim.coverage = Coverage::Partial { gaps: vec![] };
    assert!(claim.validate(&registry).is_err());
    claim.coverage = Coverage::Partial {
        gaps: vec!["class B was skipped".into()],
    };
    claim.validate(&registry).unwrap();
}

#[test]
fn nesting_and_large_wire_inputs_are_bounded_before_materialization() {
    assert!(matches!(
        decode_record(&vec![b' '; MAX_WIRE_BYTES + 1]),
        Err(SchemaError::Limit(_))
    ));
    let wire = format!("{}0{}", "[".repeat(500), "]".repeat(500));
    assert!(matches!(
        decode_item::<Value>(wire.as_bytes()),
        Err(SchemaError::Limit(_))
    ));
    let mut ty = ValueType::String;
    for _ in 0..40 {
        ty = ValueType::List {
            element: Box::new(ty),
            ordered: true,
            allow_duplicates: true,
        };
    }
    assert!(matches!(
        Registry::new([def("too-deep", &[("data", ty, true)])]),
        Err(SchemaError::Limit(_))
    ));
}

#[test]
fn definition_semantics_and_role_maps_never_use_last_writer_wins() {
    let role = r#"{"value_type":{"kind":"i32"},"required":true}"#;
    let wire = format!(
        r#"{{"id":{{"namespace":"example","name":"test","version":"1"}},"meaning":"an occurrence","roles":{{"x":{role},"x":{role}}},"dependencies":[],"identity":[]}}"#
    );
    assert!(decode_item::<Definition>(wire.as_bytes()).is_err());
    let original = def("site", &[("column", ValueType::I32, false)]);
    let mut wrong_width = original.clone();
    wrong_width.roles.get_mut("column").unwrap().value_type = ValueType::I64;
    assert!(
        matches!(Registry::new([original.clone(),wrong_width]),Err(SchemaError::Conflict(conflict)) if conflict == original.id)
    );
    let registry = Registry::new([original]).unwrap();
    assert!(registry
        .validate_structure(&record("site", &[("column", Value::I64(1))]))
        .is_err());
}

#[test]
fn ordered_key_compares_positions_and_unordered_key_preserves_counts() {
    let mut roles = def(
        "ordered",
        &[(
            "items",
            ValueType::List {
                element: Box::new(ValueType::String),
                ordered: true,
                allow_duplicates: true,
            },
            true,
        )],
    );
    roles.identity = vec!["items".into()];
    let mut bag = roles.clone();
    bag.id = id("bag");
    if let ValueType::List { ordered, .. } = &mut bag.roles.get_mut("items").unwrap().value_type {
        *ordered = false;
    }
    let registry = Registry::new([roles, bag]).unwrap();
    let list = |name, keys: &[&str]| {
        record(
            name,
            &[(
                "items",
                Value::List(keys.iter().map(|s| Value::String((*s).into())).collect()),
            )],
        )
    };
    let key = |name, keys: &[&str]| {
        registry
            .identity_values(&list(name, keys))
            .unwrap()
            .unwrap()
    };
    assert_ne!(key("ordered", &["a", "b"]), key("ordered", &["b", "a"]));
    assert_eq!(
        key("bag", &["b", "a", "b"]),
        vec![Value::List(vec![
            Value::String("a".into()),
            Value::String("b".into()),
            Value::String("b".into())
        ])]
    );
    assert_ne!(key("bag", &["b", "a"]), key("bag", &["a", "b", "b"]));
}

#[test]
fn encoder_limits_total_output_without_quietly_dropping_the_large_value() {
    let text = "x".repeat(MAX_WIRE_BYTES / 2);
    let row = record(
        "case",
        &[
            ("first", Value::String(text.clone())),
            ("second", Value::String(text)),
        ],
    );
    assert!(encode_record(&row).is_err());
}

#[test]
fn unknown_semantic_fields_cannot_hide_a_definition_conflict() {
    assert!(decode_item::<ValueType>(br#"{"kind":"i32","unit":"seconds"}"#).is_err());
    assert!(decode_item::<Coverage>(br#"{"kind":"complete","exceptions":["skipped"]}"#).is_err());
}

#[test]
fn provenance_options_preserve_unknown_vs_empty_and_reject_conflicting_duplicates() {
    let absent: RunProvenance = decode_item(b"{}").unwrap();
    let unknown: RunProvenance = decode_item(br#"{"options":null}"#).unwrap();
    let empty: RunProvenance = decode_item(br#"{"options":{}}"#).unwrap();
    assert_eq!(absent.options, None);
    assert_eq!(unknown.options, None);
    assert_eq!(empty.options, Some(BTreeMap::new()));
    assert!(decode_item::<RunProvenance>(
        br#"{"options":{"classpath":"first","classpath":"second"}}"#
    )
    .is_err());
}

#[test]
fn selection_distinguishes_missing_null_empty_and_preserves_identity() {
    let registry = Registry::new([def(
        "selection",
        &[
            (
                "optional",
                ValueType::Nullable {
                    inner: Box::new(ValueType::String),
                },
                false,
            ),
            ("name", ValueType::String, true),
        ],
    )])
    .unwrap();
    let absent = record(
        "selection",
        &[("name", Value::String("declaration".into()))],
    );
    let mut null = absent.clone();
    null.roles.insert("optional".into(), Value::Null);
    let mut empty = absent.clone();
    empty
        .roles
        .insert("optional".into(), Value::String(String::new()));
    for (predicate, expected) in [
        (
            Predicate::Absent {
                role: "optional".into(),
            },
            [true, false, false],
        ),
        (
            Predicate::Present {
                role: "optional".into(),
            },
            [false, true, true],
        ),
        (
            Predicate::Equals {
                role: "optional".into(),
                value: Value::Null,
            },
            [false, true, false],
        ),
        (
            Predicate::Equals {
                role: "optional".into(),
                value: Value::String(String::new()),
            },
            [false, false, true],
        ),
    ] {
        let compiled = compile_selection(
            &registry,
            Selection {
                definition: id("selection"),
                roles: vec!["name".into()],
                predicates: vec![predicate],
            },
        )
        .unwrap();
        for (input, matched) in [&absent, &null, &empty].into_iter().zip(expected) {
            let result = compiled.select(input).unwrap();
            assert_eq!(result.is_some(), matched);
            if let Some(projected) = result {
                assert_eq!(projected.reference, input.reference);
                assert_eq!(projected.roles, absent.roles);
            }
        }
    }
}

#[test]
fn selection_checks_types_before_scanning_and_invalid_records_before_filtering() {
    let registry = Registry::new([def("selection", &[("integer", ValueType::I64, true)])]).unwrap();
    let selection = |predicate| Selection {
        definition: id("selection"),
        roles: vec![],
        predicates: vec![predicate],
    };
    assert!(compile_selection(
        &registry,
        selection(Predicate::Equals {
            role: "integer".into(),
            value: Value::U64(1),
        })
    )
    .is_err());
    assert!(compile_selection(
        &registry,
        selection(Predicate::Absent {
            role: "typo".into()
        })
    )
    .is_err());
    let compiled = compile_selection(
        &registry,
        selection(Predicate::Equals {
            role: "integer".into(),
            value: Value::I64(99),
        }),
    )
    .unwrap();
    assert!(compiled
        .select(&record("selection", &[("integer", Value::I32(1))]))
        .is_err());
    assert!(compiled.select(&record("selection", &[])).is_err());
    assert!(compiled
        .select(&record("other", &[("integer", Value::I64(1))]))
        .is_err());
    assert_eq!(
        compiled
            .select(&record("selection", &[("integer", Value::I64(1))]))
            .unwrap(),
        None
    );
    assert!(decode_item::<Predicate>(br#"{"op":"unknown","role":"integer"}"#).is_err());
}

#[test]
fn selection_uses_declared_collection_semantics_and_exact_reference_scopes() {
    let registry = Registry::new([def(
        "selection",
        &[
            (
                "members",
                ValueType::List {
                    element: Box::new(ValueType::I32),
                    ordered: false,
                    allow_duplicates: true,
                },
                true,
            ),
            ("node", ValueType::NodeRef, true),
        ],
    )])
    .unwrap();
    let members = Value::List(vec![Value::I32(1), Value::I32(2), Value::I32(1)]);
    let node = Value::NodeRef(NodeRef {
        scope: "base-A".into(),
        id: 7,
    });
    let compiled = compile_selection(
        &registry,
        Selection {
            definition: id("selection"),
            roles: vec![],
            predicates: vec![
                Predicate::Equals {
                    role: "members".into(),
                    value: members,
                },
                Predicate::Equals {
                    role: "node".into(),
                    value: node.clone(),
                },
            ],
        },
    )
    .unwrap();
    let input = record(
        "selection",
        &[
            (
                "members",
                Value::List(vec![Value::I32(2), Value::I32(1), Value::I32(1)]),
            ),
            ("node", node),
        ],
    );
    assert_eq!(compiled.select(&input).unwrap(), Some(input.clone()));
    let mut different = input.clone();
    different.roles.insert(
        "members".into(),
        Value::List(vec![Value::I32(2), Value::I32(1)]),
    );
    assert_eq!(compiled.select(&different).unwrap(), None);
    different = input;
    different.roles.insert(
        "node".into(),
        Value::NodeRef(NodeRef {
            scope: "base-B".into(),
            id: 7,
        }),
    );
    assert_eq!(compiled.select(&different).unwrap(), None);
}
