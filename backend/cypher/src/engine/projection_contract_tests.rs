//! What a query sees of every node kind, written out by hand from the behaviour of the engine
//! before its projection was generated (`backend/storage/schema/projection.txt`): labels, the
//! names a pattern may use, every property read by name, `keys(n)`/`properties(n)` and the map
//! `RETURN n` shows, in order. The generated mapping is held to these; nothing here is derived
//! from the schema or the generator.
use super::*;

fn graph() -> Graph {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../storage/fixtures/importer-graph"
    );
    Graph::load(std::path::Path::new(dir)).unwrap()
}

fn sid(g: &Graph, text: &str) -> StrId {
    (0..g.strings().len())
        .find(|&id| g.strings().get(id) == text)
        .unwrap_or_else(|| panic!("the fixture has no string {text:?}")) as StrId
}

fn emit(g: &Graph) -> MethodDesc {
    MethodDesc {
        declaring_class: sid(g, "src/测试.js"),
        name: sid(g, "emit"),
        parameter_types: vec![sid(g, "string")],
        return_type: sid(g, "string"),
    }
}

fn helper(g: &Graph) -> MethodDesc {
    MethodDesc {
        declaring_class: sid(g, "src/测试.js"),
        name: sid(g, "helper"),
        parameter_types: vec![],
        return_type: sid(g, "number"),
    }
}

fn int(v: i64) -> Value {
    Value::Int(v)
}

fn text(v: &str) -> Value {
    Value::str(v)
}

struct Expected {
    kind: NodeKind,
    labels: &'static [&'static str],
    /// `keys(n)` and `properties(n)`, in order.
    properties: Vec<(&'static str, Value)>,
    /// The keys of the map `RETURN n` shows before nulls are dropped, in order.
    shown: &'static [&'static str],
    /// Reads by name that the map does not list.
    unlisted: Vec<(&'static str, Value)>,
}

fn expectations(g: &Graph) -> Vec<Expected> {
    let (file, string, message) = (sid(g, "src/测试.js"), sid(g, "string"), sid(g, "message"));
    let constant = |kind, value: Value| Expected {
        kind,
        labels: &[],
        properties: vec![("id", int(40)), ("value", value)],
        shown: &["id", "value"],
        unlisted: vec![],
    };
    let labelled = |mut e: Expected, labels| {
        e.labels = labels;
        e
    };
    vec![
        Expected {
            kind: NodeKind::CallSite {
                caller: emit(g),
                callee: helper(g),
                line: Some(17),
                receiver: None,
                arguments: vec![1],
                ordinal: Some(-2),
            },
            labels: &["CallSiteNode"],
            properties: vec![
                ("id", int(40)),
                ("callee_class", text("src/测试.js")),
                ("callee_name", text("helper")),
                ("callee_signature", text("src/测试.js.helper()")),
                ("callee_descriptor", text("()Lnumber;")),
                ("caller_class", text("src/测试.js")),
                ("caller_name", text("emit")),
                ("caller_signature", text("src/测试.js.emit(string)")),
                ("caller_descriptor", text("(Lstring;)Lstring;")),
                ("line", int(17)),
                ("ordinal", int(-2)),
            ],
            shown: &[
                "id",
                "callee_class",
                "callee_name",
                "caller_class",
                "caller_name",
                "line",
                "ordinal",
            ],
            unlisted: vec![],
        },
        Expected {
            kind: NodeKind::CallSite {
                caller: emit(g),
                callee: helper(g),
                line: None,
                receiver: Some(3),
                arguments: vec![],
                ordinal: None,
            },
            labels: &["CallSiteNode"],
            properties: vec![
                ("id", int(40)),
                ("callee_class", text("src/测试.js")),
                ("callee_name", text("helper")),
                ("callee_signature", text("src/测试.js.helper()")),
                ("callee_descriptor", text("()Lnumber;")),
                ("caller_class", text("src/测试.js")),
                ("caller_name", text("emit")),
                ("caller_signature", text("src/测试.js.emit(string)")),
                ("caller_descriptor", text("(Lstring;)Lstring;")),
                ("line", Value::Null),
                ("ordinal", Value::Null),
            ],
            shown: &[
                "id",
                "callee_class",
                "callee_name",
                "caller_class",
                "caller_name",
                "line",
                "ordinal",
            ],
            unlisted: vec![],
        },
        labelled(
            constant(NodeKind::IntConstant(-42), int(-42)),
            &["IntConstant", "Constant"],
        ),
        labelled(
            constant(NodeKind::StringConstant(message), text("message")),
            &["StringConstant", "Constant"],
        ),
        labelled(
            constant(NodeKind::LongConstant(1 << 40), int(1 << 40)),
            &["LongConstant", "Constant"],
        ),
        labelled(
            constant(NodeKind::FloatConstant(1.5), Value::Float32(1.5)),
            &["FloatConstant", "Constant"],
        ),
        labelled(
            constant(NodeKind::DoubleConstant(-2.25), Value::Float(-2.25)),
            &["DoubleConstant", "Constant"],
        ),
        labelled(
            constant(NodeKind::BooleanConstant(true), Value::Bool(true)),
            &["BooleanConstant", "Constant"],
        ),
        labelled(
            constant(NodeKind::NullConstant, Value::Null),
            &["NullConstant", "Constant"],
        ),
        labelled(
            constant(NodeKind::ClassConstant(string), text("string")),
            &["ClassConstant", "Constant"],
        ),
        Expected {
            kind: NodeKind::EnumConstant {
                enum_type: file,
                enum_name: message,
                args: vec![AnyValue::Int(9), AnyValue::Bool(false)],
            },
            labels: &["EnumConstant", "Constant"],
            properties: vec![
                ("id", int(40)),
                ("value", int(9)),
                ("name", text("message")),
                ("enum_type", text("src/测试.js")),
            ],
            shown: &["id", "value", "name", "enum_type"],
            unlisted: vec![],
        },
        Expected {
            kind: NodeKind::EnumConstant {
                enum_type: file,
                enum_name: message,
                args: vec![],
            },
            labels: &["EnumConstant", "Constant"],
            properties: vec![
                ("id", int(40)),
                ("value", Value::Null),
                ("name", text("message")),
                ("enum_type", text("src/测试.js")),
            ],
            shown: &["id", "value", "name", "enum_type"],
            unlisted: vec![],
        },
        Expected {
            kind: NodeKind::LocalVariable {
                name: message,
                var_type: string,
                method: emit(g),
            },
            labels: &["LocalVariable"],
            properties: vec![
                ("id", int(40)),
                ("name", text("message")),
                ("type", text("string")),
                ("method", text("src/测试.js.emit(string)")),
            ],
            shown: &["id", "name", "type"],
            unlisted: vec![],
        },
        Expected {
            kind: NodeKind::Field {
                declaring_class: file,
                name: message,
                field_type: string,
                is_static: true,
            },
            labels: &["FieldNode"],
            properties: vec![
                ("id", int(40)),
                ("name", text("message")),
                ("type", text("string")),
                ("class", text("src/测试.js")),
                ("static", Value::Bool(true)),
            ],
            shown: &["id", "name", "type", "class", "static"],
            // The fixture has no declared-type table: both read null and neither is listed.
            unlisted: vec![("generic_type", Value::Null), ("type_info", Value::Null)],
        },
        Expected {
            kind: NodeKind::Parameter {
                index: 0,
                param_type: string,
                method: emit(g),
            },
            labels: &["ParameterNode"],
            properties: vec![
                ("id", int(40)),
                ("index", int(0)),
                ("type", text("string")),
                ("method", text("src/测试.js.emit(string)")),
            ],
            shown: &["id", "index", "type", "method"],
            unlisted: vec![("generic_type", Value::Null), ("type_info", Value::Null)],
        },
        Expected {
            kind: NodeKind::Return {
                method: emit(g),
                actual_type: Some(string),
            },
            labels: &["ReturnNode"],
            properties: vec![
                ("id", int(40)),
                ("method", text("src/测试.js.emit(string)")),
                ("actual_type", text("string")),
            ],
            shown: &["id", "method", "actual_type"],
            unlisted: vec![("generic_type", Value::Null), ("type_info", Value::Null)],
        },
        Expected {
            kind: NodeKind::Return {
                method: emit(g),
                actual_type: None,
            },
            labels: &["ReturnNode"],
            properties: vec![
                ("id", int(40)),
                ("method", text("src/测试.js.emit(string)")),
                ("actual_type", Value::Null),
            ],
            shown: &["id", "method", "actual_type"],
            unlisted: vec![],
        },
        Expected {
            kind: NodeKind::ResourceFile {
                path: message,
                source: file,
                format: string,
                profile: None,
            },
            labels: &["ResourceFileNode", "ResourceFile"],
            properties: vec![
                ("id", int(40)),
                ("path", text("message")),
                ("source", text("src/测试.js")),
                ("format", text("string")),
                ("profile", Value::Null),
            ],
            shown: &["id", "path", "source", "format", "profile"],
            unlisted: vec![],
        },
        Expected {
            kind: NodeKind::ResourceValue {
                path: message,
                key: file,
                value: AnyValue::List(vec![AnyValue::Null, AnyValue::Long(7)]),
                format: string,
                profile: Some(message),
            },
            labels: &["ResourceValueNode", "ResourceValue", "Resource"],
            properties: vec![
                ("id", int(40)),
                ("path", text("message")),
                ("key", text("src/测试.js")),
                ("value", Value::list(vec![Value::Null, int(7)])),
                ("format", text("string")),
                ("profile", text("message")),
            ],
            shown: &["id", "path", "key", "value", "format", "profile"],
            unlisted: vec![],
        },
        Expected {
            kind: NodeKind::Annotation {
                name: string,
                class_name: file,
                member_name: message,
                values: vec![
                    (sid(g, "emit"), AnyValue::Int(7)),
                    (sid(g, "helper"), AnyValue::Null),
                ],
            },
            labels: &["AnnotationNode", "Annotation"],
            properties: vec![
                ("id", int(40)),
                ("name", text("string")),
                ("class", text("src/测试.js")),
                ("member", text("message")),
                ("emit", int(7)),
                ("helper", Value::Null),
            ],
            shown: &["id", "name", "class", "member", "emit", "helper"],
            unlisted: vec![("values", text("{emit=7, helper=null}"))],
        },
    ]
}

fn rendered(pairs: impl IntoIterator<Item = (String, Value)>) -> Vec<(String, String)> {
    pairs
        .into_iter()
        .map(|(key, value)| (key, format!("{value:?}")))
        .collect()
}

#[test]
fn every_kind_answers_the_properties_labels_and_maps_it_always_did() {
    let g = graph();
    let mut tags = std::collections::BTreeSet::new();
    for expected in expectations(&g) {
        let node = Node {
            id: 40,
            kind: expected.kind.clone(),
        };
        tags.insert(node.tag());
        assert_eq!(node_labels(node.tag()), expected.labels, "{node:?}");
        let wanted = rendered(
            expected
                .properties
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone())),
        );
        assert_eq!(
            rendered(node_properties(&g, &node)),
            wanted,
            "properties of {node:?}"
        );
        assert_eq!(
            node_keys(&g, &node),
            expected
                .properties
                .iter()
                .map(|(key, _)| *key)
                .collect::<Vec<_>>(),
            "keys of {node:?}"
        );
        for (key, value) in expected.properties.iter().chain(&expected.unlisted) {
            assert_eq!(
                format!("{:?}", node_property(&g, &node, key)),
                format!("{value:?}"),
                "{key} of {node:?}"
            );
        }
        let shown: Vec<(String, Value)> = expected
            .shown
            .iter()
            .map(|key| {
                let value = &expected
                    .properties
                    .iter()
                    .find(|(k, _)| k == key)
                    .unwrap()
                    .1;
                (key.to_string(), value.clone())
            })
            .collect();
        assert_eq!(
            rendered(node_display_properties(&g, &node)),
            rendered(shown.clone()),
            "shown map of {node:?}"
        );
        assert_eq!(
            rendered(node_result_properties(&g, &node)),
            rendered(shown.into_iter().filter(|(_, value)| !value.is_null())),
            "result map of {node:?}"
        );
        // A name the kind does not have: null, except `type`, the model's class name.
        assert!(
            node_property(&g, &node, "no_such_property").is_null(),
            "{node:?}"
        );
        if !expected.properties.iter().any(|(key, _)| *key == "type") {
            assert_eq!(
                node_property(&g, &node, "type").as_str(),
                Some(node.type_name()),
                "{node:?}"
            );
        }
    }
    assert_eq!(
        tags,
        (0..TAG_COUNT as u8).collect(),
        "every kind is covered"
    );
}

#[test]
fn an_annotation_value_named_like_a_property_loses_the_read_and_wins_the_map() {
    // A graph whose string table holds the names the values use.
    let strings = [
        "name",
        "class",
        "values",
        "caller_signature",
        "method",
        "x.Tag",
        "x.Owner",
        "run",
    ];
    let nodes: Vec<serde_json::Value> = strings
        .iter()
        .enumerate()
        .map(|(id, text)| serde_json::json!({"id": id, "kind": "StringConstant", "value": text}))
        .collect();
    let input = serde_json::json!({"version": 1, "methods": [], "edges": [], "nodes": nodes});
    let dir =
        std::env::temp_dir().join(format!("graphite-annotation-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    graphite_storage::interchange::import_json(input.to_string().as_bytes(), &dir).unwrap();
    let g = Graph::load(&dir).unwrap();
    let named = |text: &str, value: i32| (sid(&g, text), AnyValue::Int(value));
    let node = Node {
        id: 40,
        kind: NodeKind::Annotation {
            name: sid(&g, "x.Tag"),
            class_name: sid(&g, "x.Owner"),
            member_name: sid(&g, "run"),
            values: vec![
                named("name", 1),
                named("class", 2),
                named("values", 3),
                named("caller_signature", 4),
                named("method", 5),
            ],
        },
    };
    // Read by name, the annotation's own property answers; a value of another name is found.
    assert_eq!(node_property(&g, &node, "name").as_str(), Some("x.Tag"));
    assert_eq!(node_property(&g, &node, "class").as_str(), Some("x.Owner"));
    assert_eq!(
        node_property(&g, &node, "values").as_str(),
        Some("{name=1, class=2, values=3, caller_signature=4, method=5}")
    );
    assert_eq!(
        format!("{:?}", node_property(&g, &node, "method")),
        "Int(5)"
    );
    assert_eq!(
        format!("{:?}", node_property(&g, &node, "caller_signature")),
        "Int(4)"
    );
    // In the maps the value of the same name replaces the property, in the property's place.
    let listed = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let member = format!("{:?}", text("run"));
    assert_eq!(
        rendered(node_properties(&g, &node)),
        listed(&[
            ("id", "Int(40)"),
            ("name", "Int(1)"),
            ("class", "Int(2)"),
            ("member", &member),
            ("values", "Int(3)"),
            ("caller_signature", "Int(4)"),
            ("method", "Int(5)"),
        ])
    );
    assert_eq!(
        node_keys(&g, &node),
        [
            "id",
            "name",
            "class",
            "member",
            "values",
            "caller_signature",
            "method"
        ]
    );
    // The shown map drops a value named like a method's signature or descriptor, under any
    // kind; `method` is only a local variable's to drop.
    assert_eq!(
        rendered(node_display_properties(&g, &node)),
        listed(&[
            ("id", "Int(40)"),
            ("name", "Int(1)"),
            ("class", "Int(2)"),
            ("member", &member),
            ("values", "Int(3)"),
            ("method", "Int(5)"),
        ])
    );
    drop(g);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_pattern_name_selects_the_kinds_it_always_did() {
    let cases: &[(&str, &[u8])] = &[
        ("CallSiteNode", &[TAG_CALL_SITE_NODE]),
        ("callsite", &[TAG_CALL_SITE_NODE]),
        ("IntConstant", &[TAG_INT_CONSTANT]),
        ("StringConstant", &[TAG_STRING_CONSTANT]),
        ("LongConstant", &[TAG_LONG_CONSTANT]),
        ("FloatConstant", &[TAG_FLOAT_CONSTANT]),
        ("DoubleConstant", &[TAG_DOUBLE_CONSTANT]),
        ("BooleanConstant", &[TAG_BOOLEAN_CONSTANT]),
        ("NullConstant", &[TAG_NULL_CONSTANT]),
        ("EnumConstant", &[TAG_ENUM_CONSTANT]),
        ("ClassConstant", &[TAG_CLASS_CONSTANT]),
        ("FieldNode", &[TAG_FIELD_NODE]),
        ("FIELD", &[TAG_FIELD_NODE]),
        ("ParameterNode", &[TAG_PARAMETER_NODE]),
        ("Parameter", &[TAG_PARAMETER_NODE]),
        ("ReturnNode", &[TAG_RETURN_NODE]),
        ("Return", &[TAG_RETURN_NODE]),
        ("ResourceFileNode", &[TAG_RESOURCE_FILE_NODE]),
        ("ResourceFile", &[TAG_RESOURCE_FILE_NODE]),
        ("ResourceValueNode", &[TAG_RESOURCE_VALUE_NODE]),
        ("ResourceValue", &[TAG_RESOURCE_VALUE_NODE]),
        ("Resource", &[TAG_RESOURCE_VALUE_NODE]),
        ("LocalVariable", &[TAG_LOCAL_VARIABLE]),
        ("Local", &[TAG_LOCAL_VARIABLE]),
        ("AnnotationNode", &[TAG_ANNOTATION_NODE]),
        ("Annotation", &[TAG_ANNOTATION_NODE]),
        ("Constant", &CONSTANT_TAGS),
        ("ConstantNode", &CONSTANT_TAGS),
    ];
    for (name, tags) in cases {
        assert_eq!(label_tags(name).as_deref(), Some(*tags), "{name}");
        assert_eq!(
            label_tags(&name.to_uppercase()).as_deref(),
            Some(*tags),
            "{name}"
        );
    }
    assert_eq!(
        label_tags("Node"),
        Some((0..TAG_COUNT as u8).collect::<Vec<u8>>())
    );
    for unknown in ["Method", "Constants", "Value", "CallSites", ""] {
        assert_eq!(label_tags(unknown), None, "{unknown}");
    }
    assert_eq!(node_labels(TAG_COUNT as u8), Vec::<&str>::new());
}
