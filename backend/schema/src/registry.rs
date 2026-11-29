use crate::{
    invalid, name, visit_tree_leaves, Definition, DefinitionId, FactRecord, RecordRef, Role,
    SchemaError, TreeToken, Value, ValueType,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MAX_VALUE_DEPTH: usize = 32;
pub const MAX_ELEMENTS: usize = 65_536;

pub trait SchemaRegistry {
    fn definition(&self, id: &DefinitionId) -> Option<&Definition>;
}

/// Lookups must include the concrete output scope, even for legacy node IDs.
/// Implementations index the whole submitted inventory before checking forward
/// references. An unavailable external scope cannot validate a concrete reference.
pub trait ReferenceResolver {
    fn has_record(&self, reference: &RecordRef) -> bool;
    fn has_node(&self, scope: &str, id: u32) -> bool;
}

pub trait RecordValidator {
    fn validate_record(
        &self,
        record: &FactRecord,
        resolver: &dyn ReferenceResolver,
    ) -> Result<(), SchemaError>;
}

#[derive(Clone, Debug, Default)]
pub struct Registry {
    definitions: BTreeMap<DefinitionId, Definition>,
}

impl SchemaRegistry for Registry {
    fn definition(&self, id: &DefinitionId) -> Option<&Definition> {
        self.definitions.get(id)
    }
}

impl Registry {
    pub fn new(definitions: impl IntoIterator<Item = Definition>) -> Result<Self, SchemaError> {
        let mut result = Self::default();
        for definition in definitions {
            check_definition(&definition)?;
            match result.definitions.get(&definition.id) {
                Some(previous) if previous != &definition => {
                    return Err(SchemaError::Conflict(definition.id));
                }
                Some(_) => continue,
                None => {
                    if result.definitions.len() >= MAX_ELEMENTS {
                        return Err(SchemaError::Limit("definition count"));
                    }
                    result.definitions.insert(definition.id.clone(), definition);
                }
            }
        }
        for definition in result.definitions.values() {
            for id in &definition.dependencies {
                if result.definition(id).is_none() {
                    return Err(SchemaError::MissingDefinition(id.clone()));
                }
            }
        }
        Ok(result)
    }

    pub fn definitions(&self) -> impl ExactSizeIterator<Item = &Definition> {
        self.definitions.values()
    }

    /// Compare only the requested definitions and the transitive definitions
    /// they depend on. An unrelated conflict does not invalidate either source.
    pub fn compose(inputs: &[&Self], selected: &[DefinitionId]) -> Result<Self, SchemaError> {
        Self::compose_controlled(inputs, selected, || Ok::<_, SchemaError>(()))
    }

    pub fn compose_controlled<E: From<SchemaError>>(
        inputs: &[&Self],
        selected: &[DefinitionId],
        mut checkpoint: impl FnMut() -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut chosen = BTreeMap::new();
        let mut pending: BTreeSet<_> = selected.iter().cloned().collect();
        while let Some(id) = pending.pop_first() {
            checkpoint()?;
            if chosen.contains_key(&id) {
                continue;
            }
            let mut first = None;
            for input in inputs {
                checkpoint()?;
                if let Some(definition) = input.definition(&id) {
                    if first.is_some_and(|previous| previous != definition) {
                        return Err(SchemaError::Conflict(id).into());
                    }
                    first = Some(definition);
                }
            }
            let first = first.ok_or_else(|| E::from(SchemaError::MissingDefinition(id.clone())))?;
            if chosen.len() >= MAX_ELEMENTS {
                return Err(SchemaError::Limit("definition count").into());
            }
            for dependency in &first.dependencies {
                checkpoint()?;
                if !chosen.contains_key(dependency) {
                    pending.insert(dependency.clone());
                }
            }
            chosen.insert(id, first.clone());
        }
        Ok(Self {
            definitions: chosen,
        })
    }

    pub fn validate_structure(&self, record: &FactRecord) -> Result<(), SchemaError> {
        self.check_record(record, None)
    }

    /// Within the same scope and definition, these values form the semantic key.
    /// None selects the explicit occurrence ID. Compare this key as well as the
    /// opaque record ID when validating uniqueness over a complete inventory.
    pub fn identity_values(&self, record: &FactRecord) -> Result<Option<Vec<Value>>, SchemaError> {
        self.validate_structure(record)?;
        let definition = &self.definitions[&record.reference.definition];
        if definition.identity.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            definition
                .identity
                .iter()
                .map(|role| normalized(&record.roles[role], &definition.roles[role].value_type))
                .collect(),
        ))
    }

    fn check_record(
        &self,
        record: &FactRecord,
        resolver: Option<&dyn ReferenceResolver>,
    ) -> Result<(), SchemaError> {
        record.reference.validate()?;
        self.check_roles(&record.reference.definition, &record.roles, resolver)
    }

    pub(crate) fn check_roles(
        &self,
        id: &DefinitionId,
        roles: &BTreeMap<String, crate::Value>,
        resolver: Option<&dyn ReferenceResolver>,
    ) -> Result<(), SchemaError> {
        let def = self
            .definition(id)
            .ok_or_else(|| SchemaError::MissingDefinition(id.clone()))?;
        let mut budget = MAX_ELEMENTS;
        check_fields(&def.roles, roles, resolver, &mut budget)
    }
}

impl RecordValidator for Registry {
    fn validate_record(
        &self,
        record: &FactRecord,
        resolver: &dyn ReferenceResolver,
    ) -> Result<(), SchemaError> {
        self.check_record(record, Some(resolver))
    }
}

fn consume(budget: &mut usize, count: usize) -> Result<(), SchemaError> {
    *budget = budget
        .checked_sub(count)
        .ok_or(SchemaError::Limit("fields and values per item"))?;
    Ok(())
}

fn check_definition(def: &Definition) -> Result<(), SchemaError> {
    def.id.validate()?;
    if def.meaning.trim().is_empty() {
        return Err(invalid("missing definition meaning"));
    }
    if def.meaning.len() > crate::MAX_WIRE_BYTES || def.dependencies.len() > MAX_ELEMENTS {
        return Err(SchemaError::Limit("definition size"));
    }
    let mut keys = BTreeSet::new();
    for role in &def.identity {
        if !keys.insert(role) || !def.roles.get(role).is_some_and(|r| r.required) {
            return Err(invalid(format!(
                "identity role {role:?} must be unique and required"
            )));
        }
    }
    for id in &def.dependencies {
        id.validate()?;
    }
    let mut budget = MAX_ELEMENTS;
    for (key, role) in &def.roles {
        name(key)?;
        check_type(
            &role.value_type,
            &|id| id == &def.id || def.dependencies.contains(id),
            1,
            &mut budget,
        )?;
    }
    Ok(())
}

pub(crate) fn check_type(
    ty: &ValueType,
    allowed_ref: &impl Fn(&DefinitionId) -> bool,
    depth: usize,
    budget: &mut usize,
) -> Result<(), SchemaError> {
    consume(budget, 1)?;
    if depth > MAX_VALUE_DEPTH {
        return Err(SchemaError::Limit("value type nesting depth"));
    }
    match ty {
        ValueType::Nullable { inner } => check_type(inner, allowed_ref, depth + 1, budget)?,
        ValueType::List { element, .. } => check_type(element, allowed_ref, depth + 1, budget)?,
        ValueType::Opaque { grammar } => name(grammar)?,
        ValueType::RecordRef { definition } => {
            if !allowed_ref(definition) {
                return Err(invalid(format!(
                    "reference type {definition:?} missing from declared dependencies"
                )));
            }
        }
        ValueType::ListTree { variants } => {
            if variants.is_empty() {
                return Err(invalid("list tree requires a leaf variant"));
            }
            for (variant, ty) in variants {
                name(variant)?;
                check_type(ty, allowed_ref, depth + 1, budget)?;
            }
        }
        ValueType::Record { fields } => {
            for (key, field) in fields {
                name(key)?;
                check_type(&field.value_type, allowed_ref, depth + 1, budget)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_fields(
    roles: &BTreeMap<String, Role>,
    values: &BTreeMap<String, Value>,
    resolver: Option<&dyn ReferenceResolver>,
    budget: &mut usize,
) -> Result<(), SchemaError> {
    for (name, role) in roles {
        if role.required && !values.contains_key(name) {
            return Err(invalid(format!("missing required role {name:?}")));
        }
    }
    for (name, value) in values {
        let role = roles
            .get(name)
            .ok_or_else(|| invalid(format!("unknown role {name:?}")))?;
        check_value(value, &role.value_type, resolver, budget)?;
    }
    Ok(())
}

pub(crate) fn check_value(
    value: &Value,
    ty: &ValueType,
    resolver: Option<&dyn ReferenceResolver>,
    budget: &mut usize,
) -> Result<(), SchemaError> {
    consume(budget, 1)?;
    match (value, ty) {
        (Value::Null, ValueType::Nullable { .. } | ValueType::Null)
        | (Value::Bool(_), ValueType::Bool)
        | (Value::I32(_), ValueType::I32)
        | (Value::I64(_), ValueType::I64)
        | (Value::U32(_), ValueType::U32)
        | (Value::U64(_), ValueType::U64)
        | (Value::F32(_), ValueType::F32)
        | (Value::F64(_), ValueType::F64) => {}
        (Value::String(text), ValueType::String) => check_text(text)?,
        (value, ValueType::Nullable { inner }) => check_value(value, inner, resolver, budget)?,
        (Value::Opaque(value), ValueType::Opaque { grammar }) if &value.grammar == grammar => {
            check_text(&value.text)?
        }
        (Value::RecordRef(reference), ValueType::RecordRef { definition })
            if &reference.definition == definition =>
        {
            reference.validate()?;
            if resolver.is_some_and(|resolver| !resolver.has_record(reference)) {
                return Err(SchemaError::MissingReference(format!("{reference:?}")));
            }
        }
        (Value::NodeRef(reference), ValueType::NodeRef) => {
            name(&reference.scope)?;
            if resolver.is_some_and(|resolver| !resolver.has_node(&reference.scope, reference.id)) {
                return Err(SchemaError::MissingReference(format!(
                    "node {} in {:?}",
                    reference.id, reference.scope
                )));
            }
        }
        (Value::ListTree(tokens), ValueType::ListTree { variants }) => {
            consume(budget, tokens.len())?;
            visit_tree_leaves(tokens, |name, value| {
                let leaf_type = variants
                    .get(name)
                    .ok_or_else(|| invalid("unknown list tree variant"))?;
                check_value(value, leaf_type, resolver, budget)
            })?;
        }
        (Value::Record(values), ValueType::Record { fields }) => {
            check_fields(fields, values, resolver, budget)?
        }
        (
            Value::List(values),
            ValueType::List {
                element,
                allow_duplicates,
                ..
            },
        ) => {
            if values.len() > *budget {
                return Err(SchemaError::Limit("list length"));
            }
            let mut seen = BTreeSet::new();
            for value in values {
                check_value(value, element, resolver, budget)?;
                if !allow_duplicates && !seen.insert(normalized(value, element)) {
                    return Err(invalid("duplicate list element"));
                }
            }
        }
        _ => return Err(invalid("value does not match declared role type")),
    }
    Ok(())
}

fn check_text(text: &str) -> Result<(), SchemaError> {
    if text.len() > crate::MAX_WIRE_BYTES {
        Err(SchemaError::Limit("text bytes"))
    } else {
        Ok(())
    }
}

/// Natural order of a repeated role is meaningful only where the definition
/// declares it. Preserve the original wire order in the stored record.
pub(crate) fn normalized(value: &Value, ty: &ValueType) -> Value {
    match (value, ty) {
        (
            Value::List(values),
            ValueType::List {
                element, ordered, ..
            },
        ) => {
            let mut normalized: Vec<_> = values
                .iter()
                .map(|v| self::normalized(v, element))
                .collect();
            if !ordered {
                normalized.sort();
            }
            Value::List(normalized)
        }
        (Value::ListTree(tokens), ValueType::ListTree { variants }) => Value::ListTree(
            tokens
                .iter()
                .map(|token| match token {
                    TreeToken::Leaf { variant, value } => TreeToken::Leaf {
                        variant: variant.clone(),
                        value: normalized(value, &variants[variant]),
                    },
                    other => other.clone(),
                })
                .collect(),
        ),
        (Value::Record(values), ValueType::Record { fields }) => Value::Record(
            values
                .iter()
                .map(|(k, v)| (k.clone(), normalized(v, &fields[k].value_type)))
                .collect(),
        ),
        (_, ValueType::Nullable { inner }) => normalized(value, inner),
        _ => value.clone(),
    }
}
