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

use prost_reflect::{DescriptorPool, DynamicMessage, Kind, MessageDescriptor};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use wire::fact_value::Value as V;

// The families this reader derives from what a graph already stores (`DerivedFactFamilies.kt`
// on the JVM): how its own metadata and completeness evidence become records.
#[path = "facts_derived.rs"]
mod derived;
pub(crate) use derived::{
    analysis_artifact_family, analysis_scope_family, artifact_dependency_family,
    class_analysis_gap_family, class_origin_family, duplicate_class_family, enum_family,
    in_method_gap_domain, method_analysis_gap_family, method_body_gap_family,
    synthetic_identity_family, type_relation_family,
};
use wire::{
    FactCoverage, FactFamily, FactIdentity, FactInventory, FactRecord, FactType, FactValue,
};

/// The contract of `ir/graphite_facts.proto` an inventory without a record reference declares,
/// which is every inventory written before the reference existed.
pub const FACT_CONTRACT_VERSION: u32 = 1;
/// The contract an inventory that holds a record reference declares. This build reads both.
pub const FACT_REFERENCE_CONTRACT_VERSION: u32 = 2;

/// The definition of `identity` as a reader that never builds its records needs it: its roles
/// and what it depends on. `stored` is the graph's own inventory, when it holds one; a
/// definition this file states (`schema/fact-definitions.txt`) is answered from there, and one
/// neither holds is `None`.
pub fn definition(
    stored: Option<&FactInventory>,
    id: &FactIdentity,
) -> Option<(Vec<wire::FactRole>, Vec<FactIdentity>)> {
    if DERIVED_DEFINITIONS.contains(&identity(id)) {
        let roles = definition_roles(identity(id))?;
        let dependencies = derived::dependencies(&roles);
        return Some((roles, dependencies));
    }
    let family = stored?
        .families
        .iter()
        .find(|family| family.identity.as_ref() == Some(id))?;
    Some((family.roles.clone(), family.dependencies.clone()))
}

/// Refuses `id` when it is a definition read through an access of its own (`specialized` in
/// `schema/fact-definitions.txt`). Such a family is known, so asking `facts()` for it is not
/// "the graph does not hold it": it is unavailable that way, and the answer says so.
pub fn selectable(id: &FactIdentity) -> Result<(), FactError> {
    if SPECIALIZED_DEFINITIONS.contains(&identity(id)) {
        let what = format!("{}:{}@{}", id.namespace, id.name, id.version);
        return fail(
            what,
            "is not available through facts(): its records are read one at a time by a pattern (MATCH (m:Method))",
        );
    }
    Ok(())
}

/// A fact inventory that is not what the contract defines, or that its graph does not bear out.
#[derive(Clone, Debug, thiserror::Error)]
pub enum FactError {
    #[error("fact inventory: {0}")]
    Invalid(String),
    #[error("fact inventory read interrupted")]
    Interrupted,
}

/// A checkpoint during a checked fact read.
pub enum FactReadStep {
    /// Waiting for another reader to finish initializing the inventory.
    Waiting,
    /// Processing fact data.
    Work,
}

fn fail<T>(what: impl std::fmt::Display, problem: &str) -> Result<T, FactError> {
    Err(FactError::Invalid(format!("{what} {problem}")))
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

/// Check declared field numbers without building a second, reflection-backed inventory.
fn require_known_fields(
    mut bytes: &[u8],
    message: &MessageDescriptor,
    depth: usize,
    check: &mut dyn FnMut() -> Result<(), FactError>,
) -> Result<(), FactError> {
    use prost::decode_length_delimiter;
    use prost::encoding::{decode_key, skip_field, DecodeContext, WireType};

    // Match prost's recursion bound, including for empty nested messages.
    if depth > 100 {
        return fail(message.name(), "exceeds the fact message nesting limit");
    }
    let malformed = |error| FactError::Invalid(format!("not a FactInventory message: {error}"));
    while !bytes.is_empty() {
        check()?;
        let (number, wire) = decode_key(&mut bytes).map_err(malformed)?;
        let Some(field) = message.get_field(number) else {
            return fail(
                message.name(),
                "carries fields the fact contract does not define",
            );
        };
        if let Kind::Message(nested) = field.kind() {
            if wire != WireType::LengthDelimited {
                return fail(field.name(), "does not carry a length-delimited message");
            }
            let length = decode_length_delimiter(&mut bytes).map_err(malformed)?;
            if length > bytes.len() {
                return fail(field.name(), "is truncated");
            }
            let (value, remaining) = bytes.split_at(length);
            require_known_fields(value, &nested, depth + 1, check)?;
            bytes = remaining;
        } else {
            skip_field(wire, number, &mut bytes, DecodeContext::default()).map_err(malformed)?;
        }
    }
    Ok(())
}

/// Decodes a serialized inventory and checks it as the contract says: every message for
/// fields the contract does not define, the contract version, and every family. `has_node`
/// says whether the graph holds a node id.
pub fn parse(bytes: &[u8], has_node: &dyn Fn(u32) -> bool) -> Result<FactInventory, FactError> {
    parse_checked(bytes, has_node, &mut || Ok(()))
}

pub(crate) fn parse_checked(
    bytes: &[u8],
    has_node: &dyn Fn(u32) -> bool,
    check: &mut dyn FnMut() -> Result<(), FactError>,
) -> Result<FactInventory, FactError> {
    use prost::Message;
    require_known_fields(bytes, inventory_descriptor(), 0, check)?;
    check()?;
    let inventory = FactInventory::decode(bytes)
        .map_err(|e| FactError::Invalid(format!("not a FactInventory message: {e}")))?;
    validate_inventory(&inventory, has_node, check)?;
    check()?;
    Ok(inventory)
}

/// Convert the standard protobuf JSON form carried by the JavaScript interchange to the
/// same checked, serialized inventory as IR imports. Its message descriptor is the wire schema.
pub(crate) fn encode_json(
    json: &serde_json::value::RawValue,
    has_node: &dyn Fn(u32) -> bool,
) -> Result<Vec<u8>, FactError> {
    let inventory: FactInventory = {
        let message = DynamicMessage::deserialize(
            inventory_descriptor().clone(),
            &mut serde_json::Deserializer::from_str(json.get()),
        )
        .map_err(|error| {
            FactError::Invalid(format!("not a FactInventory JSON message: {error}"))
        })?;
        message
            .transcode_to()
            .map_err(|error| FactError::Invalid(format!("not a FactInventory message: {error}")))?
    };
    encode_inventory(&inventory, has_node)
}

pub(crate) fn encode_inventory(
    inventory: &FactInventory,
    has_node: &dyn Fn(u32) -> bool,
) -> Result<Vec<u8>, FactError> {
    use prost::Message;
    validate_inventory(inventory, has_node, &mut || Ok(()))?;
    Ok(inventory.encode_to_vec())
}

fn validate_inventory(
    inventory: &FactInventory,
    has_node: &dyn Fn(u32) -> bool,
    check: &mut dyn FnMut() -> Result<(), FactError>,
) -> Result<(), FactError> {
    let version = inventory.contract_version;
    if version != FACT_CONTRACT_VERSION && version != FACT_REFERENCE_CONTRACT_VERSION {
        return fail(
            format_args!("contract version {version}"),
            "is not the version this reader knows",
        );
    }
    if inventory.families.is_empty() {
        return fail("the inventory", "holds no family");
    }
    let mut identities: HashMap<Identity, &FactFamily> = HashMap::new();
    for family in &inventory.families {
        check()?;
        let Some(id) = family.identity.as_ref() else {
            return fail("a family", "has no identity");
        };
        if identities.insert(identity(id), family).is_some() {
            return fail(
                format_args!("{}:{}@{}", id.namespace, id.name, id.version),
                "is given twice",
            );
        }
    }
    // A record reference is what version 2 adds, and it needs no pass of its own to keep out of
    // version 1: a reference is a value only of a role that names its target, so a version-1
    // inventory is refused where its roles are checked if it declares such a role, and where
    // its values are checked if a reference appears in one.
    let references = version == FACT_REFERENCE_CONTRACT_VERSION;
    for family in &inventory.families {
        check()?;
        check_family(family, &identities, references, has_node, check)?;
    }
    Ok(())
}

/// What a record reference role of a stored family refers to: the target's key role types, in
/// role order, and the keys of the records the target holds.
struct Target {
    key_types: Vec<FactType>,
    keys: HashSet<Vec<Same>>,
}

/// The targets of `family`'s record reference roles, by role position, checked as the contract
/// says for a stored family: a role refers to a record exactly when its type says so; the
/// target is another family of this same inventory (a definition a reader only derives is not
/// one a stored record can be checked against, so it is refused), it is one of the family's
/// dependencies, and it has a key.
fn reference_targets(
    family: &FactFamily,
    id: Identity,
    identities: &HashMap<Identity, &FactFamily>,
    references: bool,
    what: &str,
    check: &mut dyn FnMut() -> Result<(), FactError>,
) -> Result<HashMap<usize, Target>, FactError> {
    let mut targets = HashMap::new();
    for (at, role) in family.roles.iter().enumerate() {
        let reference = role.r#type == FactType::RecordRef as i32;
        // Every role that has nothing to do with a reference, which is every role of every
        // inventory written before the reference existed, is done here.
        if !reference && role.target.is_none() {
            continue;
        }
        let what = format!("{what}.{}", role.name);
        if !references {
            return fail(
                &what,
                "is a record reference, which contract version 1 does not have",
            );
        }
        let Some(target) = role.target.as_ref() else {
            return fail(&what, "is a record reference that names no target");
        };
        if !reference {
            return fail(&what, "names a target but is not a record reference");
        }
        if role.is_key {
            return fail(&what, "is a record reference and cannot be a key");
        }
        let named = identity(target);
        let Some(held) = identities.get(&named).filter(|_| named != id) else {
            return fail(
                &what,
                "refers to a definition that is not another family of this inventory",
            );
        };
        if !family.dependencies.iter().any(|d| identity(d) == named) {
            return fail(
                &what,
                "refers to a definition the family does not depend on",
            );
        }
        let key_roles: Vec<usize> = (0..held.roles.len())
            .filter(|&role| held.roles[role].is_key)
            .collect();
        if key_roles.is_empty() {
            return fail(&what, "refers to a definition that has no key");
        }
        let key_of = |record: &FactRecord| -> Vec<Same> {
            let fields = record.fields.iter();
            fields
                .filter(|field| key_roles.contains(&(field.role as usize)))
                .filter_map(|field| field.value.as_ref().map(same))
                .collect()
        };
        let mut keys = HashSet::new();
        for record in &held.records {
            check()?;
            keys.insert(key_of(record));
        }
        targets.insert(
            at,
            Target {
                key_types: key_roles
                    .iter()
                    .map(|&role| FactType::try_from(held.roles[role].r#type).unwrap_or_default())
                    .collect(),
                keys,
            },
        );
    }
    Ok(targets)
}

fn check_family(
    family: &FactFamily,
    identities: &HashMap<Identity, &FactFamily>,
    references: bool,
    has_node: &dyn Fn(u32) -> bool,
    check: &mut dyn FnMut() -> Result<(), FactError>,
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
    // Nor one read through an access of its own: a stored family under that identity would be a
    // second copy no reader consults, and a reference to it could not be resolved.
    if SPECIALIZED_DEFINITIONS.contains(&id) {
        return fail(
            &what,
            "is read from the graph's own records and cannot be stored",
        );
    }
    if FactCoverage::try_from(family.coverage).is_err() {
        return fail(&what, "has a coverage the contract does not name");
    }
    let held = |d: &FactIdentity| {
        DERIVED_DEFINITIONS.contains(&identity(d)) || identities.contains_key(&identity(d))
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
    let targets = reference_targets(family, id, identities, references, &what, check)?;
    let keyed = family.roles.iter().any(|r| r.is_key);
    let mut seen: HashSet<Vec<Same>> = HashSet::new();
    for (at, record) in family.records.iter().enumerate() {
        check()?;
        let what = format!("{what} record {at}");
        check_record(family, record, &what, &targets, has_node)?;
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
    targets: &HashMap<usize, Target>,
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
        // A reference role holds references to records its target holds, and nothing else
        // holds one: `holds` refuses a reference wherever no role types it.
        let target = targets.get(&(field.role as usize));
        let holds =
            |role_type: FactType, value: &FactValue, has_node: &dyn Fn(u32) -> bool| match target {
                Some(target) => refers(target, value, has_node),
                None => holds(role_type, value, has_node),
            };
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
            // An optional single reference may hold the contract's null: it refers to nothing,
            // so there is no key to resolve. A required one, and every element of a repeated
            // one, is a reference that resolves.
            Some(V::NullValue(null)) if target.is_some() => *null == 0 && !role.is_required,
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

/// Whether `value` is a reference to a record `target` holds: a key of the target's key roles,
/// each of that role's type and not null, that one of the target's records has. Null is not
/// one: only an optional single reference role may hold it (`check_record`).
fn refers(target: &Target, value: &FactValue, has_node: &dyn Fn(u32) -> bool) -> bool {
    let Some(V::RecordRefValue(reference)) = value.value.as_ref() else {
        return false;
    };
    reference.key.len() == target.key_types.len()
        && reference
            .key
            .iter()
            .zip(&target.key_types)
            .all(|(member, &role_type)| {
                !matches!(member.value, Some(V::NullValue(_))) && holds(role_type, member, has_node)
            })
        && target
            .keys
            .contains(&reference.key.iter().map(same).collect::<Vec<_>>())
}

/// Whether `value` is a value of `role_type`: null is one of every type, and nothing unset or
/// unnamed is a value. A record reference is a value of no type here: it is one only as the
/// value of a role that names its target (`refers`), never inside a free value.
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
        Some(V::RecordRefValue(_)) => false,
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
    /// A record reference: the key it names, value by value.
    RecordRef(Vec<Same>),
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
        Some(V::RecordRefValue(v)) => Same::RecordRef(v.key.iter().map(same).collect()),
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
