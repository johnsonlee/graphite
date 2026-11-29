//! Immutable public views over typed facts. Source observations keep their original identities.
use crate::{
    compile_selection, invalid, name, DefinitionId, FactRecord, FactSelection, Predicate,
    RecordRef, Registry, Role, SchemaError, SchemaRegistry, Selection, Value, MAX_ELEMENTS,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod applicability;
pub use applicability::{validate_applicability, BindingApplicability, ProjectionApplicability};
mod legacy;
pub use legacy::{legacy_capabilities, LegacyCapability};
mod parameters;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionId {
    pub namespace: String,
    pub name: String,
    pub revision: String,
}
impl ProjectionId {
    pub fn validate(&self) -> Result<(), SchemaError> {
        name(&self.namespace)?;
        name(&self.name)?;
        name(&self.revision)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationId {
    pub namespace: String,
    pub name: String,
    pub version: String,
}
impl OperationId {
    fn validate(&self) -> Result<(), SchemaError> {
        name(&self.namespace)?;
        name(&self.name)?;
        name(&self.version)
    }
    fn supported(&self) -> bool {
        self.namespace == "graphite.structural" && self.name == "select-map" && self.version == "1"
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionPlan {
    pub operation: OperationId,
    pub parameters: Value,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionBinding {
    pub id: String,
    pub source: DefinitionId,
    pub required: Vec<OperationId>,
    pub plan: ProjectionPlan,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedProjection {
    pub id: ProjectionId,
    pub meaning: String,
    #[serde(deserialize_with = "crate::wire::unique_map")]
    pub fields: BTreeMap<String, Role>,
    /// Additional definitions required by the meaning or referenced output fields.
    /// Each binding's source is an implicit dependency.
    pub dependencies: Vec<DefinitionId>,
    /// Binding order is part of the declaration. The complete declaration travels with a snapshot.
    pub bindings: Vec<ProjectionBinding>,
}
#[derive(Debug, thiserror::Error)]
pub enum ProjectionError {
    #[error(transparent)]
    Schema(#[from] SchemaError),
    #[error("projection revision not declared by a selected snapshot: {0:?}")]
    Missing(ProjectionId),
    #[error("conflicting immutable projection declarations: {0:?}")]
    Conflict(ProjectionId),
    #[error("unsupported projection operation: {0:?}")]
    Unsupported(OperationId),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProjectedRow {
    pub projection: ProjectionId,
    pub binding: String,
    pub source: RecordRef,
    pub roles: BTreeMap<String, Value>,
}

fn spend(budget: &mut usize, n: usize) -> Result<(), SchemaError> {
    *budget = budget
        .checked_sub(n)
        .ok_or(SchemaError::Limit("projection declaration elements"))?;
    Ok(())
}

impl PublishedProjection {
    pub fn validate(&self) -> Result<(), SchemaError> {
        self.validated_size().map(|_| ())
    }

    fn validated_size(&self) -> Result<usize, SchemaError> {
        self.id.validate()?;
        if self.meaning.trim().is_empty() || self.bindings.is_empty() {
            return Err(invalid(
                "projection requires a meaning and at least one binding",
            ));
        }
        let mut budget = MAX_ELEMENTS;
        spend(&mut budget, self.dependencies.len())?;
        spend(&mut budget, self.bindings.len())?;
        let mut dependencies = BTreeSet::new();
        for id in &self.dependencies {
            id.validate()?;
            if !dependencies.insert(id) {
                return Err(invalid("duplicate projection definition dependency"));
            }
        }
        let mut ids = BTreeSet::new();
        for b in &self.bindings {
            name(&b.id)?;
            if !ids.insert(&b.id) {
                return Err(invalid("duplicate projection binding"));
            }
            b.source.validate()?;
            dependencies.insert(&b.source);
            b.plan.operation.validate()?;
            spend(&mut budget, b.required.len())?;
            let mut required = BTreeSet::new();
            for op in &b.required {
                op.validate()?;
                if !required.insert(op) {
                    return Err(invalid("duplicate required operation"));
                }
            }
            crate::wire::check_values(std::iter::once(&b.plan.parameters), &mut budget)?;
        }
        for (key, role) in &self.fields {
            name(key)?;
            crate::registry::check_type(
                &role.value_type,
                &|id| dependencies.contains(id),
                1,
                &mut budget,
            )?;
        }
        let bytes = crate::wire::encode_bounded(self)?.len();
        // Unknown operations are opaque at this layer, but their typed values were checked above.
        for b in &self.bindings {
            if b.plan.operation.supported() {
                parameters::parse(&b.plan.parameters, &self.fields)?;
            }
        }
        Ok(bytes)
    }
}

pub fn validate_declarations(items: &[PublishedProjection]) -> Result<(), SchemaError> {
    if items.len() > MAX_ELEMENTS {
        return Err(SchemaError::Limit("published projections"));
    }
    let mut ids = BTreeSet::new();
    // Include the outer array and separators when validating programmatically supplied declarations.
    let mut remaining = crate::MAX_WIRE_BYTES - 2;
    for (position, item) in items.iter().enumerate() {
        let size = item.validated_size()? + usize::from(position != 0);
        remaining = remaining
            .checked_sub(size)
            .ok_or(SchemaError::Limit("published projection bytes"))?;
        if !ids.insert(&item.id) {
            return Err(invalid("duplicate published projection revision"));
        }
    }
    Ok(())
}
/// Every participating source graph must declare the same complete revision.
pub fn resolve_projection<'a>(
    id: &ProjectionId,
    declarations: impl IntoIterator<Item = Option<&'a PublishedProjection>>,
) -> Result<&'a PublishedProjection, ProjectionError> {
    id.validate()?;
    let mut found = None;
    for entry in declarations {
        let entry = entry
            .filter(|d| &d.id == id)
            .ok_or_else(|| ProjectionError::Missing(id.clone()))?;
        if found.is_some_and(|d| d != entry) {
            return Err(ProjectionError::Conflict(id.clone()));
        }
        found = Some(entry);
    }
    found.ok_or_else(|| ProjectionError::Missing(id.clone()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BindingCapability {
    pub binding: String,
    pub source: DefinitionId,
    pub supported: bool,
    pub applicability: BindingApplicability,
    pub missing_definitions: Vec<DefinitionId>,
    pub unsupported_operations: Vec<OperationId>,
}
impl BindingCapability {
    pub fn available(&self) -> bool {
        self.supported
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProjectionCapability {
    pub projection: ProjectionId,
    /// Dependencies shared by every binding. Report the global list once.
    pub missing_dependencies: Vec<DefinitionId>,
    pub supported: bool,
    pub bindings: Vec<BindingCapability>,
}
pub fn discover(
    projection: &PublishedProjection,
    registry: &Registry,
) -> Result<ProjectionCapability, SchemaError> {
    discover_scoped(projection, registry, "", None)
}

pub fn discover_scoped(
    projection: &PublishedProjection,
    registry: &Registry,
    scope: &str,
    statement: Option<&ProjectionApplicability>,
) -> Result<ProjectionCapability, SchemaError> {
    if let Some(statement) = statement {
        statement.check(scope, projection)?;
    }
    projection.validate()?;
    let missing_dependencies: Vec<_> = projection
        .dependencies
        .iter()
        .filter(|id| registry.definition(id).is_none())
        .cloned()
        .collect();
    let mut bindings = Vec::with_capacity(projection.bindings.len());
    for b in &projection.bindings {
        let missing_definitions = if registry.definition(&b.source).is_none() {
            vec![b.source.clone()]
        } else {
            vec![]
        };
        let unsupported_operations: Vec<_> = std::iter::once(&b.plan.operation)
            .chain(&b.required)
            .filter(|op| !op.supported())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let applicability = statement
            .map(|s| s.bindings[&b.id].clone())
            .unwrap_or(BindingApplicability::Applicable {});
        let entry = BindingCapability {
            binding: b.id.clone(),
            source: b.source.clone(),
            supported: matches!(applicability, BindingApplicability::Applicable {})
                && missing_dependencies.is_empty()
                && missing_definitions.is_empty()
                && unsupported_operations.is_empty(),
            applicability,
            missing_definitions,
            unsupported_operations,
        };
        if entry.available() {
            parameters::compile(&b.plan.parameters, projection, &b.source, registry)?;
        }
        bindings.push(entry);
    }
    Ok(ProjectionCapability {
        projection: projection.id.clone(),
        supported: missing_dependencies.is_empty()
            && bindings.iter().all(|b| {
                b.available()
                    || matches!(b.applicability, BindingApplicability::Inapplicable { .. })
            }),
        missing_dependencies,
        bindings,
    })
}
pub trait ProjectionEvaluator {
    fn project(
        &self,
        binding: &str,
        record: &FactRecord,
    ) -> Result<Option<ProjectedRow>, SchemaError>;
}
struct Compiled<'a> {
    projection: &'a ProjectionId,
    scope: Option<&'a str>,
    plans: BTreeMap<&'a str, parameters::BindingEvaluator<'a>>,
}
impl ProjectionEvaluator for Compiled<'_> {
    fn project(
        &self,
        binding: &str,
        record: &FactRecord,
    ) -> Result<Option<ProjectedRow>, SchemaError> {
        if self.scope.is_some_and(|s| s != record.reference.scope) {
            return Err(invalid("projection source scope mismatch"));
        }
        let plan = self
            .plans
            .get(binding)
            .ok_or_else(|| invalid("unknown projection binding"))?;
        let Some(row) = plan.selection.select(record)? else {
            return Ok(None);
        };
        // Several output names may map to one large source field. Validate the wire size and
        // value budget against references before cloning any repeated strings or subtrees.
        let selected: BTreeMap<_, _> = plan
            .mapping
            .iter()
            .filter_map(|(output, input)| row.roles.get(input).map(|value| (output, value)))
            .collect();
        let mut budget = MAX_ELEMENTS;
        crate::wire::check_values(selected.values().copied(), &mut budget)?;
        #[derive(Serialize)]
        struct Borrowed<'a> {
            projection: &'a ProjectionId,
            binding: &'a str,
            source: &'a RecordRef,
            roles: &'a BTreeMap<&'a String, &'a Value>,
        }
        crate::wire::encode_bounded(&Borrowed {
            projection: self.projection,
            binding,
            source: &row.reference,
            roles: &selected,
        })?;
        let roles = selected
            .into_iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        Ok(Some(ProjectedRow {
            projection: self.projection.clone(),
            binding: binding.into(),
            source: row.reference,
            roles,
        }))
    }
}
pub fn compile_projection<'a>(
    projection: &'a PublishedProjection,
    registry: &'a Registry,
) -> Result<impl ProjectionEvaluator + 'a, ProjectionError> {
    compile_local(projection, registry, None, None)
}

pub fn compile_scoped<'a>(
    projection: &'a PublishedProjection,
    registry: &'a Registry,
    scope: &'a str,
    statement: Option<&ProjectionApplicability>,
) -> Result<impl ProjectionEvaluator + 'a, ProjectionError> {
    if let Some(statement) = statement {
        statement.check(scope, projection)?;
    }
    compile_local(projection, registry, Some(scope), statement)
}

fn compile_local<'a>(
    projection: &'a PublishedProjection,
    registry: &'a Registry,
    scope: Option<&'a str>,
    statement: Option<&ProjectionApplicability>,
) -> Result<Compiled<'a>, ProjectionError> {
    projection.validate()?;
    for id in &projection.dependencies {
        if registry.definition(id).is_none() {
            return Err(SchemaError::MissingDefinition(id.clone()).into());
        }
    }
    let mut plans = BTreeMap::new();
    for b in &projection.bindings {
        match statement.map(|s| &s.bindings[&b.id]) {
            Some(BindingApplicability::Inapplicable { .. }) => continue,
            Some(BindingApplicability::Unknown { .. }) => {
                return Err(invalid("unknown projection binding applicability").into())
            }
            _ => {}
        }
        for op in std::iter::once(&b.plan.operation).chain(&b.required) {
            if !op.supported() {
                return Err(ProjectionError::Unsupported(op.clone()));
            }
        }
        plans.insert(
            b.id.as_str(),
            parameters::compile(&b.plan.parameters, projection, &b.source, registry)?,
        );
    }
    Ok(Compiled {
        scope,
        projection: &projection.id,
        plans,
    })
}
