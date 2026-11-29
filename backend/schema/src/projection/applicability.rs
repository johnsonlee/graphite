//! A producer statement about a complete projection revision in one dataset scope.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum BindingApplicability {
    Applicable {},
    Inapplicable { reason: String },
    Unknown { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionApplicability {
    pub projection: ProjectionId,
    pub scope: String,
    #[serde(deserialize_with = "crate::wire::unique_map")]
    pub bindings: BTreeMap<String, BindingApplicability>,
}

impl ProjectionApplicability {
    pub(super) fn check(
        &self,
        scope: &str,
        projection: &PublishedProjection,
    ) -> Result<(), SchemaError> {
        name(&self.scope)?;
        if self.scope != scope || self.projection != projection.id {
            return Err(invalid(
                "projection applicability scope or revision mismatch",
            ));
        }
        if self.bindings.len() > MAX_ELEMENTS || self.bindings.len() != projection.bindings.len() {
            return Err(invalid("projection applicability requires every binding"));
        }
        for binding in &projection.bindings {
            match self.bindings.get(&binding.id) {
                None => return Err(invalid("missing projection binding applicability")),
                Some(BindingApplicability::Applicable {}) => {}
                Some(
                    BindingApplicability::Inapplicable { reason }
                    | BindingApplicability::Unknown { reason },
                ) => name(reason)?,
            }
        }
        crate::wire::encode_bounded(self)?;
        Ok(())
    }
}

pub fn validate_applicability(
    scope: &str,
    projections: &[PublishedProjection],
    entries: &[ProjectionApplicability],
) -> Result<(), SchemaError> {
    if entries.is_empty() {
        return Ok(());
    }
    if entries.len() > MAX_ELEMENTS || projections.len() > MAX_ELEMENTS {
        return Err(SchemaError::Limit("projection applicability entries"));
    }
    let declared: BTreeMap<_, _> = projections.iter().map(|p| (&p.id, p)).collect();
    let mut seen = BTreeSet::new();
    let mut remaining = MAX_ELEMENTS - entries.len();
    for entry in entries {
        spend(&mut remaining, entry.bindings.len())?;
        if !seen.insert(&entry.projection) {
            return Err(invalid("duplicate projection applicability"));
        }
        entry.check(
            scope,
            declared
                .get(&entry.projection)
                .ok_or_else(|| invalid("undeclared projection applicability"))?,
        )?;
    }
    crate::wire::encode_bounded(&entries)?;
    Ok(())
}
