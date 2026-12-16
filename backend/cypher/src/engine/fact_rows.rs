use super::{Executor, Source};
use crate::value::{NodeRef, SourceIdx, Value};
use crate::{CypherError, CypherResult};
use graphite_storage::facts::wire::fact_value::Value as WireValue;
use graphite_storage::facts::wire::{FactCoverage, FactFamily, FactIdentity, FactRole, FactValue};
use graphite_storage::facts::{FactError, FactReadStep};
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// What a selected graph says of a definition it does not hold: nothing, which is neither
/// "no such fact" nor "not recorded".
const ABSENT: &str = "ABSENT";

/// `facts(namespace, name, version)`: one map per selected graph, in the order the graphs were
/// selected, `{graphId, coverage, records}`. `coverage` is what the graph's producer claimed for
/// the definition: `COMPLETE` (the records are every fact of the definition in its input, so an
/// empty list says "none"), `UNKNOWN` (no claim: an empty list says nothing), or `ABSENT` (the
/// graph does not hold the definition at all). `records` is a list of maps from role name to
/// value, empty for an absent definition; a role a record lacks is not a key. A node reference
/// is a node of the graph the map belongs to.
pub(super) fn select(executor: &Executor, identity: &FactIdentity) -> CypherResult<Value> {
    // A definition read through a pattern is known and is not a family: an error, not `ABSENT`.
    graphite_storage::facts::selectable(identity)
        .map_err(|e| CypherError::runtime(e.to_string()))?;
    let mut graphs = Vec::with_capacity(executor.sources.len());
    let mut definitions = HashMap::new();
    for (index, source) in executor.sources.iter().enumerate() {
        // Opening a graph's evidence may do substantial work before the next record.
        executor.cancel.check_state()?;
        executor.tick()?;
        let family = family_of(executor, source, identity)?;
        let mut records = Vec::new();
        let coverage = match &family {
            None => ABSENT,
            Some(family) => {
                check_definitions(executor, source, family, &mut definitions)?;
                let targets = reference_targets(executor, source, family)?;
                // The list grows with the records the budget has let through: nothing is sized by
                // the family before a record is charged.
                for record in &family.records {
                    executor.tick()?;
                    let mut values = IndexMap::with_capacity(record.fields.len());
                    let mut key = Vec::new();
                    for field in &record.fields {
                        let role = &family.roles[field.role as usize];
                        let wire = field.value.as_ref().unwrap();
                        let projected = match targets.get(&field.role) {
                            Some(target) => reference(executor, index as SourceIdx, target, wire)?,
                            None => {
                                let tokens = role
                                    .is_key
                                    .then(|| key_member(&mut key, identity, &role.name));
                                value(executor, index as SourceIdx, wire, tokens)?
                            }
                        };
                        values.insert(role.name.clone(), projected);
                    }
                    records.push(Value::fact_map(values, key));
                }
                // Storage refuses a coverage the contract does not name.
                if family.coverage == FactCoverage::Complete as i32 {
                    "COMPLETE"
                } else {
                    "UNKNOWN"
                }
            }
        };
        graphs.push(Value::map(IndexMap::from([
            ("graphId".into(), Value::str(source.id.clone())),
            ("coverage".into(), Value::str(coverage)),
            ("records".into(), Value::list(records)),
        ])));
    }
    Ok(Value::list(graphs))
}

/// The family of `identity` in `source`. A stored family is borrowed from the graph after
/// its inventory is decoded and validated on first use. A family the graph derives from its metadata is built whole,
/// so the records it will build are charged to the query, and cancellation is polled, before
/// anything is allocated for them: a budget smaller than the metadata section ends the call
/// here, and the metadata of a large graph is never copied on behalf of a query that could not
/// read it.
fn family_of<'g>(
    executor: &Executor,
    source: &'g Source,
    identity: &FactIdentity,
) -> CypherResult<Option<std::borrow::Cow<'g, FactFamily>>> {
    for _ in 0..source.graph.derived_fact_records(identity).unwrap_or(0) {
        executor.tick()?;
    }
    with_inventory_checks(executor, &source.id, |check| {
        source.graph.fact_family_checked(identity, check)
    })
}

fn with_inventory_checks<T>(
    executor: &Executor,
    source_id: &str,
    read: impl FnOnce(&mut dyn FnMut(FactReadStep) -> Result<(), FactError>) -> Result<T, FactError>,
) -> CypherResult<T> {
    let mut interrupted = None;
    let result = read(&mut |step| {
        let checked = match step {
            // Lock retries are time-based, so check the deadline on every retry without charging work.
            FactReadStep::Waiting => executor.cancel.check_wait(),
            FactReadStep::Work => executor.tick(),
        };
        checked.map_err(|error| {
            interrupted = Some(error);
            FactError::Interrupted
        })
    });
    if let Some(error) = interrupted {
        return Err(error);
    }
    result.map_err(|error| CypherError::runtime(format!("{source_id}: {error}")))
}

type Definition = (Vec<FactRole>, HashSet<FactIdentity>);

fn check_definitions(
    executor: &Executor,
    source: &Source,
    selected: &FactFamily,
    definitions: &mut HashMap<FactIdentity, Definition>,
) -> CypherResult<()> {
    let identity = selected
        .identity
        .as_ref()
        .expect("storage validates family identity");
    check_definition(
        identity,
        &selected.roles,
        &selected.dependencies,
        definitions,
    )?;
    let mut visited = HashSet::from([identity.clone()]);
    let mut pending = selected.dependencies.clone();
    while let Some(id) = pending.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        executor.tick()?;
        // A dependency is compared by its definition alone: its records are not built for a
        // query that selected another family.
        let (roles, dependencies) = definition_of(executor, source, &id)?.ok_or_else(|| {
            CypherError::runtime(format!(
                "{}: missing fact dependency {}:{}@{}",
                source.id, id.namespace, id.name, id.version
            ))
        })?;
        check_definition(&id, &roles, &dependencies, definitions)?;
        pending.extend(dependencies);
    }
    Ok(())
}

/// The roles and dependencies of `identity` in `source`, without its records.
fn definition_of(
    executor: &Executor,
    source: &Source,
    identity: &FactIdentity,
) -> CypherResult<Option<(Vec<FactRole>, Vec<FactIdentity>)>> {
    with_inventory_checks(executor, &source.id, |check| {
        source.graph.prepare_fact_inventory(identity, check)?;
        source.graph.fact_definition(identity)
    })
}

/// What a record reference role refers to: the target's identity and the names of its key
/// roles, in role order, which is the order a reference holds their values in.
struct ReferenceTarget {
    identity: FactIdentity,
    key: Vec<String>,
}

/// The targets of `family`'s record reference roles, by role position.
fn reference_targets(
    executor: &Executor,
    source: &Source,
    family: &FactFamily,
) -> CypherResult<HashMap<u32, ReferenceTarget>> {
    let mut targets = HashMap::new();
    for (at, role) in family.roles.iter().enumerate() {
        let Some(identity) = role.target.as_ref() else {
            continue;
        };
        // Storage checked a stored family's targets; a derived family's are definitions this
        // build states. Either way the definition is there.
        let (roles, _) = definition_of(executor, source, identity)?.ok_or_else(|| {
            CypherError::runtime(format!(
                "{}: missing fact dependency {}:{}@{}",
                source.id, identity.namespace, identity.name, identity.version
            ))
        })?;
        let key = roles.into_iter().filter(|role| role.is_key);
        targets.insert(
            at as u32,
            ReferenceTarget {
                identity: identity.clone(),
                key: key.map(|role| role.name).collect(),
            },
        );
    }
    Ok(targets)
}

/// A record reference as a query sees it: the definition it refers to and the key of the
/// record, by the target's key role names, `{target: {namespace, name, version}, key: {...}}`.
/// Join within a graph using factKey() on the key map and target record. A repeated
/// role holds a list of references.
fn reference(
    executor: &Executor,
    source: SourceIdx,
    target: &ReferenceTarget,
    wire: &FactValue,
) -> CypherResult<Value> {
    executor.tick()?;
    match wire.value.as_ref().unwrap() {
        WireValue::ListValue(list) => Ok(Value::list(
            list.values
                .iter()
                .map(|element| reference(executor, source, target, element))
                .collect::<CypherResult<_>>()?,
        )),
        WireValue::RecordRefValue(record) => {
            let mut key = IndexMap::with_capacity(record.key.len());
            let mut tokens = Vec::new();
            for (name, member) in target.key.iter().zip(&record.key) {
                // A key member that is a node is a node of the graph that holds the record.
                let tokens = key_member(&mut tokens, &target.identity, name);
                key.insert(name.clone(), value(executor, source, member, Some(tokens))?);
            }
            let identity = &target.identity;
            Ok(Value::map(IndexMap::from([
                (
                    "target".into(),
                    Value::map(IndexMap::from([
                        ("namespace".into(), Value::str(identity.namespace.as_str())),
                        ("name".into(), Value::str(identity.name.as_str())),
                        ("version".into(), Value::Int(i64::from(identity.version))),
                    ])),
                ),
                ("key".into(), Value::fact_map(key, tokens)),
            ])))
        }
        // The one null the contract names, in an optional reference role.
        _ => Ok(Value::Null),
    }
}

fn check_definition(
    identity: &FactIdentity,
    roles: &[FactRole],
    stated: &[FactIdentity],
    definitions: &mut HashMap<FactIdentity, Definition>,
) -> CypherResult<()> {
    let dependencies = stated.iter().cloned().collect::<HashSet<_>>();
    if let Some((previous_roles, previous_dependencies)) = definitions.get(identity) {
        if previous_roles.as_slice() != roles || previous_dependencies != &dependencies {
            return Err(CypherError::runtime(format!(
                "Conflicting fact definitions for {}:{}@{}",
                identity.namespace, identity.name, identity.version
            )));
        }
    } else {
        definitions.insert(identity.clone(), (roles.to_vec(), dependencies));
    }
    Ok(())
}

// Storage validates field order and complete keys. The record and the reference
// both visit key members in definition order. No header means an unkeyed family.
fn key_member<'a>(
    tokens: &'a mut Vec<Value>,
    family: &FactIdentity,
    name: &str,
) -> &'a mut Vec<Value> {
    if tokens.is_empty() {
        tokens.extend([
            Value::str("fk1"),
            Value::str(family.namespace.as_str()),
            Value::str(family.name.as_str()),
            Value::str(family.version.to_string()),
        ]);
    }
    tokens.push(Value::str(name));
    tokens
}

// One token per string, never delimiter concatenation. Container counts frame
// their children, appended during the existing checked walk of the wire value.
fn key_tokens(tokens: &mut Vec<Value>, graph: &str, wire: &WireValue) {
    let text = |s: &str| Value::str(s);
    match wire {
        WireValue::NullValue(_) => tokens.push(text("null")),
        WireValue::BoolValue(v) => tokens.extend([text("bool"), Value::str(v.to_string())]),
        WireValue::Int32Value(v) => tokens.extend([text("i32"), Value::str(v.to_string())]),
        WireValue::Int64Value(v) => tokens.extend([text("i64"), Value::str(v.to_string())]),
        WireValue::Float32Value(v) => {
            tokens.extend([text("f32"), Value::str(format!("{:08x}", v.to_bits()))])
        }
        WireValue::Float64Value(v) => {
            tokens.extend([text("f64"), Value::str(format!("{:016x}", v.to_bits()))])
        }
        WireValue::StringValue(v) => tokens.extend([text("str"), text(v)]),
        WireValue::NodeValue(v) => {
            tokens.extend([text("node"), text(graph), Value::str(v.to_string())])
        }
        WireValue::EnumRefValue(v) => {
            tokens.extend([text("enum"), text(&v.enum_class), text(&v.enum_name)])
        }
        WireValue::ListValue(v) => {
            tokens.extend([text("list"), Value::str(v.values.len().to_string())])
        }
        WireValue::MapValue(v) => {
            tokens.extend([text("map"), Value::str(v.entries.len().to_string())])
        }
        WireValue::RecordRefValue(_) => unreachable!("a reference cannot be a key member"),
    }
}

fn value(
    executor: &Executor,
    source: SourceIdx,
    wire: &FactValue,
    mut key: Option<&mut Vec<Value>>,
) -> CypherResult<Value> {
    executor.tick()?;
    if let Some(tokens) = key.as_deref_mut() {
        key_tokens(
            tokens,
            &executor.sources[source as usize].id,
            wire.value.as_ref().unwrap(),
        );
    }
    // Storage validates all wire oneofs and fields before returning the family.
    Ok(match wire.value.as_ref().unwrap() {
        WireValue::NullValue(_) => Value::Null,
        WireValue::BoolValue(v) => Value::Bool(*v),
        WireValue::Int32Value(v) => Value::Int(i64::from(*v)),
        WireValue::Int64Value(v) => Value::Int(*v),
        WireValue::Float32Value(v) => Value::Float32(*v),
        WireValue::Float64Value(v) => Value::Float(*v),
        WireValue::StringValue(v) => Value::str(v.as_str()),
        WireValue::NodeValue(id) => Value::Node(NodeRef { source, id: *id }),
        // A reference is the value of a role that names its target and is projected with it
        // (`reference`); storage refuses one anywhere else.
        WireValue::RecordRefValue(_) => Value::Null,
        WireValue::EnumRefValue(v) => Value::map(IndexMap::from([
            ("enumClass".into(), Value::str(v.enum_class.as_str())),
            ("enumName".into(), Value::str(v.enum_name.as_str())),
        ])),
        WireValue::ListValue(list) => Value::list(
            list.values
                .iter()
                .map(|v| value(executor, source, v, key.as_deref_mut()))
                .collect::<CypherResult<_>>()?,
        ),
        WireValue::MapValue(map) => Value::map(
            map.entries
                .iter()
                .map(|entry| {
                    if let Some(tokens) = key.as_deref_mut() {
                        tokens.push(Value::str(entry.name.as_str()));
                    }
                    Ok((
                        entry.name.clone(),
                        value(
                            executor,
                            source,
                            entry.value.as_ref().unwrap(),
                            key.as_deref_mut(),
                        )?,
                    ))
                })
                .collect::<CypherResult<_>>()?,
        ),
    })
}

#[cfg(test)]
mod wait_tests {
    use super::*;
    use crate::engine::CancelToken;

    fn wait(executor: &Executor) -> CypherResult<()> {
        with_inventory_checks(executor, "g", |check| check(FactReadStep::Waiting))
    }

    #[test]
    fn waiting_checks_root_and_parent_deadlines_without_charging_either_budget() {
        let root = CancelToken::new();
        let parent = CancelToken::child_with_limits(root.clone(), 60_000, 1);
        let child = CancelToken::child_with_limits(parent.clone(), 60_000, 1);
        let executor = Executor::new(Vec::new(), false).with_cancel(child.clone());
        for _ in 0..3 {
            wait(&executor).unwrap();
        }
        // The one work unit in each bounded token is still available.
        child.check().unwrap();
        assert_eq!(parent.check(), Err(CypherError::BudgetExceeded(1)));
        wait(&executor).unwrap();
        root.cancel();
        assert_eq!(wait(&executor), Err(CypherError::Cancelled));

        let root = CancelToken::with_timeout(0);
        let executor = Executor::new(Vec::new(), false).with_cancel(root.clone());
        assert_eq!(wait(&executor), Err(CypherError::Timeout(0)));
        let child = CancelToken::child_with_limits(root, 60_000, 1);
        let executor = Executor::new(Vec::new(), false).with_cancel(child);
        assert_eq!(wait(&executor), Err(CypherError::Timeout(0)));
    }
}
