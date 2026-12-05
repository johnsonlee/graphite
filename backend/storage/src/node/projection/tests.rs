//! Projection expectations independent of both the field catalogue and generated Rust dispatch.
use super::*;

struct Context {
    version: u8,
    metadata: (Option<i32>, Option<NodeId>),
}

impl ProjectionContext for Context {
    fn scope(&self) -> &str {
        "snapshot"
    }
    fn base_binding(&self) -> &str {
        "bound-legacy-ids"
    }
    fn node_version(&self) -> u8 {
        self.version
    }
    fn string(&self, id: StrId) -> Result<&str, FactError> {
        ["a", "b", "c", ""]
            .get(id as usize)
            .copied()
            .ok_or_else(|| FactError::Integrity("bad string ID".into()))
    }
    fn require_node(&self, id: NodeId) -> Result<(), FactError> {
        if [7, 8, 42].contains(&id) {
            Ok(())
        } else {
            Err(FactError::Integrity("missing node".into()))
        }
    }
    fn call_site_metadata(&self, _: NodeId) -> Result<(Option<i32>, Option<NodeId>), FactError> {
        Ok(self.metadata)
    }
}

fn s(value: &str) -> Value {
    Value::String(value.into())
}
fn reference(id: u32) -> Value {
    Value::NodeRef(NodeRef {
        scope: "bound-legacy-ids".into(),
        id,
    })
}
fn leaf(name: &str, value: Value) -> TreeToken {
    TreeToken::Leaf {
        variant: name.into(),
        value,
    }
}

pub(crate) fn check_fixture_record(node: &Node, tag: u8, version: u8) {
    let ctx = Context {
        version,
        metadata: (Some(-2), Some(8)),
    };
    let projected = project(node, &ctx).unwrap();
    let d = &projected.reference.definition;
    assert_eq!(
        (d.namespace.as_str(), d.name.as_str(), d.version.as_str()),
        ("graphite.legacy.node", node.type_name(), "1")
    );
    assert_eq!(projected.reference.scope, "snapshot");
    assert_eq!(projected.reference.id, "42");
    let method = || {
        named([
            ("declaring_class", s("a")),
            ("name", s("b")),
            ("parameter_types", Value::List(vec![s("c")])),
            ("return_type", s("a")),
        ])
    };
    let expected = match tag {
        0 => vec![("value", Value::I32(-2))],
        1 => vec![("value", s("c"))],
        2 => vec![("value", Value::I64(-2))],
        3 => vec![("value", Value::F32(0x3fc00000))],
        4 => vec![("value", Value::F64(0x3ff8000000000000))],
        5 => vec![("value", Value::Bool(true))],
        6 => vec![("value", Value::Null)],
        7 => vec![
            ("enum_type", s("a")),
            ("enum_name", s("b")),
            (
                "constructor_arguments",
                Value::List(vec![
                    Value::ListTree(vec![leaf("null", Value::Null)]),
                    Value::ListTree(vec![
                        TreeToken::BeginList,
                        leaf("string", s("c")),
                        TreeToken::EndList,
                    ]),
                ]),
            ),
        ],
        8 => vec![("name", s("b")), ("type", s("c")), ("method", method())],
        9 => vec![
            (
                "descriptor",
                named([
                    ("declaring_class", s("a")),
                    ("name", s("b")),
                    ("type", s("c")),
                ]),
            ),
            ("is_static", Value::Bool(true)),
        ],
        10 => vec![
            ("index", Value::I32(3)),
            ("type", s("c")),
            ("method", method()),
        ],
        11 => vec![("method", method()), ("actual_type", s("c"))],
        12 => vec![
            ("caller", method()),
            (
                "callee",
                named([
                    ("declaring_class", s("a")),
                    ("name", s("b")),
                    ("parameter_types", Value::List(vec![])),
                    ("return_type", s("c")),
                ]),
            ),
            ("receiver", reference(7)),
            ("arguments", Value::List(vec![reference(7), reference(8)])),
            ("ordinal", Value::I32(-2)),
            ("origin", reference(8)),
        ],
        13 => {
            let tokens = match version {
                1 => vec![leaf("string", s("a"))],
                2 => vec![
                    TreeToken::BeginList,
                    leaf("null", Value::Null),
                    leaf("string", s("b")),
                    TreeToken::EndList,
                ],
                _ => vec![leaf(
                    "enum",
                    named([("enum_class", s("a")), ("enum_name", s("b"))]),
                )],
            };
            vec![
                ("name", s("a")),
                ("class_name", s("b")),
                ("member_name", s("c")),
                (
                    "attributes",
                    Value::List(vec![named([
                        ("key", s("c")),
                        ("value", Value::ListTree(tokens)),
                    ])]),
                ),
            ]
        }
        14 => vec![
            ("path", s("a")),
            ("key", s("b")),
            ("value", Value::ListTree(vec![leaf("null", Value::Null)])),
            ("format", s("c")),
        ],
        15 => vec![
            ("path", s("a")),
            ("source", s("b")),
            ("format", s("c")),
            ("profile", s("b")),
        ],
        16 => vec![("descriptor", s("c"))],
        _ => unreachable!(),
    };
    let mut roles = BTreeMap::from([("source_node".to_owned(), reference(42))]);
    roles.extend(expected.into_iter().map(|(k, v)| (k.to_owned(), v)));
    assert_eq!(projected.roles, roles);
    let wire = graphite_schema::encode_record(&projected).unwrap();
    assert_eq!(graphite_schema::decode_record(&wire).unwrap(), projected);
}

#[test]
fn bad_references_and_inconsistent_sidecars_fail_and_legacy_annotation_null_is_versioned() {
    let mut cx = Context {
        version: 1,
        metadata: (None, None),
    };
    assert!(project(
        &Node {
            id: 42,
            kind: NodeKind::StringConstant(4)
        },
        &cx
    )
    .is_err());
    let empty = Node {
        id: 42,
        kind: NodeKind::Annotation {
            name: 0,
            class_name: 1,
            member_name: 2,
            values: vec![(2, AnyValue::Str(3))],
        },
    };
    for (v, expected) in [(1, leaf("null", Value::Null)), (2, leaf("string", s("")))] {
        cx.version = v;
        let record = project(&empty, &cx).unwrap();
        assert_eq!(
            record.roles["attributes"],
            Value::List(vec![named([
                ("key", s("c")),
                ("value", Value::ListTree(vec![expected]))
            ])])
        );
    }
    let m = MethodDesc {
        declaring_class: 0,
        name: 1,
        parameter_types: vec![],
        return_type: 2,
    };
    let call = |receiver| Node {
        id: 42,
        kind: NodeKind::CallSite {
            caller: m.clone(),
            callee: m.clone(),
            line: Some(0),
            receiver,
            arguments: vec![7, 7],
            ordinal: None,
        },
    };
    let row = project(&call(None), &cx).unwrap();
    for absent in ["ordinal", "origin", "receiver"] {
        assert!(!row.roles.contains_key(absent));
    }
    assert_eq!(
        row.roles["arguments"],
        Value::List(vec![reference(7), reference(7)])
    );
    assert!(project(&call(Some(9)), &cx).is_err());
    cx.metadata = (None, Some(8));
    assert!(project(&call(None), &cx).is_err());
    cx.metadata = (Some(-1), Some(9));
    assert!(project(&call(None), &cx).is_err());
}

#[test]
fn repeated_dictionary_text_is_budgeted_before_copy_and_wire_boundary_is_exact() {
    use graphite_schema::{SchemaError, MAX_WIRE_BYTES};
    use std::cell::Cell;

    struct Dictionary {
        text: String,
        fetches: Cell<usize>,
        version: u8,
    }
    impl ProjectionContext for Dictionary {
        fn scope(&self) -> &str {
            "dataset"
        }
        fn base_binding(&self) -> &str {
            "base"
        }
        fn node_version(&self) -> u8 {
            self.version
        }
        fn require_node(&self, _: NodeId) -> Result<(), FactError> {
            Ok(())
        }
        fn call_site_metadata(
            &self,
            _: NodeId,
        ) -> Result<(Option<i32>, Option<NodeId>), FactError> {
            Ok((None, None))
        }
        fn string(&self, id: StrId) -> Result<&str, FactError> {
            match id {
                0 => Ok("name"),
                1 => {
                    self.fetches.set(self.fetches.get() + 1);
                    Ok(&self.text)
                }
                _ => Err(FactError::Integrity("missing string".into())),
            }
        }
    }

    let mut cx = Dictionary {
        text: String::new(),
        fetches: Cell::new(0),
        version: 3,
    };
    let scalar = Node {
        id: 11,
        kind: NodeKind::StringConstant(1),
    };
    let overhead = graphite_schema::encode_record(&project(&scalar, &cx).unwrap())
        .unwrap()
        .len();
    cx.text = "a".repeat(MAX_WIRE_BYTES - overhead);
    let projected = project(&scalar, &cx).unwrap();
    assert_eq!(
        graphite_schema::encode_record(&projected).unwrap().len(),
        MAX_WIRE_BYTES
    );
    cx.text.push('a');
    assert!(project(&scalar, &cx).is_err());

    // Three references already exceed the payload budget. The fourth dictionary
    // lookup is never reached, independently of how many IDs appear in the input.
    cx.text = "x".repeat(MAX_WIRE_BYTES / 2 - 512);
    cx.fetches.set(0);
    let repeated = Node {
        id: 11,
        kind: NodeKind::EnumConstant {
            enum_type: 0,
            enum_name: 0,
            args: vec![AnyValue::Str(1); 64],
        },
    };
    assert!(matches!(
        project(&repeated, &cx),
        Err(FactError::Schema(SchemaError::Limit(
            "projected record bytes"
        )))
    ));
    assert_eq!(cx.fetches.get(), 3);

    // The v1 sentinel check reads the dictionary but emits the non-empty value once.
    cx.version = 1;
    cx.text.push_str(&"x".repeat(1024));
    let annotation = Node {
        id: 11,
        kind: NodeKind::Annotation {
            name: 0,
            class_name: 0,
            member_name: 0,
            values: vec![(0, AnyValue::Str(1))],
        },
    };
    project(&annotation, &cx).unwrap();
    cx.text = "\n".repeat(MAX_WIRE_BYTES / 2);
    assert!(project(&annotation, &cx).is_err());
}

#[test]
fn portable_frame_limit_precedes_materialization_and_does_not_invalidate_historical_node_references(
) {
    let count = graphite_schema::MAX_ELEMENTS + 1;
    let mut frame = vec![0, 0, 0, 42, 7]; // EnumConstant
    frame.extend([0; 8]); // enum type, name
    frame.extend((count as i32).to_be_bytes());
    frame.resize(frame.len() + count, 6); // one VAL_NULL per constructor value
    Node::validate_frame(&frame, 3, 42).unwrap();
    assert!(matches!(
        Node::read_for_projection(&frame, 3, 42, &()),
        Err(FactError::Schema(graphite_schema::SchemaError::Limit(_)))
    ));
}
