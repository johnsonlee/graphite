use super::{Executor, Source};
use crate::value::{NodeRef, SourceIdx, Value};
use crate::{CypherError, CypherResult};
use graphite_storage::facts::wire::fact_value::Value as WireValue;
use graphite_storage::facts::wire::{FactCoverage, FactFamily, FactIdentity, FactRole, FactValue};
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
    let mut graphs = Vec::with_capacity(executor.sources.len());
    let mut definitions = HashMap::new();
    for (index, source) in executor.sources.iter().enumerate() {
        executor.tick()?;
        let family = family_of(executor, source, identity)?;
        let mut records = Vec::new();
        let coverage = match &family {
            None => ABSENT,
            Some(family) => {
                check_definitions(executor, source, family, &mut definitions)?;
                // The list grows with the records the budget has let through: nothing is sized by
                // the family before a record is charged.
                for record in &family.records {
                    executor.tick()?;
                    let mut values = IndexMap::with_capacity(record.fields.len());
                    for field in &record.fields {
                        let name = &family.roles[field.role as usize].name;
                        values.insert(
                            name.clone(),
                            value(executor, index as SourceIdx, field.value.as_ref().unwrap())?,
                        );
                    }
                    records.push(Value::map(values));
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

/// The family of `identity` in `source`. A stored family is borrowed from the graph, which
/// decoded it when it was opened. A family the graph derives from its metadata is built whole,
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
    source
        .graph
        .fact_family(identity)
        .map_err(|e| CypherError::runtime(format!("{}: {e}", source.id)))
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
    check_definition(identity, selected, definitions)?;
    let mut visited = HashSet::from([identity.clone()]);
    let mut pending = selected.dependencies.clone();
    while let Some(id) = pending.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        executor.tick()?;
        let family = family_of(executor, source, &id)?.ok_or_else(|| {
            CypherError::runtime(format!(
                "{}: missing fact dependency {}:{}@{}",
                source.id, id.namespace, id.name, id.version
            ))
        })?;
        check_definition(&id, &family, definitions)?;
        pending.extend(family.dependencies.iter().cloned());
    }
    Ok(())
}

fn check_definition(
    identity: &FactIdentity,
    family: &FactFamily,
    definitions: &mut HashMap<FactIdentity, Definition>,
) -> CypherResult<()> {
    let dependencies = family.dependencies.iter().cloned().collect::<HashSet<_>>();
    if let Some((roles, previous_dependencies)) = definitions.get(identity) {
        if roles != &family.roles || previous_dependencies != &dependencies {
            return Err(CypherError::runtime(format!(
                "Conflicting fact definitions for {}:{}@{}",
                identity.namespace, identity.name, identity.version
            )));
        }
    } else {
        definitions.insert(identity.clone(), (family.roles.clone(), dependencies));
    }
    Ok(())
}

fn value(executor: &Executor, source: SourceIdx, wire: &FactValue) -> CypherResult<Value> {
    executor.tick()?;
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
        WireValue::EnumRefValue(v) => Value::map(IndexMap::from([
            ("enumClass".into(), Value::str(v.enum_class.as_str())),
            ("enumName".into(), Value::str(v.enum_name.as_str())),
        ])),
        WireValue::ListValue(list) => Value::list(
            list.values
                .iter()
                .map(|v| value(executor, source, v))
                .collect::<CypherResult<_>>()?,
        ),
        WireValue::MapValue(map) => Value::map(
            map.entries
                .iter()
                .map(|entry| {
                    Ok((
                        entry.name.clone(),
                        value(executor, source, entry.value.as_ref().unwrap())?,
                    ))
                })
                .collect::<CypherResult<_>>()?,
        ),
    })
}
