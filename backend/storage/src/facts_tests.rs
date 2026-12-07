//! The Rust reader of a fact inventory against the contract's rules that are easiest to get
//! wrong between two runtimes: any encoding of a valid message is read, a field the contract
//! does not define is refused wherever it sits, and values are the same by member and payload
//! with floats by their bits. The full rule set is exercised against the importer's in the
//! evolution rehearsal, where both readers see the same bytes.

use super::wire::fact_value::Value as V;
use super::wire::{
    FactFamily, FactField, FactIdentity, FactInventory, FactList, FactRecord, FactRole, FactType,
    FactValue,
};
use super::*;
use prost::Message;

fn value(v: V) -> FactValue {
    FactValue { value: Some(v) }
}

fn identity_of(name: &str) -> FactIdentity {
    FactIdentity {
        namespace: "acme.http".into(),
        name: name.into(),
        version: 1,
    }
}

/// One family: a node key and a repeated role, with one record.
fn family(values: Vec<FactValue>, unique: bool) -> FactFamily {
    FactFamily {
        identity: Some(identity_of("request")),
        roles: vec![
            FactRole {
                name: "site".into(),
                r#type: FactType::Node as i32,
                is_required: true,
                is_key: true,
                ..Default::default()
            },
            FactRole {
                name: "values".into(),
                r#type: FactType::Value as i32,
                is_repeated: true,
                is_unique: unique,
                ..Default::default()
            },
        ],
        records: vec![FactRecord {
            fields: vec![
                FactField {
                    role: 0,
                    value: Some(value(V::NodeValue(1))),
                },
                FactField {
                    role: 1,
                    value: Some(value(V::ListValue(FactList { values }))),
                },
            ],
        }],
        ..Default::default()
    }
}

fn inventory(family: FactFamily) -> FactInventory {
    FactInventory {
        contract_version: FACT_CONTRACT_VERSION,
        families: vec![family],
    }
}

fn read(bytes: &[u8]) -> Result<FactInventory, FactError> {
    parse(bytes, &|node| node == 1)
}

/// Field 111, a varint: a field no message of the contract defines.
const UNKNOWN: [u8; 3] = [0xF8, 0x06, 0x01];

/// `payload` as the length-delimited field `number` of an enclosing message.
fn nested(number: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 128, "one length byte");
    let mut out = vec![number << 3 | 2, payload.len() as u8];
    out.extend_from_slice(payload);
    out
}

#[test]
fn any_encoding_of_a_valid_inventory_is_read() {
    let ordered = inventory(family(vec![value(V::Int32Value(1))], false));
    let expected = read(&ordered.encode_to_vec()).unwrap();
    // The same message with its contract version after its family: two encodings of the
    // parts, concatenated, which protobuf reads as their merge.
    let mut reordered = FactInventory {
        contract_version: 0,
        ..ordered.clone()
    }
    .encode_to_vec();
    reordered.extend(
        FactInventory {
            contract_version: FACT_CONTRACT_VERSION,
            families: vec![],
        }
        .encode_to_vec(),
    );
    assert_ne!(reordered, ordered.encode_to_vec());
    assert_eq!(read(&reordered).unwrap(), expected);
}

#[test]
fn a_field_the_contract_does_not_define_is_refused_at_the_root_and_inside() {
    let valid = inventory(family(vec![value(V::Int32Value(1))], false));
    let refused = |bytes: Vec<u8>| {
        let error = read(&bytes).unwrap_err().to_string();
        assert!(error.contains("does not define"), "{error}");
    };
    // At the root.
    let mut root = valid.encode_to_vec();
    root.extend(UNKNOWN);
    refused(root);
    // Inside the family.
    let mut in_family = valid.families[0].encode_to_vec();
    in_family.extend(UNKNOWN);
    let mut bytes = nested(2, &in_family);
    bytes.extend([0x08, 0x01]);
    refused(bytes);
    // Two messages down, inside the family's identity.
    let mut in_identity = identity_of("request").encode_to_vec();
    in_identity.extend(UNKNOWN);
    let mut family_bytes = nested(1, &in_identity);
    family_bytes.extend(
        FactFamily {
            identity: None,
            ..valid.families[0].clone()
        }
        .encode_to_vec(),
    );
    let mut bytes = nested(2, &family_bytes);
    bytes.extend([0x08, 0x01]);
    refused(bytes);
    // Inside a list value of a record: the last bytes of the family are that list's.
    let list = FactList {
        values: vec![value(V::Int32Value(1))],
    };
    let mut in_list = list.encode_to_vec();
    in_list.extend(UNKNOWN);
    let field = {
        let mut bytes = vec![0x08, 0x01];
        bytes.extend(nested(2, &nested(10, &in_list)));
        bytes
    };
    let record = {
        let mut bytes = FactRecord {
            fields: vec![valid.families[0].records[0].fields[0].clone()],
        }
        .encode_to_vec();
        bytes.extend(nested(1, &field));
        bytes
    };
    let mut family_bytes = FactFamily {
        records: vec![],
        ..valid.families[0].clone()
    }
    .encode_to_vec();
    family_bytes.extend(nested(5, &record));
    let mut bytes = nested(2, &family_bytes);
    bytes.extend([0x08, 0x01]);
    refused(bytes);
}

#[test]
fn the_envelope_and_the_graph_are_checked() {
    let valid = inventory(family(vec![], false));
    assert!(read(&valid.encode_to_vec()).is_ok());
    let failure =
        |inventory: FactInventory| read(&inventory.encode_to_vec()).unwrap_err().to_string();
    assert!(failure(FactInventory {
        contract_version: 2,
        ..valid.clone()
    })
    .contains("version"));
    assert!(failure(FactInventory {
        families: vec![],
        ..valid.clone()
    })
    .contains("no family"));
    let twice = FactInventory {
        families: vec![valid.families[0].clone(), valid.families[0].clone()],
        ..valid.clone()
    };
    assert!(failure(twice).contains("twice"));
    // A node the graph does not hold.
    assert!(parse(&valid.encode_to_vec(), &|_| false).is_err());
    assert!(read(&[0xFF]).is_err());
}

#[test]
fn values_are_the_same_by_member_and_payload_and_floats_by_their_bits() {
    let distinct = |values: Vec<V>| {
        read(&inventory(family(values.into_iter().map(value).collect(), true)).encode_to_vec())
            .is_ok()
    };
    // A 32-bit 1 is not a 64-bit 1; 0.0 is not -0.0; a NaN is itself, and a NaN of other
    // bits is another.
    assert!(distinct(vec![V::Int32Value(1), V::Int64Value(1)]));
    assert!(distinct(vec![V::Float32Value(0.0), V::Float32Value(-0.0)]));
    assert!(distinct(vec![V::Float64Value(0.0), V::Float64Value(-0.0)]));
    assert!(!distinct(vec![
        V::Float32Value(f32::NAN),
        V::Float32Value(f32::NAN)
    ]));
    assert!(!distinct(vec![
        V::Float64Value(f64::NAN),
        V::Float64Value(f64::NAN)
    ]));
    assert!(distinct(vec![
        V::Float32Value(f32::NAN),
        V::Float32Value(f32::from_bits(0x7fc0_0001))
    ]));
    assert!(!distinct(vec![V::Int32Value(1), V::Int32Value(1)]));
    // A role that does not ask for uniqueness keeps its duplicates.
    let duplicates = vec![value(V::Int32Value(3)), value(V::Int32Value(3))];
    assert!(read(&inventory(family(duplicates, false)).encode_to_vec()).is_ok());
}

/// A record as text: each field under its role's name, in the record's order.
fn shown(family: &FactFamily) -> Vec<String> {
    fn text(value: &FactValue) -> String {
        match value.value.as_ref().unwrap() {
            V::StringValue(v) => v.clone(),
            V::BoolValue(v) => v.to_string(),
            V::Int32Value(v) => v.to_string(),
            V::ListValue(list) => format!(
                "[{}]",
                list.values.iter().map(text).collect::<Vec<_>>().join(", ")
            ),
            other => format!("{other:?}"),
        }
    }
    let record = |record: &FactRecord| {
        let field = |field: &super::wire::FactField| {
            let role = &family.roles[field.role as usize].name;
            format!("{role}={}", text(field.value.as_ref().unwrap()))
        };
        record
            .fields
            .iter()
            .map(field)
            .collect::<Vec<_>>()
            .join(" ")
    };
    family.records.iter().map(record).collect()
}

/// The two definitions read from the completeness evidence: what the evidence records, as it
/// records it, and nothing when there is none. Neither is complete for the evidence being there.
#[test]
fn the_completeness_evidence_gives_its_scope_and_its_recorded_exceptions_as_recorded() {
    use crate::completeness::Scope;
    let scope = Scope {
        include_packages: vec!["states.app".into(), "states.dropped".into()],
        exclude_packages: vec!["states.dropped".into()],
        include_libraries: true,
        dependency_reachable: Some(1),
        ..Scope::default()
    };
    let recorded = analysis_scope_family(Some(&scope));
    // The digest the build did not have is no field; the budget it had is.
    assert_eq!(
        shown(&recorded),
        [concat!(
            "include_packages=[states.app, states.dropped] exclude_packages=[states.dropped] ",
            "include_libraries=true library_filters=[] dependency_artifacts=[] ",
            "dependency_packages=[] dependency_reachable=1 dependency_roots=[]"
        )]
    );
    let android = Scope {
        android_platform_sha256: Some("a".repeat(64)),
        ..Scope::default()
    };
    assert_eq!(
        shown(&analysis_scope_family(Some(&android))),
        [format!(
            "include_packages=[] exclude_packages=[] include_libraries=false library_filters=[] \
             android_platform_sha256={} dependency_artifacts=[] dependency_packages=[] \
             dependency_roots=[]",
            "a".repeat(64)
        )]
    );
    // Every status under its own name, in identity order; a body read without its control flow
    // is listed as that; a message only where the producer left one.
    let gaps = method_analysis_gap_family(
        [
            ("states.app.States.now()J", "NATIVE", None),
            (
                "states.app.Big.run(I)I",
                "ANALYZED_WITHOUT_CONTROL_FLOW",
                None,
            ),
            (
                "states.app.Broken.run(I)I",
                "RESOLUTION_FAILED",
                Some("Stack underrun"),
            ),
        ]
        .into_iter(),
    );
    assert_eq!(
        shown(&gaps),
        [
            "method=states.app.Big.run(I)I status=ANALYZED_WITHOUT_CONTROL_FLOW",
            "method=states.app.Broken.run(I)I status=RESOLUTION_FAILED message=Stack underrun",
            "method=states.app.States.now()J status=NATIVE",
        ]
    );
    // Without the evidence: the definition, and no record.
    let absent = [
        analysis_scope_family(None),
        method_analysis_gap_family(std::iter::empty()),
    ];
    for family in [&recorded, &gaps, &absent[0], &absent[1]] {
        assert_eq!(family.coverage, FactCoverage::Unknown as i32);
        // Each is a family of the contract, but for being derived: under its own identity it
        // cannot be stored, and under another it passes every check a stored family passes.
        let refused = read(&inventory(family.clone()).encode_to_vec()).unwrap_err();
        assert!(
            refused
                .0
                .contains("is derived from the graph's metadata and cannot be stored"),
            "{refused}"
        );
        let mut stored = family.clone();
        stored.identity = Some(identity_of("request"));
        read(&inventory(stored).encode_to_vec()).unwrap();
    }
    assert!(absent.iter().all(|family| family.records.is_empty()));
}

/// The synthetic identities as the metadata section holds them: the member as stored, the
/// fingerprint as the JVM accessor spells it, in the JVM reader's member order.
#[test]
fn the_synthetic_identities_are_the_recorded_members_and_fingerprints() {
    let low: Vec<u8> = (0..16).collect();
    let high = [0xABu8; 16];
    let replaced = [0x01u8; 16];
    // U+10000 is two UTF-16 units starting 0xD800, so the JVM orders it before U+FF5E.
    let family = synthetic_identity_family(
        [
            ("shop.Cart.lambda$run$0(int)", replaced.as_slice()),
            ("shop.\u{FF5E}", high.as_slice()),
            ("shop.\u{10000}", low.as_slice()),
            // A member listed twice answers with its last entry, as the JVM reader's map does.
            ("shop.Cart.lambda$run$0(int)", low.as_slice()),
        ]
        .into_iter(),
    );
    assert_eq!(
        shown(&family),
        [
            "member=shop.Cart.lambda$run$0(int) identity=000102030405060708090a0b0c0d0e0f",
            "member=shop.\u{10000} identity=000102030405060708090a0b0c0d0e0f",
            "member=shop.\u{FF5E} identity=abababababababababababababababab",
        ]
    );
    let none = synthetic_identity_family(std::iter::empty());
    assert!(none.records.is_empty());
    for family in [&family, &none] {
        // A producer that fingerprints nothing lists nothing: no claim either way.
        assert_eq!(family.coverage, FactCoverage::Unknown as i32);
        let refused = read(&inventory(family.clone()).encode_to_vec()).unwrap_err();
        assert!(
            refused
                .0
                .contains("is derived from the graph's metadata and cannot be stored"),
            "{refused}"
        );
    }
}

/// The stored statement about the completeness evidence is answered only for the evidence it
/// names: the definition's roles, one record, and the bound evidence's trailer.
#[test]
fn a_statement_about_the_evidence_is_answered_only_for_the_evidence_it_names() {
    let text = |role: u32, value: &str| FactField {
        role,
        value: Some(FactValue {
            value: Some(V::StringValue(value.into())),
        }),
    };
    let first = "ab".repeat(32);
    let statement = |records: Vec<FactRecord>| FactFamily {
        identity: Some(FactIdentity {
            namespace: METHOD_GAP_ENUMERATION.0.into(),
            name: METHOD_GAP_ENUMERATION.1.into(),
            version: METHOD_GAP_ENUMERATION.2,
        }),
        roles: method_gap_enumeration_roles(),
        coverage: FactCoverage::Complete as i32,
        dependencies: [METHOD_ANALYSIS_GAP, ANALYSIS_SCOPE]
            .map(|(namespace, name, version)| FactIdentity {
                namespace: namespace.into(),
                name: name.into(),
                version,
            })
            .to_vec(),
        records,
    };
    let record = FactRecord {
        fields: vec![text(0, "held-methods-of-analyzed-classes"), text(1, &first)],
    };
    let stated = statement(vec![record.clone()]);
    // It is a stored definition: under its own identity it passes the inventory check.
    assert!(!DERIVED_DEFINITIONS.contains(&METHOD_GAP_ENUMERATION));
    read(&inventory(stated.clone()).encode_to_vec()).unwrap();
    // The evidence it names, however the digest is spelled.
    assert!(bound_statement(&stated, Some(&first)).is_some());
    assert!(bound_statement(&stated, Some(&first.to_uppercase())).is_some());
    // Other evidence, or a graph that binds none.
    assert!(bound_statement(&stated, Some(&"cd".repeat(32))).is_none());
    assert!(bound_statement(&stated, None).is_none());
    // Not exactly the statement, though it names the evidence the graph binds: the cases the
    // JVM reader refuses too (`MethodGapEnumerationTest.kt`).
    let untyped = FactRecord {
        fields: vec![
            text(0, "held-methods-of-analyzed-classes"),
            FactField {
                role: 1,
                value: Some(FactValue {
                    value: Some(V::BoolValue(true)),
                }),
            },
        ],
    };
    let mut renamed = stated.clone();
    renamed.roles[1].name = "digest".into();
    let mut unclaimed = stated.clone();
    unclaimed.coverage = FactCoverage::Unknown as i32;
    let mut one_prerequisite = stated.clone();
    one_prerequisite.dependencies.truncate(1);
    let mut prerequisite_twice = stated.clone();
    let scope = prerequisite_twice.dependencies[1].clone();
    prerequisite_twice.dependencies.push(scope);
    let mut other_prerequisites = stated.clone();
    for (dependency, (namespace, name, version)) in other_prerequisites
        .dependencies
        .iter_mut()
        .zip([ENUM_DECLARATION, CLASS_ORIGIN])
    {
        *dependency = FactIdentity {
            namespace: namespace.into(),
            name: name.into(),
            version,
        };
    }
    let cases = [
        (
            "another domain",
            statement(vec![FactRecord {
                fields: vec![text(0, "every-method"), text(1, &first)],
            }]),
        ),
        ("no claim", unclaimed),
        ("one prerequisite", one_prerequisite),
        ("a prerequisite twice", prerequisite_twice),
        ("other prerequisites", other_prerequisites),
        ("another role name", renamed),
        ("no record", statement(vec![])),
        (
            "two records",
            statement(vec![record.clone(), record.clone()]),
        ),
        (
            "a record without its evidence",
            statement(vec![FactRecord {
                fields: vec![text(0, METHOD_GAP_DOMAIN)],
            }]),
        ),
        ("evidence of another type", statement(vec![untyped])),
        (
            "the domain given twice",
            statement(vec![FactRecord {
                fields: vec![
                    text(0, METHOD_GAP_DOMAIN),
                    text(1, &first),
                    text(0, METHOD_GAP_DOMAIN),
                ],
            }]),
        ),
    ];
    for (name, other) in cases {
        assert!(bound_statement(&other, Some(&first)).is_none(), "{name}");
    }
}

/// The duplicate class definitions as the evidence records them: the classes in the JVM
/// reader's order, each with its sources in the recorded order, which is not sorted.
#[test]
fn the_duplicate_classes_are_the_recorded_classes_with_their_sources_in_recorded_order() {
    let logger = [
        "lib/slf4j-api-2.jar".to_string(),
        "lib/a-shaded.jar".to_string(),
    ];
    let app = [
        "BOOT-INF/classes/".to_string(),
        "lib/acme-old.jar".to_string(),
    ];
    let family = duplicate_class_family(
        [
            ("org.slf4j.Logger", logger.as_slice()),
            ("com.acme.App", app.as_slice()),
        ]
        .into_iter(),
    );
    assert_eq!(
        shown(&family),
        [
            "class=com.acme.App sources=[BOOT-INF/classes/, lib/acme-old.jar]",
            "class=org.slf4j.Logger sources=[lib/slf4j-api-2.jar, lib/a-shaded.jar]",
        ]
    );
    let none = duplicate_class_family(std::iter::empty());
    assert!(none.records.is_empty());
    for family in [&family, &none] {
        // No claim either way: a producer that looks for no duplicates lists none.
        assert_eq!(family.coverage, FactCoverage::Unknown as i32);
        let refused = read(&inventory(family.clone()).encode_to_vec()).unwrap_err();
        assert!(
            refused
                .0
                .contains("is derived from the graph's metadata and cannot be stored"),
            "{refused}"
        );
    }
}
