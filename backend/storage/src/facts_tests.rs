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
    // Neither of the two versions this reader knows.
    for unknown in [0, 3] {
        assert!(failure(FactInventory {
            contract_version: unknown,
            ..valid.clone()
        })
        .contains("version"));
    }
    // An inventory without a record reference reads the same under either known version.
    assert!(read(
        &FactInventory {
            contract_version: FACT_REFERENCE_CONTRACT_VERSION,
            ..valid.clone()
        }
        .encode_to_vec()
    )
    .is_ok());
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
                .to_string()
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
                .to_string()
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

/// The artifacts the completeness evidence lists, as it records them: the producer's name, the
/// role under its own name and the multi-release observation, in the JVM reader's name order.
/// The JVM reader's test of the same name (`FactInventoriesTest`) holds it to the same.
#[test]
fn the_recorded_artifacts_are_listed_with_their_role_and_multi_release_observation() {
    // Recorded out of name order; two graphs can record `shard-00.jar` with another flag each,
    // which is why the name identifies an artifact within its own graph only.
    let recorded = [
        ("shard-00.jar", "APPLICATION", true),
        ("BOOT-INF/classes/", "APPLICATION", false),
        ("android.jar", "PLATFORM", false),
        ("BOOT-INF/lib/slf4j-api-2.0.16.jar", "LIBRARY", true),
    ];
    let family = analysis_artifact_family(recorded.into_iter());
    assert_eq!(
        shown(&family),
        [
            "artifact=BOOT-INF/classes/ role=APPLICATION multi_release=false",
            "artifact=BOOT-INF/lib/slf4j-api-2.0.16.jar role=LIBRARY multi_release=true",
            "artifact=android.jar role=PLATFORM multi_release=false",
            "artifact=shard-00.jar role=APPLICATION multi_release=true",
        ]
    );
    // Unknown coverage: the evidence lists what the build loaded, not what the input held.
    assert_eq!(family.coverage, FactCoverage::Unknown as i32);
    assert!(family.dependencies.is_empty());
    let stated: Vec<_> = family
        .roles
        .iter()
        .map(|r| (r.name.as_str(), r.r#type, r.is_key, r.is_required))
        .collect();
    assert_eq!(
        stated,
        [
            ("artifact", FactType::String as i32, true, true),
            ("role", FactType::String as i32, false, true),
            ("multi_release", FactType::Bool as i32, false, true),
        ]
    );
    // The same name with the other observation is another graph's record, read as recorded.
    let other = analysis_artifact_family([("shard-00.jar", "APPLICATION", false)].into_iter());
    assert_eq!(
        shown(&other),
        ["artifact=shard-00.jar role=APPLICATION multi_release=false"]
    );
    // No artifact listed: the definition with no record, which says nothing of the input.
    let none = analysis_artifact_family(std::iter::empty());
    assert!(none.records.is_empty());
    assert_eq!(none.coverage, FactCoverage::Unknown as i32);
    // It is a derived definition: no inventory stores it.
    assert!(DERIVED_DEFINITIONS.contains(&ANALYSIS_ARTIFACT));
    let mut stored = referring(None);
    stored.families.truncate(1);
    stored.families[0].identity = Some(FactIdentity {
        namespace: ANALYSIS_ARTIFACT.0.into(),
        name: ANALYSIS_ARTIFACT.1.into(),
        version: ANALYSIS_ARTIFACT.2,
    });
    let refused = read(&stored.encode_to_vec()).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("is derived from the graph's metadata and cannot be stored"),
        "{refused}"
    );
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
    let util = ["lib/z.jar".to_string(), "lib/y.jar".to_string()];
    let entries = || {
        [
            ("org.slf4j.Logger", logger.as_slice()),
            ("com.acme.App", app.as_slice()),
            ("com.acme.Util", util.as_slice()),
        ]
        .into_iter()
    };
    // The origins the same graph recorded: the last of App's sources, an archive that is not
    // among Logger's, and none for Util.
    let origins = |class: &str| match class {
        "com.acme.App" => Some("lib/acme-old.jar"),
        "org.slf4j.Logger" => Some("lib/logback.jar"),
        _ => None,
    };
    let family = duplicate_class_family(entries(), origins);
    // The sources are as recorded; only the record whose recorded origin is one of them refers
    // to its origin record, by that record's key, and it does so wherever the origin stands.
    let reference = |record: &FactRecord| {
        record
            .fields
            .iter()
            .find(|field| field.role == 2)
            .map(|field| same(field.value.as_ref().unwrap()))
    };
    let listed: Vec<(String, Option<Same>)> = family
        .records
        .iter()
        .map(|record| {
            let class = match &record.fields[0].value.as_ref().unwrap().value {
                Some(V::StringValue(class)) => class.clone(),
                other => panic!("{other:?}"),
            };
            (class, reference(record))
        })
        .collect();
    assert_eq!(
        listed,
        [
            (
                "com.acme.App".to_string(),
                Some(Same::RecordRef(vec![Same::String("com.acme.App".into())]))
            ),
            ("com.acme.Util".to_string(), None),
            ("org.slf4j.Logger".to_string(), None),
        ]
    );
    let sources: Vec<String> = family
        .records
        .iter()
        .map(|record| format!("{:?}", same(record.fields[1].value.as_ref().unwrap())))
        .collect();
    assert!(sources[0].contains("BOOT-INF/classes/") && sources[0].contains("lib/acme-old.jar"));
    // The definition says what the role refers to, and the family depends on it for that.
    let role = &family.roles[2];
    assert_eq!(role.r#type, FactType::RecordRef as i32);
    assert!(!role.is_required && !role.is_key && !role.is_repeated);
    let target = role.target.clone().unwrap();
    assert_eq!(identity(&target), CLASS_ORIGIN);
    assert_eq!(family.dependencies, [target]);
    // A graph that recorded no origin at all links nothing and lists the same classes.
    let unlinked = duplicate_class_family(entries(), |_| None);
    assert_eq!(unlinked.records.len(), 3);
    assert!(unlinked.records.iter().all(|r| reference(r).is_none()));
    let none = duplicate_class_family(std::iter::empty(), origins);
    assert!(none.records.is_empty());
    for family in [&family, &none] {
        // No claim either way: a producer that looks for no duplicates lists none.
        assert_eq!(family.coverage, FactCoverage::Unknown as i32);
        // It is a derived definition: no inventory stores it, under either contract version.
        for version in [FACT_CONTRACT_VERSION, FACT_REFERENCE_CONTRACT_VERSION] {
            let stored = FactInventory {
                contract_version: version,
                families: vec![family.clone()],
            };
            let refused = read(&stored.encode_to_vec()).unwrap_err();
            assert!(
                refused
                    .to_string()
                    .contains("is derived from the graph's metadata and cannot be stored"),
                "{refused}"
            );
        }
    }
}

/// Two stored families of one inventory: `shop:order@1`, keyed by a string and an int, and
/// `shop:shipment@1`, whose `order` role refers to an order by that key.
fn referring(reference: Option<FactValue>) -> FactInventory {
    let named = |name: &str| FactIdentity {
        namespace: "shop".into(),
        name: name.into(),
        version: 1,
    };
    let role = |name: &str, kind: FactType, key: bool| FactRole {
        name: name.into(),
        r#type: kind as i32,
        is_required: key,
        is_key: key,
        ..Default::default()
    };
    let field = |role: u32, v: V| FactField {
        role,
        value: Some(value(v)),
    };
    let order = FactFamily {
        identity: Some(named("order")),
        roles: vec![
            role("region", FactType::String, true),
            role("number", FactType::Int32, true),
            role("total", FactType::Int64, false),
        ],
        records: vec![FactRecord {
            fields: vec![
                field(0, V::StringValue("eu".into())),
                field(1, V::Int32Value(7)),
                field(2, V::Int64Value(1200)),
            ],
        }],
        ..Default::default()
    };
    let mut fields = vec![field(0, V::StringValue("s-1".into()))];
    fields.extend(reference.map(|value| FactField {
        role: 1,
        value: Some(value),
    }));
    let shipment = FactFamily {
        identity: Some(named("shipment")),
        dependencies: vec![named("order")],
        roles: vec![
            role("id", FactType::String, true),
            FactRole {
                target: Some(named("order")),
                ..role("order", FactType::RecordRef, false)
            },
        ],
        records: vec![FactRecord { fields }],
        ..Default::default()
    };
    FactInventory {
        contract_version: FACT_REFERENCE_CONTRACT_VERSION,
        families: vec![order, shipment],
    }
}

/// A reference to the order `(region, number)`.
fn to_order(region: &str, number: i32) -> FactValue {
    value(V::RecordRefValue(wire::FactRecordRef {
        key: vec![
            value(V::StringValue(region.into())),
            value(V::Int32Value(number)),
        ],
    }))
}

#[test]
fn indexing_reference_keys_can_be_interrupted() {
    let inventory = referring(Some(to_order("eu", 7)));
    let identities: HashMap<_, _> = inventory
        .families
        .iter()
        .map(|family| (identity(family.identity.as_ref().unwrap()), family))
        .collect();
    let shipment = &inventory.families[1];
    let name = identity(shipment.identity.as_ref().unwrap());
    let result = reference_targets(shipment, name, &identities, true, "shipment", &mut || {
        Err(FactError::Interrupted)
    });
    assert!(matches!(result, Err(FactError::Interrupted)));
}

/// A stored record reference resolves, inside its own inventory, to a keyed record that is
/// there; an inventory that holds one declares contract version 2, and one that declares 1 is
/// what it always was.
#[test]
fn a_stored_record_reference_names_a_keyed_record_of_the_same_inventory() {
    let held = referring(Some(to_order("eu", 7)));
    let read_back = read(&held.encode_to_vec()).unwrap();
    assert_eq!(read_back, held);
    // An optional reference may be missing: that is no reference, not a broken one.
    read(&referring(None).encode_to_vec()).unwrap();
    // A version-1 inventory holds no reference of any kind, and is read as before.
    let kept = inventory(family(vec![], false));
    assert_eq!(kept.contract_version, FACT_CONTRACT_VERSION);
    read(&kept.encode_to_vec()).unwrap();
    let refused = |inventory: FactInventory, problem: &str| {
        let error = read(&inventory.encode_to_vec()).unwrap_err();
        assert!(error.to_string().contains(problem), "{problem}: {error}");
    };
    let mut declared_one = held.clone();
    declared_one.contract_version = FACT_CONTRACT_VERSION;
    refused(declared_one, "contract version 1 does not have");
    let mut later = held.clone();
    later.contract_version = 3;
    refused(later, "is not the version this reader knows");

    // The record it names is not there: another key, a key of another arity, a member of
    // another type, a null member.
    let unresolved = "does not hold what the role declares";
    refused(referring(Some(to_order("us", 7))), unresolved);
    refused(referring(Some(to_order("eu", 8))), unresolved);
    let short = value(V::RecordRefValue(wire::FactRecordRef {
        key: vec![value(V::StringValue("eu".into()))],
    }));
    refused(referring(Some(short)), unresolved);
    let retyped = value(V::RecordRefValue(wire::FactRecordRef {
        key: vec![value(V::StringValue("eu".into())), value(V::Int64Value(7))],
    }));
    refused(referring(Some(retyped)), unresolved);
    let null_member = value(V::RecordRefValue(wire::FactRecordRef {
        key: vec![value(V::StringValue("eu".into())), value(V::NullValue(0))],
    }));
    refused(referring(Some(null_member)), unresolved);
    // Not a reference at all where the role declares one.
    refused(
        referring(Some(value(V::StringValue("eu".into())))),
        unresolved,
    );
    // A repeated reference role holds a list of them; two references are the same when their
    // keys are, so a unique role holds the same order once.
    let twice = value(V::ListValue(FactList {
        values: vec![to_order("eu", 7), to_order("eu", 7)],
    }));
    let mut repeated = referring(Some(twice));
    repeated.families[1].roles[1].is_repeated = true;
    read(&repeated.encode_to_vec()).unwrap();
    repeated.families[1].roles[1].is_unique = true;
    refused(repeated, unresolved);
    // Null where a reference would be: an optional single role holds it and refers to nothing;
    // a required role does not, and neither does an element of a repeated one.
    let null = || value(V::NullValue(0));
    read(&referring(Some(null())).encode_to_vec()).unwrap();
    let mut required = referring(Some(null()));
    required.families[1].roles[1].is_required = true;
    refused(required, unresolved);
    let mut required = referring(Some(to_order("eu", 7)));
    required.families[1].roles[1].is_required = true;
    read(&required.encode_to_vec()).unwrap();
    let mut items = referring(Some(value(V::ListValue(FactList {
        values: vec![to_order("eu", 7), null()],
    }))));
    items.families[1].roles[1].is_repeated = true;
    refused(items, unresolved);
    let mut whole = referring(Some(null()));
    whole.families[1].roles[1].is_repeated = true;
    refused(whole, unresolved);
}

/// What a reference role may refer to, and where a reference may appear: every rule a stored
/// family is held to, each with the inventory that breaks it.
#[test]
fn a_record_reference_needs_a_declared_stored_keyed_target_and_appears_nowhere_else() {
    let held = || referring(Some(to_order("eu", 7)));
    let refused = |inventory: FactInventory, problem: &str| {
        let error = read(&inventory.encode_to_vec()).unwrap_err();
        assert!(error.to_string().contains(problem), "{problem}: {error}");
    };
    let shipment = |change: &dyn Fn(&mut FactFamily)| {
        let mut inventory = held();
        change(&mut inventory.families[1]);
        inventory
    };
    refused(
        shipment(&|f| f.roles[1].target = None),
        "is a record reference that names no target",
    );
    refused(
        shipment(&|f| f.roles[0].target = f.roles[1].target.clone()),
        "names a target but is not a record reference",
    );
    refused(
        shipment(&|f| {
            f.roles[1].is_key = true;
            f.roles[1].is_required = true;
        }),
        "is a record reference and cannot be a key",
    );
    // The target is another family this inventory stores: not the family itself, not one the
    // inventory lacks, and not a definition a reader only derives from the graph.
    refused(
        shipment(&|f| f.roles[1].target = f.identity.clone()),
        "is not another family of this inventory",
    );
    refused(
        shipment(&|f| {
            let missing = FactIdentity {
                name: "invoice".into(),
                ..f.roles[1].target.clone().unwrap()
            };
            f.roles[1].target = Some(missing.clone());
            f.dependencies = vec![missing];
        }),
        "depends on definitions the inventory does not hold",
    );
    refused(
        shipment(&|f| {
            let derived = FactIdentity {
                namespace: CLASS_ORIGIN.0.into(),
                name: CLASS_ORIGIN.1.into(),
                version: CLASS_ORIGIN.2,
            };
            f.roles[1].target = Some(derived.clone());
            f.dependencies = vec![derived];
        }),
        "is not another family of this inventory",
    );
    refused(
        shipment(&|f| f.dependencies.clear()),
        "refers to a definition the family does not depend on",
    );
    let mut keyless = held();
    for role in &mut keyless.families[0].roles {
        role.is_key = false;
    }
    refused(keyless, "refers to a definition that has no key");

    // A reference where no role names its target: in a free value, in a list or a map inside
    // one, and as an element of a typed list.
    let free = |values: Vec<FactValue>| FactInventory {
        contract_version: FACT_REFERENCE_CONTRACT_VERSION,
        families: vec![family(values, false)],
    };
    let untyped = "does not hold what the role declares";
    refused(free(vec![to_order("eu", 7)]), untyped);
    refused(
        free(vec![value(V::ListValue(FactList {
            values: vec![to_order("eu", 7)],
        }))]),
        untyped,
    );
    refused(
        free(vec![value(V::MapValue(wire::FactMap {
            entries: vec![wire::FactEntry {
                name: "order".into(),
                value: Some(to_order("eu", 7)),
            }],
        }))]),
        untyped,
    );
    // A version-1 inventory holds none either, by the same check of the same values: no role
    // of it can name a target, so a reference in it is always one no role types.
    let mut declared_one = free(vec![to_order("eu", 7)]);
    declared_one.contract_version = FACT_CONTRACT_VERSION;
    refused(declared_one, untyped);
}

/// `graphite:method-declaration@1` is a definition both readers name and type alike and read
/// through a pattern: it is no family a reader derives, none an inventory stores, none another
/// record refers to, and asking `facts()` for it says so instead of answering "absent".
#[test]
fn a_specialized_definition_is_named_and_is_neither_derived_stored_referred_to_nor_selected() {
    let id = FactIdentity {
        namespace: METHOD_DECLARATION.0.into(),
        name: METHOD_DECLARATION.1.into(),
        version: METHOD_DECLARATION.2,
    };
    assert_eq!(METHOD_DECLARATION, ("graphite", "method-declaration", 1));
    assert_eq!(SPECIALIZED_DEFINITIONS, [METHOD_DECLARATION]);
    assert!(!DERIVED_DEFINITIONS.contains(&METHOD_DECLARATION));
    // Its key is the declaration's whole identity; the parameter types are an ordered list.
    let roles = definition_roles(METHOD_DECLARATION).unwrap();
    let stated: Vec<_> = roles
        .iter()
        .map(|r| {
            (
                r.name.as_str(),
                r.r#type,
                r.is_key,
                r.is_repeated && r.is_ordered,
            )
        })
        .collect();
    let string = FactType::String as i32;
    assert_eq!(
        stated,
        [
            ("class", string, true, false),
            ("name", string, true, false),
            ("descriptor", string, true, false),
            ("parameter_types", string, false, true),
            ("return_type", string, false, false),
        ]
    );
    assert!(roles.iter().all(|r| r.is_required));
    // No reader hands it out as a family's definition, with or without an inventory.
    assert!(definition(None, &id).is_none());
    assert!(definition(Some(&referring(None)), &id).is_none());
    let unavailable = selectable(&id).unwrap_err();
    assert!(
        unavailable.to_string().contains(
            "graphite:method-declaration@1 is not available through facts(): its records are \
             read one at a time by a pattern (MATCH (m:Method))"
        ),
        "{unavailable}"
    );
    // Every other identity is selectable: a derived one, a stored one, one nothing knows.
    for name in [
        "class-origin",
        "method-gap-enumeration",
        "method-declarations",
    ] {
        selectable(&FactIdentity {
            name: name.into(),
            ..id.clone()
        })
        .unwrap();
    }
    selectable(&FactIdentity {
        version: 2,
        ..id.clone()
    })
    .unwrap();

    let refused = |inventory: FactInventory, problem: &str| {
        let error = read(&inventory.encode_to_vec()).unwrap_err();
        assert!(error.to_string().contains(problem), "{problem}: {error}");
    };
    // A family stored under the identity, under either contract version.
    for version in [FACT_CONTRACT_VERSION, FACT_REFERENCE_CONTRACT_VERSION] {
        let mut stored = referring(None);
        stored.families.truncate(1);
        stored.families[0].identity = Some(id.clone());
        stored.contract_version = version;
        refused(
            stored,
            "graphite:method-declaration@1 is read from the graph's own records and cannot be stored",
        );
    }
    // A dependency on it, and a reference to it: nothing in an inventory can resolve either.
    let mut depending = referring(None);
    depending.families[1].dependencies.push(id.clone());
    refused(
        depending,
        "depends on definitions the inventory does not hold",
    );
    let mut referring_to = referring(Some(to_order("eu", 7)));
    referring_to.families[1].roles[1].target = Some(id.clone());
    referring_to.families[1].dependencies = vec![id];
    refused(
        referring_to,
        "depends on definitions the inventory does not hold",
    );
}

/// `graphite:method-body-gap@1`: the known method-body gaps of the domain a producer's statement
/// names. Each is listed with its recorded status, the reason that status stands for and no
/// more, and a reference to the statement; only a method shown to be in the domain is listed.
/// The JVM reader's `MethodBodyGapsTest` holds its reader to the same.
#[test]
fn the_known_gaps_of_the_attested_domain_are_listed_with_their_status_and_a_stated_reason() {
    let listed = [
        ("app.Service.now()V", "NATIVE"),
        ("app.Service.big()V", "ANALYZED_WITHOUT_CONTROL_FLOW"),
        ("app.Service.broken()V", "RESOLUTION_FAILED"),
        ("app.Service.heavy()V", "INCOMPLETE"),
        ("app.Shape.area()V", "ABSTRACT"),
        ("app.Hollow.stub()V", "NO_BODY"),
    ];
    let family = method_body_gap_family(listed.into_iter()).unwrap();
    // The statement's coverage: within the domain the list is every method not ANALYZED.
    assert_eq!(family.coverage, FactCoverage::Complete as i32);
    assert_eq!(family.roles, method_body_gap_roles());
    let statement = FactIdentity {
        namespace: METHOD_GAP_ENUMERATION.0.into(),
        name: METHOD_GAP_ENUMERATION.1.into(),
        version: METHOD_GAP_ENUMERATION.2,
    };
    assert_eq!(family.dependencies, std::slice::from_ref(&statement));
    let reference = family.roles.last().unwrap();
    assert_eq!(reference.name, "enumeration");
    assert_eq!(reference.r#type, FactType::RecordRef as i32);
    assert!(reference.is_required && !reference.is_key);
    assert_eq!(reference.target, Some(statement));
    let text = |record: &FactRecord, role: u32| {
        let field = record.fields.iter().find(|f| f.role == role).unwrap();
        match field.value.as_ref().unwrap().value.as_ref().unwrap() {
            V::StringValue(text) => text.clone(),
            V::RecordRefValue(reference) => match reference.key.as_slice() {
                [FactValue {
                    value: Some(V::StringValue(domain)),
                }] => format!("ref:{domain}"),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    };
    // In identity order. Three statuses have no bytecode of their own to read, one body was not
    // read, one was read in part, and one lacks only its branch scopes: no reason says more.
    let shown: Vec<_> = family
        .records
        .iter()
        .map(|record| (0..4).map(|role| text(record, role)).collect::<Vec<_>>())
        .collect();
    let domain = "ref:held-methods-of-analyzed-classes";
    assert_eq!(
        shown,
        [
            [
                "app.Hollow.stub()V",
                "NO_BODY",
                "no-analyzable-bytecode",
                domain
            ],
            [
                "app.Service.big()V",
                "ANALYZED_WITHOUT_CONTROL_FLOW",
                "control-flow-omitted",
                domain
            ],
            [
                "app.Service.broken()V",
                "RESOLUTION_FAILED",
                "body-not-read",
                domain
            ],
            [
                "app.Service.heavy()V",
                "INCOMPLETE",
                "body-partly-read",
                domain
            ],
            [
                "app.Service.now()V",
                "NATIVE",
                "no-analyzable-bytecode",
                domain
            ],
            [
                "app.Shape.area()V",
                "ABSTRACT",
                "no-analyzable-bytecode",
                domain
            ],
        ]
    );
    // No listed method: the family with no record, under the same coverage.
    let clean = method_body_gap_family(std::iter::empty()).unwrap();
    assert!(clean.records.is_empty());
    assert_eq!(clean.coverage, FactCoverage::Complete as i32);
    // A status the definition does not map is an error, never a guess; ANALYZED is no gap, and
    // no reason calls a body complete.
    for status in ["ANALYZED", "EXCLUDED_BY_SCOPE", "LATER_STATUS"] {
        let refused = method_body_gap_family([("app.Service.now()V", status)].into_iter());
        let message = refused.unwrap_err().to_string();
        assert!(
            message.contains(&format!(
                "has status {status}, which graphite:method-body-gap@1 does not classify"
            )),
            "{message}"
        );
    }
    for (_, status) in listed {
        assert!(!method_body_gap_reason(status).unwrap().contains("complete"));
    }
    // It is a derived definition: no inventory stores it.
    assert!(DERIVED_DEFINITIONS.contains(&METHOD_BODY_GAP));

    // Membership of the domain is shown or the method is outside it: the inventory holds the
    // method, and the evidence records its class as analysed.
    let held = |identity: &str| identity != "app.Service.unconvertible()V";
    let status = |class: &str| match class {
        "app.Service" | "app.Outer$Inner" => "ANALYZED",
        "app.Failed" => "RESOLUTION_FAILED",
        "other.Dropped" => "EXCLUDED_BY_SCOPE",
        "lib.Far" => "NOT_EXPANDED",
        _ => "EXTERNAL",
    };
    let inside = |identity: &str| in_method_gap_domain(identity, held, status);
    assert!(inside("app.Service.now()V"));
    assert!(inside("app.Service.<init>()V"));
    assert!(inside("app.Outer$Inner.run(Ljava/lang/Object;)V"));
    // A held method of a class that failed, of one the scope excluded, of one never expanded
    // and of one never loaded; a method of an analysed class the graph does not hold; and an
    // identity that names no class.
    for outside in [
        "app.Failed.kept()V",
        "other.Dropped.gone()V",
        "lib.Far.reach()V",
        "jdk.Unknown.call()V",
        "app.Service.unconvertible()V",
        "now()V",
        "app.Service.now",
    ] {
        assert!(!inside(outside), "{outside}");
    }
}
