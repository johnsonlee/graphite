//! Structural selection independent of a frontend, persistence format or query transport.
use crate::registry::{check_value, normalized};
use crate::{
    invalid, DefinitionId, FactRecord, Registry, SchemaError, SchemaRegistry, Value, MAX_ELEMENTS,
};
use serde::{Deserialize, Serialize};

/// Predicates are conjunctive. Equality preserves scalar widths, float bit patterns,
/// opaque grammars and reference scopes; list order follows the declared role type.
/// Absent tests storage presence, never absence from the source program.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    Equals { role: String, value: Value },
    Present { role: String },
    Absent { role: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub definition: DefinitionId,
    /// Empty projects all roles. Projection never removes the scoped record identity.
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub predicates: Vec<Predicate>,
}

pub trait FactSelection {
    /// Validate the full input before filtering or projection. Corruption cannot be hidden
    /// by a predicate that would otherwise reject the row.
    fn select(&self, record: &FactRecord) -> Result<Option<FactRecord>, SchemaError>;
}

/// Callers composing snapshots must reconcile their selected definition closures first.
pub fn compile_selection(
    registry: &Registry,
    selection: Selection,
) -> Result<impl FactSelection + '_, SchemaError> {
    let definition = registry
        .definition(&selection.definition)
        .ok_or_else(|| SchemaError::MissingDefinition(selection.definition.clone()))?;
    if selection.roles.len() + selection.predicates.len() > MAX_ELEMENTS {
        return Err(SchemaError::Limit("selection size"));
    }
    let mut selection = selection;
    for role in &selection.roles {
        if !definition.roles.contains_key(role) {
            return Err(invalid(format!("unknown selected role: {role}")));
        }
    }
    let mut budget = MAX_ELEMENTS;
    for predicate in &mut selection.predicates {
        let (Predicate::Equals { role, .. }
        | Predicate::Present { role }
        | Predicate::Absent { role }) = &*predicate;
        let ty = &definition
            .roles
            .get(role)
            .ok_or_else(|| invalid(format!("unknown predicate role: {role}")))?
            .value_type;
        if let Predicate::Equals { value, .. } = predicate {
            check_value(value, ty, None, &mut budget)?;
            *value = normalized(value, ty);
        }
    }
    Ok(Compiled {
        registry,
        selection,
    })
}

struct Compiled<'a> {
    registry: &'a Registry,
    selection: Selection,
}

impl FactSelection for Compiled<'_> {
    fn select(&self, record: &FactRecord) -> Result<Option<FactRecord>, SchemaError> {
        if record.reference.definition != self.selection.definition {
            return Err(invalid("record belongs to a different selected definition"));
        }
        self.registry.validate_structure(record)?;
        let definition = self
            .registry
            .definition(&self.selection.definition)
            .expect("compiled definition");
        for predicate in &self.selection.predicates {
            let matches = match predicate {
                Predicate::Equals { role, value } => record.roles.get(role).is_some_and(|actual| {
                    normalized(actual, &definition.roles[role].value_type) == *value
                }),
                Predicate::Present { role } => record.roles.contains_key(role),
                Predicate::Absent { role } => !record.roles.contains_key(role),
            };
            if !matches {
                return Ok(None);
            }
        }
        Ok(Some(FactRecord {
            reference: record.reference.clone(),
            roles: record
                .roles
                .iter()
                .filter(|(role, _)| {
                    self.selection.roles.is_empty() || self.selection.roles.contains(role)
                })
                .map(|(role, value)| (role.clone(), value.clone()))
                .collect(),
        }))
    }
}
