//! The graph's fact inventory: families of facts no node kind, edge family or metadata section
//! models, as `ir/graphite_facts.proto` defines them. The saved graph keeps the serialized
//! `FactInventory` in a format-4 `graph.metadata`; this module decodes it when opening a graph
//! that carries that inventory and applies the
//! contract's checks, which are the importer's.
//!
//! Two files are generated from the proto, checked in, and held to it together by
//! `facts_binding_tests.rs`: the typed binding (`facts_generated.rs`, `prost`) and the
//! descriptor of the same messages (`facts_descriptor.bin`). The contract has every reader
//! refuse a field it does not define, in any message. `prost` drops such a field on decoding,
//! so the bytes are also read through the descriptor (`prost-reflect`), which keeps unknown
//! fields where they can be found, before the typed message is trusted. Any encoding of the
//! message is read: protobuf has no canonical byte form.

#[allow(clippy::all, missing_docs)]
#[rustfmt::skip]
pub mod wire {
    include!("facts_generated.rs");
}

use prost_reflect::{DescriptorPool, DynamicMessage, ReflectMessage, Value};
use std::collections::HashSet;
use std::sync::OnceLock;
use wire::fact_value::Value as V;

// The families this reader derives from what a graph already stores (`DerivedFactFamilies.kt`
// on the JVM): how its own metadata and completeness evidence become records.
#[path = "facts_derived.rs"]
mod derived;
pub(crate) use derived::{
    analysis_scope_family, artifact_dependency_family, class_origin_family, duplicate_class_family,
    enum_family, method_analysis_gap_family, synthetic_identity_family,
};
use wire::{
    FactCoverage, FactFamily, FactIdentity, FactInventory, FactRecord, FactType, FactValue,
};

/// The contract of `ir/graphite_facts.proto` this build reads.
pub const FACT_CONTRACT_VERSION: u32 = 1;

/// A fact inventory that is not what the contract defines, or that its graph does not bear out.
#[derive(Debug, thiserror::Error)]
#[error("fact inventory: {0}")]
pub struct FactError(pub String);

fn fail<T>(what: impl std::fmt::Display, problem: &str) -> Result<T, FactError> {
    Err(FactError(format!("{what} {problem}")))
}

type Identity<'a> = (&'a str, &'a str, u32);

fn identity(id: &FactIdentity) -> Identity<'_> {
    (id.namespace.as_str(), id.name.as_str(), id.version)
}

// The definitions a graph provides from its own metadata (`schema/fact-definitions.txt`): the
// enum declarations every graph derives from its enum metadata, which are never stored.
include!("facts_definitions_generated.rs");

/// The one domain a producer enumerates (`MethodGapEnumeration.DOMAIN` on the JVM).
pub(crate) const METHOD_GAP_DOMAIN: &str = "held-methods-of-analyzed-classes";

/// `family`, a stored `graphite:method-gap-enumeration@1`, when it is exactly the statement the
/// JVM save writes about the evidence a graph binds: the stated roles, the claim, the two
/// definitions it is about, and one record whose `domain` is the one domain and whose
/// `evidence` is `binding` (the bound evidence's SHA-256 trailer; `None` when the graph binds
/// none). A family that differs in any of these says something else and is withheld; the JVM
/// reader holds it to the same (`MethodGapEnumeration.kt`).
pub(crate) fn bound_statement<'f>(
    family: &'f FactFamily,
    binding: Option<&str>,
) -> Option<&'f FactFamily> {
    let [record] = family.records.as_slice() else {
        return None;
    };
    let text = |role: u32| {
        let mut fields = record.fields.iter().filter(|field| field.role == role);
        match (
            fields.next()?.value.as_ref()?.value.as_ref()?,
            fields.next(),
        ) {
            (V::StringValue(text), None) => Some(text.as_str()),
            _ => None,
        }
    };
    let about: HashSet<Identity<'_>> = family.dependencies.iter().map(identity).collect();
    let exact = family.roles == method_gap_enumeration_roles()
        && family.coverage == FactCoverage::Complete as i32
        && about == HashSet::from([METHOD_ANALYSIS_GAP, ANALYSIS_SCOPE])
        && family.dependencies.len() == about.len()
        && record.fields.len() == family.roles.len()
        && text(0) == Some(METHOD_GAP_DOMAIN);
    let named = text(1)?;
    (exact && binding.is_some_and(|binding| binding.eq_ignore_ascii_case(named))).then_some(family)
}

/// The descriptor of the contract's messages, built on the first inventory a process reads.
fn inventory_descriptor() -> &'static prost_reflect::MessageDescriptor {
    static DESCRIPTOR: OnceLock<prost_reflect::MessageDescriptor> = OnceLock::new();
    DESCRIPTOR.get_or_init(|| {
        DescriptorPool::decode(include_bytes!("facts_descriptor.bin").as_slice())
            .expect("the checked-in descriptor is what the proto generates")
            .get_message_by_name("graphite.ir.v1.FactInventory")
            .expect("the descriptor defines the inventory")
    })
}

/// Refuses a message, anywhere in `message`, that carries a field the contract does not define.
fn require_known_fields(message: &DynamicMessage) -> Result<(), FactError> {
    if message.unknown_fields().next().is_some() {
        return fail(
            message.descriptor().name(),
            "carries fields the fact contract does not define",
        );
    }
    for (_, value) in message.fields() {
        match value {
            Value::Message(nested) => require_known_fields(nested)?,
            Value::List(values) => {
                for value in values {
                    if let Value::Message(nested) = value {
                        require_known_fields(nested)?;
                    }
                }
            }
            // The contract has no map field; a scalar holds no message.
            _ => {}
        }
    }
    Ok(())
}

/// Decodes a serialized inventory and checks it as the contract says: every message for
/// fields the contract does not define, the contract version, and every family. `has_node`
/// says whether the graph holds a node id.
pub fn parse(bytes: &[u8], has_node: &dyn Fn(u32) -> bool) -> Result<FactInventory, FactError> {
    use prost::Message;
    {
        // The descriptor's view of the bytes is dropped before the typed one is built, so a
        // large inventory is never held twice.
        let dynamic = DynamicMessage::decode(inventory_descriptor().clone(), bytes)
            .map_err(|e| FactError(format!("not a FactInventory message: {e}")))?;
        require_known_fields(&dynamic)?;
    }
    let inventory = FactInventory::decode(bytes)
        .map_err(|e| FactError(format!("not a FactInventory message: {e}")))?;
    validate_inventory(&inventory, has_node)?;
    Ok(inventory)
}

/// Convert the standard protobuf JSON form carried by the JavaScript interchange to the
/// same checked, serialized inventory as IR imports. Its message descriptor is the wire schema.
pub(crate) fn encode_json(
    json: &serde_json::value::RawValue,
    has_node: &dyn Fn(u32) -> bool,
) -> Result<Vec<u8>, FactError> {
    use prost::Message;
    let inventory: FactInventory = {
        let message = DynamicMessage::deserialize(
            inventory_descriptor().clone(),
            &mut serde_json::Deserializer::from_str(json.get()),
        )
        .map_err(|error| FactError(format!("not a FactInventory JSON message: {error}")))?;
        message
            .transcode_to()
            .map_err(|error| FactError(format!("not a FactInventory message: {error}")))?
    };
    validate_inventory(&inventory, has_node)?;
    Ok(inventory.encode_to_vec())
}

fn validate_inventory(
    inventory: &FactInventory,
    has_node: &dyn Fn(u32) -> bool,
) -> Result<(), FactError> {
    if inventory.contract_version != FACT_CONTRACT_VERSION {
        return fail(
            format_args!("contract version {}", inventory.contract_version),
            "is not the version this reader knows",
        );
    }
    if inventory.families.is_empty() {
        return fail("the inventory", "holds no family");
    }
    let mut identities: HashSet<Identity> = HashSet::new();
    for family in &inventory.families {
        let Some(id) = family.identity.as_ref() else {
            return fail("a family", "has no identity");
        };
        if !identities.insert(identity(id)) {
            return fail(
                format_args!("{}:{}@{}", id.namespace, id.name, id.version),
                "is given twice",
            );
        }
    }
    for family in &inventory.families {
        check_family(family, &identities, has_node)?;
    }
    Ok(())
}

fn check_family(
    family: &FactFamily,
    identities: &HashSet<Identity>,
    has_node: &dyn Fn(u32) -> bool,
) -> Result<(), FactError> {
    // `parse` refused a family without an identity.
    let id = identity(family.identity.as_ref().expect("checked by parse"));
    let what = format!("{}:{}@{}", id.0, id.1, id.2);
    if id.0.is_empty() || id.1.is_empty() || id.2 == 0 {
        return fail(&what, "is not an identity");
    }
    if DERIVED_DEFINITIONS.contains(&id) {
        return fail(
            &what,
            "is derived from the graph's metadata and cannot be stored",
        );
    }
    if FactCoverage::try_from(family.coverage).is_err() {
        return fail(&what, "has a coverage the contract does not name");
    }
    let held = |d: &FactIdentity| {
        DERIVED_DEFINITIONS.contains(&identity(d)) || identities.contains(&identity(d))
    };
    if family
        .dependencies
        .iter()
        .any(|d| identity(d) == id || !held(d))
    {
        return fail(&what, "depends on definitions the inventory does not hold");
    }
    let names: HashSet<&str> = family.roles.iter().map(|r| r.name.as_str()).collect();
    if family.roles.is_empty() || names.len() != family.roles.len() {
        return fail(&what, "names no role, or one twice");
    }
    for role in &family.roles {
        let known = matches!(FactType::try_from(role.r#type), Ok(t) if t != FactType::Unspecified);
        if role.name.is_empty() || !known {
            return fail(&what, "has a role without a name or a type");
        }
        if !role.is_repeated && (role.is_ordered || role.is_unique) {
            return fail(
                format_args!("{what}.{}", role.name),
                "is ordered or unique but not repeated",
            );
        }
        if role.is_key && (!role.is_required || role.is_repeated) {
            return fail(
                format_args!("{what}.{}", role.name),
                "is a key but not required and single",
            );
        }
    }
    let keyed = family.roles.iter().any(|r| r.is_key);
    let mut seen: HashSet<Vec<Same>> = HashSet::new();
    for (at, record) in family.records.iter().enumerate() {
        let what = format!("{what} record {at}");
        check_record(family, record, &what, has_node)?;
        // A family without a key role makes no claim about its records.
        if keyed {
            let key: Vec<Same> = record
                .fields
                .iter()
                .filter(|f| family.roles[f.role as usize].is_key)
                .filter_map(|f| f.value.as_ref().map(same))
                .collect();
            if !seen.insert(key) {
                return fail(&what, "repeats the key of an earlier record");
            }
        }
    }
    Ok(())
}

fn check_record(
    family: &FactFamily,
    record: &FactRecord,
    what: &str,
    has_node: &dyn Fn(u32) -> bool,
) -> Result<(), FactError> {
    // In role order, so no role has two fields; `at` walks the roles alongside the fields.
    let mut at = 0;
    for field in &record.fields {
        let role = field.role as usize;
        if role >= family.roles.len() || role < at {
            return fail(
                what,
                "names a role the definition does not have, or one out of order",
            );
        }
        if let Some(missing) = family.roles[at..role].iter().find(|r| r.is_required) {
            return fail(what, &format!("has no {}", missing.name));
        }
        at = role + 1;
    }
    if let Some(missing) = family.roles[at..].iter().find(|r| r.is_required) {
        return fail(what, &format!("has no {}", missing.name));
    }
    for field in &record.fields {
        let role = &family.roles[field.role as usize];
        // A role type that is not a known one was refused with the family's roles.
        let role_type = FactType::try_from(role.r#type).unwrap_or(FactType::Unspecified);
        let value = field.value.as_ref();
        let fits = match value.and_then(|v| v.value.as_ref()) {
            None => false,
            Some(V::ListValue(list)) if role.is_repeated => {
                list.values.iter().all(|v| holds(role_type, v, has_node))
                    // The canonical form of each element is built only for a role that asks.
                    && (!role.is_unique
                        || list.values.iter().map(same).collect::<HashSet<_>>().len()
                            == list.values.len())
            }
            Some(_) if role.is_repeated => false,
            Some(member) => {
                value.is_some_and(|v| holds(role_type, v, has_node))
                    && !(role.is_key && matches!(member, V::NullValue(_)))
            }
        };
        if !fits {
            return fail(
                format_args!("{what}.{}", role.name),
                "does not hold what the role declares",
            );
        }
    }
    Ok(())
}

/// Whether `value` is a value of `role_type`: null is one of every type, and nothing unset or
/// unnamed is a value.
fn holds(role_type: FactType, value: &FactValue, has_node: &dyn Fn(u32) -> bool) -> bool {
    let any = role_type == FactType::Value;
    match value.value.as_ref() {
        None => false,
        // The one null the contract names.
        Some(V::NullValue(null)) => *null == 0,
        Some(V::BoolValue(_)) => any || role_type == FactType::Bool,
        Some(V::Int32Value(_)) => any || role_type == FactType::Int32,
        Some(V::Int64Value(_)) => any || role_type == FactType::Int64,
        Some(V::Float32Value(_)) => any || role_type == FactType::Float32,
        Some(V::Float64Value(_)) => any || role_type == FactType::Float64,
        Some(V::StringValue(_)) => any || role_type == FactType::String,
        Some(V::EnumRefValue(_)) => any || role_type == FactType::EnumRef,
        Some(V::NodeValue(node)) => (any || role_type == FactType::Node) && has_node(*node),
        Some(V::ListValue(list)) => {
            any && list
                .values
                .iter()
                .all(|v| holds(FactType::Value, v, has_node))
        }
        Some(V::MapValue(map)) => {
            let names: HashSet<&str> = map.entries.iter().map(|e| e.name.as_str()).collect();
            any && names.len() == map.entries.len()
                && map.entries.iter().all(|e| {
                    e.value
                        .as_ref()
                        .is_some_and(|v| holds(FactType::Value, v, has_node))
                })
        }
    }
}

/// What two values must share to be the same value, as the contract defines it for keys and
/// unique roles: the same member and the same payload. Floats are held as their bits, so a
/// NaN is itself and 0.0 is not -0.0; `f32`'s own equality says otherwise on both counts,
/// and it has no `Hash`, which is why this is not the generated type.
#[derive(Debug, PartialEq, Eq, Hash)]
pub enum Same {
    Unset,
    Null,
    Bool(bool),
    Int32(i32),
    Int64(i64),
    Float32(u32),
    Float64(u64),
    String(String),
    EnumRef(String, String),
    Node(u32),
    List(Vec<Same>),
    Map(Vec<(String, Same)>),
}

#[cfg(test)]
#[path = "facts_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "facts_binding_tests.rs"]
mod binding_tests;

pub fn same(value: &FactValue) -> Same {
    match value.value.as_ref() {
        None => Same::Unset,
        Some(V::NullValue(_)) => Same::Null,
        Some(V::BoolValue(v)) => Same::Bool(*v),
        Some(V::Int32Value(v)) => Same::Int32(*v),
        Some(V::Int64Value(v)) => Same::Int64(*v),
        Some(V::Float32Value(v)) => Same::Float32(v.to_bits()),
        Some(V::Float64Value(v)) => Same::Float64(v.to_bits()),
        Some(V::StringValue(v)) => Same::String(v.clone()),
        Some(V::EnumRefValue(v)) => Same::EnumRef(v.enum_class.clone(), v.enum_name.clone()),
        Some(V::NodeValue(v)) => Same::Node(*v),
        Some(V::ListValue(list)) => Same::List(list.values.iter().map(same).collect()),
        Some(V::MapValue(map)) => Same::Map(
            map.entries
                .iter()
                .map(|e| {
                    (
                        e.name.clone(),
                        e.value.as_ref().map(same).unwrap_or(Same::Unset),
                    )
                })
                .collect(),
        ),
    }
}
