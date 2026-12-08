use super::wire::fact_value::Value;
use super::wire::{
    FactCoverage, FactEnumRef, FactFamily, FactField, FactIdentity, FactList, FactRecord,
    FactRecordRef, FactRole, FactValue,
};
use super::{
    analysis_artifact_roles, analysis_scope_roles, artifact_dependency_roles, class_origin_roles,
    duplicate_class_roles, enum_declaration_roles, method_analysis_gap_roles,
    method_body_gap_roles, synthetic_identity_roles, FactError, Identity, ANALYSIS_ARTIFACT,
    ANALYSIS_SCOPE, ARTIFACT_DEPENDENCY, CLASS_ORIGIN, DUPLICATE_CLASS, ENUM_DECLARATION,
    METHOD_ANALYSIS_GAP, METHOD_BODY_GAP, SYNTHETIC_IDENTITY,
};
use crate::completeness::Scope;
use crate::node::AnyValue;
use crate::Graph;
use std::collections::BTreeMap;

pub(crate) fn enum_family<'a>(
    graph: &Graph,
    entries: impl Iterator<Item = (&'a str, &'a [AnyValue])>,
    check: &mut dyn FnMut() -> Result<(), FactError>,
) -> Result<FactFamily, FactError> {
    let mut entries: Vec<_> = entries.collect();
    // Match the JVM metadata adapter's key ordering, including non-BMP identifiers.
    entries.sort_unstable_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let records = entries
        .into_iter()
        .map(|(key, values)| {
            let (class, name) = key.rsplit_once('#').ok_or_else(|| {
                FactError::Invalid(format!("invalid enum declaration key {key:?}"))
            })?;
            Ok(FactRecord {
                fields: vec![
                    field(0, Value::StringValue(class.into())),
                    field(1, Value::StringValue(name.into())),
                    field(
                        2,
                        Value::ListValue(FactList {
                            values: arguments(graph, values, check)?,
                        }),
                    ),
                ],
            })
        })
        .collect::<Result<_, FactError>>()?;
    Ok(derived(ENUM_DECLARATION, enum_declaration_roles(), records))
}

/// A family this reader derives from the graph's metadata. Its definition is
/// `schema/fact-definitions.txt`'s, and each adapter builds its records in that role order.
/// No graph records whether its metadata is all its input held, so the coverage is unknown.
fn derived(id: Identity<'_>, roles: Vec<FactRole>, records: Vec<FactRecord>) -> FactFamily {
    FactFamily {
        identity: Some(FactIdentity {
            namespace: id.0.into(),
            name: id.1.into(),
            version: id.2,
        }),
        dependencies: dependencies(&roles),
        roles,
        coverage: FactCoverage::Unknown as i32,
        records,
    }
}

/// What a derived definition depends on: the definitions its record reference roles refer to,
/// each once, in role order. The definitions file states a target with its role, so this is
/// the dependency set and no second list has to agree with it.
pub(super) fn dependencies(roles: &[FactRole]) -> Vec<FactIdentity> {
    let mut targets: Vec<FactIdentity> = Vec::new();
    for target in roles.iter().filter_map(|role| role.target.as_ref()) {
        if !targets.contains(target) {
            targets.push(target.clone());
        }
    }
    targets
}

/// A recorded artifact dependency: source key, target key, weight.
type Dependency<'a> = (&'a str, &'a str, i32);
/// Its two keys, as [`utf16`] orders them.
type DependencyKey = (Vec<u16>, Vec<u16>);

/// A key as the JVM reader's sorted maps order it: by UTF-16 code unit.
fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// The origin of each class, as the metadata stores the strings: `(class, origin)`, one per
/// class (the last entry of a class is the one every reader answers with), in class order.
pub(crate) fn class_origin_family<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str)>,
) -> FactFamily {
    let origins: BTreeMap<Vec<u16>, (&str, &str)> = entries
        .map(|(class, origin)| (utf16(class), (class, origin)))
        .collect();
    let records = origins
        .into_values()
        .map(|(class, origin)| FactRecord {
            fields: vec![
                field(0, Value::StringValue(class.into())),
                field(1, Value::StringValue(origin.into())),
            ],
        })
        .collect();
    derived(CLASS_ORIGIN, class_origin_roles(), records)
}

/// One type hierarchy table of the metadata as it is stored: `(type, the types its entry
/// lists)`, one record per entry in type order. An entry that lists none is a record with an
/// empty list, which is not a type without an entry. A type the table lists twice keeps its
/// last entry, the one every reader's lookup answers with; the list is a set, in name order.
pub(crate) fn type_relation_family<'a>(
    id: Identity<'_>,
    roles: Vec<FactRole>,
    entries: impl Iterator<Item = (&'a str, Vec<&'a str>)>,
) -> FactFamily {
    let entries: BTreeMap<Vec<u16>, (&str, Vec<&str>)> = entries
        .map(|(name, related)| (utf16(name), (name, related)))
        .collect();
    let records = entries
        .into_values()
        .map(|(name, mut related)| {
            related.sort_unstable_by_key(|text| utf16(text));
            related.dedup();
            let values = related.into_iter().map(|text| FactValue {
                value: Some(Value::StringValue(text.into())),
            });
            FactRecord {
                fields: vec![
                    field(0, Value::StringValue(name.into())),
                    field(
                        1,
                        Value::ListValue(FactList {
                            values: values.collect(),
                        }),
                    ),
                ],
            }
        })
        .collect();
    derived(id, roles, records)
}

/// The artifact dependencies the metadata records, field for field: `(source key, target key,
/// weight)`, one per pair, by source key and then target key. The keys are the producer's own,
/// not class origins, and the weight is the producer's count (`schema/fact-definitions.txt`).
pub(crate) fn artifact_dependency_family<'a>(
    entries: impl Iterator<Item = Dependency<'a>>,
) -> FactFamily {
    // One record per pair of keys: a pair the metadata lists twice keeps its last weight.
    let dependencies: BTreeMap<DependencyKey, Dependency<'_>> = entries
        .map(|(from, to, weight)| ((utf16(from), utf16(to)), (from, to, weight)))
        .collect();
    let records = dependencies
        .into_values()
        .map(|(from, to, weight)| FactRecord {
            fields: vec![
                field(0, Value::StringValue(from.into())),
                field(1, Value::StringValue(to.into())),
                field(2, Value::Int32Value(weight)),
            ],
        })
        .collect();
    derived(ARTIFACT_DEPENDENCY, artifact_dependency_roles(), records)
}

/// The scope the completeness evidence is relative to, field for field: one record when the
/// graph holds the evidence, none when it does not. A field the build had no value for is
/// left out of the record.
pub(crate) fn analysis_scope_family(scope: Option<&Scope>) -> FactFamily {
    let strings = |values: &[String]| {
        Value::ListValue(FactList {
            values: values
                .iter()
                .map(|text| FactValue {
                    value: Some(Value::StringValue(text.clone())),
                })
                .collect(),
        })
    };
    let records = scope
        .map(|scope| {
            let sha256 = scope.android_platform_sha256.clone();
            let fields = [
                Some(field(0, strings(&scope.include_packages))),
                Some(field(1, strings(&scope.exclude_packages))),
                Some(field(2, Value::BoolValue(scope.include_libraries))),
                Some(field(3, strings(&scope.library_filters))),
                sha256.map(|digest| field(4, Value::StringValue(digest))),
                Some(field(5, strings(&scope.dependency_artifacts))),
                Some(field(6, strings(&scope.dependency_packages))),
                scope
                    .dependency_reachable
                    .map(|budget| field(7, Value::Int32Value(budget))),
                Some(field(8, strings(&scope.dependency_roots))),
            ];
            FactRecord {
                fields: fields.into_iter().flatten().collect(),
            }
        })
        .into_iter()
        .collect();
    derived(ANALYSIS_SCOPE, analysis_scope_roles(), records)
}

/// The methods the completeness evidence records with a status other than `ANALYZED`, as it
/// records them: `(identity, status, message)`, in identity order. The status is the
/// evidence's name for it and is passed on unread.
pub(crate) fn method_analysis_gap_family<'a>(
    methods: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
) -> FactFamily {
    let mut methods: Vec<_> = methods.collect();
    methods.sort_unstable_by_key(|(identity, _, _)| utf16(identity));
    let records = methods
        .into_iter()
        .map(|(identity, status, message)| {
            let fields = [
                Some(field(0, Value::StringValue(identity.into()))),
                Some(field(1, Value::StringValue(status.into()))),
                message.map(|text| field(2, Value::StringValue(text.into()))),
            ];
            FactRecord {
                fields: fields.into_iter().flatten().collect(),
            }
        })
        .collect();
    derived(METHOD_ANALYSIS_GAP, method_analysis_gap_roles(), records)
}

/// The classes the completeness evidence records with a status other than `ANALYZED`, as it
/// records them: `(class, status)`, in class order. The caller passes only those; the status
/// is the evidence's name for it and is passed on unread.
pub(crate) fn class_analysis_gap_family<'a>(
    classes: impl Iterator<Item = (&'a str, &'a str)>,
) -> FactFamily {
    let mut classes: Vec<_> = classes.collect();
    classes.sort_unstable_by_key(|(class, _)| utf16(class));
    let records = classes
        .into_iter()
        .map(|(class, status)| FactRecord {
            fields: vec![
                field(0, Value::StringValue(class.into())),
                field(1, Value::StringValue(status.into())),
            ],
        })
        .collect();
    derived(
        super::CLASS_ANALYSIS_GAP,
        super::class_analysis_gap_roles(),
        records,
    )
}

/// The known method-body gaps of the domain a graph's producer statement names: `(identity,
/// status)` of each listed method the caller has shown to be in that domain, in identity order.
/// The caller builds this only for a graph that answers the statement, so the family's coverage
/// is the statement's and each record refers to the statement's record. A status the definition
/// does not map to a reason is an error, never a guess.
pub(crate) fn method_body_gap_family<'a>(
    gaps: impl Iterator<Item = (&'a str, &'a str)>,
) -> Result<FactFamily, FactError> {
    let mut gaps: Vec<_> = gaps.collect();
    gaps.sort_unstable_by_key(|(identity, _)| utf16(identity));
    let records = gaps
        .into_iter()
        .map(|(identity, status)| {
            let reason = super::method_body_gap_reason(status).ok_or_else(|| {
                FactError::Invalid(format!(
                    "method {identity} has status {status}, which graphite:method-body-gap@1 does not classify"
                ))
            })?;
            Ok(FactRecord {
                fields: vec![
                    field(0, Value::StringValue(identity.into())),
                    field(1, Value::StringValue(status.into())),
                    field(2, Value::StringValue(reason.into())),
                    field(
                        3,
                        Value::RecordRefValue(FactRecordRef {
                            key: vec![FactValue {
                                value: Some(Value::StringValue(super::METHOD_GAP_DOMAIN.into())),
                            }],
                        }),
                    ),
                ],
            })
        })
        .collect::<Result<_, FactError>>()?;
    let mut family = derived(METHOD_BODY_GAP, method_body_gap_roles(), records);
    family.coverage = FactCoverage::Complete as i32;
    Ok(family)
}

/// Whether the listed method `identity` is in the domain a producer's statement names: the
/// graph's method inventory holds it (`held`), and the evidence records its class as analysed
/// (`class_status`). Both are shown or the method is outside: a listed method of an excluded,
/// unexpanded or failed class, and one the graph does not hold, are not in a bounded claim.
pub(crate) fn in_method_gap_domain<'a>(
    identity: &str,
    held: impl Fn(&str) -> bool,
    class_status: impl Fn(&str) -> &'a str,
) -> bool {
    class_of_method(identity).is_some_and(|class| class_status(class) == "ANALYZED")
        && held(identity)
}

/// The class of a method identity (`class.name(descriptor)return`): what stands before the
/// last `.` ahead of the descriptor. A method name holds no `.`.
fn class_of_method(identity: &str) -> Option<&str> {
    let name_end = identity.find('(')?;
    identity[..name_end].rfind('.').map(|at| &identity[..at])
}

/// The artifacts the completeness evidence lists, as it records them: `(name, role, whether
/// versioned class entries were seen)`, in name order. Each value is passed on unread: the name
/// is the producer's string, the role the evidence's name for it.
pub(crate) fn analysis_artifact_family<'a>(
    artifacts: impl Iterator<Item = (&'a str, &'a str, bool)>,
) -> FactFamily {
    let mut artifacts: Vec<_> = artifacts.collect();
    artifacts.sort_unstable_by_key(|(name, _, _)| utf16(name));
    let records = artifacts
        .into_iter()
        .map(|(name, role, multi_release)| FactRecord {
            fields: vec![
                field(0, Value::StringValue(name.into())),
                field(1, Value::StringValue(role.into())),
                field(2, Value::BoolValue(multi_release)),
            ],
        })
        .collect();
    derived(ANALYSIS_ARTIFACT, analysis_artifact_roles(), records)
}

/// The synthetic identities the metadata records: `(member, fingerprint bytes)`, one per member
/// (the last entry of a member is the one the JVM reader answers with), in member order. The
/// member is the producer's key as stored and the identity its fingerprint as lower-case
/// hexadecimal digits, which is how `Graph.syntheticIdentity` spells it.
pub(crate) fn synthetic_identity_family<'a>(
    entries: impl Iterator<Item = (&'a str, &'a [u8])>,
) -> FactFamily {
    let identities: BTreeMap<Vec<u16>, (&str, &[u8])> = entries
        .map(|(member, fingerprint)| (utf16(member), (member, fingerprint)))
        .collect();
    let records = identities
        .into_values()
        .map(|(member, fingerprint)| {
            let hex: String = fingerprint.iter().map(|b| format!("{b:02x}")).collect();
            FactRecord {
                fields: vec![
                    field(0, Value::StringValue(member.into())),
                    field(1, Value::StringValue(hex)),
                ],
            }
        })
        .collect();
    derived(SYNTHETIC_IDENTITY, synthetic_identity_roles(), records)
}

/// The class names the completeness evidence records as defined by more than one archive:
/// `(class, sources)`, one per class, in class order, the sources in the order the evidence
/// records them. That order is the producer's and is passed on unread.
///
/// `origin_of` answers the origin the same graph recorded for a class, when it recorded one. A
/// record refers to its class's `class-origin` record exactly when that origin is one of its
/// sources: the reference is the key of that record, which is the class. A class without a
/// recorded origin, or whose origin is not among its sources, has no such role. Where the
/// origin stands in the list is not looked at.
pub(crate) fn duplicate_class_family<'a>(
    entries: impl Iterator<Item = (&'a str, &'a [String])>,
    origin_of: impl Fn(&str) -> Option<&'a str>,
) -> FactFamily {
    let classes: BTreeMap<Vec<u16>, (&str, &[String])> = entries
        .map(|(class, sources)| (utf16(class), (class, sources)))
        .collect();
    let records = classes
        .into_values()
        .map(|(class, sources)| {
            let listed = sources
                .iter()
                .map(|source| FactValue {
                    value: Some(Value::StringValue(source.clone())),
                })
                .collect();
            let mut fields = vec![
                field(0, Value::StringValue(class.into())),
                field(1, Value::ListValue(FactList { values: listed })),
            ];
            let origin = origin_of(class).filter(|origin| sources.iter().any(|s| s == origin));
            if origin.is_some() {
                let key = vec![FactValue {
                    value: Some(Value::StringValue(class.into())),
                }];
                fields.push(field(2, Value::RecordRefValue(FactRecordRef { key })));
            }
            FactRecord { fields }
        })
        .collect();
    derived(DUPLICATE_CLASS, duplicate_class_roles(), records)
}

fn field(role: u32, value: Value) -> FactField {
    FactField {
        role,
        value: Some(FactValue { value: Some(value) }),
    }
}

fn arguments(
    graph: &Graph,
    values: &[AnyValue],
    check: &mut dyn FnMut() -> Result<(), FactError>,
) -> Result<Vec<FactValue>, FactError> {
    let mut projected = Vec::new();
    for v in values {
        check()?;
        let value = match v {
            AnyValue::Int(v) => Value::Int32Value(*v),
            AnyValue::Long(v) => Value::Int64Value(*v),
            AnyValue::Str(id) => Value::StringValue(graph.str(*id).into()),
            AnyValue::Float(v) => Value::Float32Value(*v),
            AnyValue::Double(v) => Value::Float64Value(*v),
            AnyValue::Bool(v) => Value::BoolValue(*v),
            AnyValue::Null => Value::NullValue(0),
            AnyValue::EnumRef {
                enum_class,
                enum_name,
            } => Value::EnumRefValue(FactEnumRef {
                enum_class: graph.str(*enum_class).into(),
                enum_name: graph.str(*enum_name).into(),
            }),
            AnyValue::List(elements) => Value::ListValue(FactList {
                values: arguments(graph, elements, check)?,
            }),
        };
        projected.push(FactValue { value: Some(value) });
    }
    Ok(projected)
}
