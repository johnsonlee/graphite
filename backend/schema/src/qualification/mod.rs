//! Verified evidence assignments and explicit coverage domain relationships.
mod evaluate;
mod model;
mod validate;
use crate::{
    invalid, CoverageClaim, RecordRef, ReferenceResolver, Registry, RunProvenance, SchemaError,
    MAX_ELEMENTS,
};
pub use evaluate::{EffectiveCoverage, EffectiveEvidence, Layer, Support};
pub use model::*;
use std::collections::BTreeMap;
pub const CAPABILITY: &str = "graphite.qualification/1";

/// The backing reader authorizes only the local inventory and exact direct dependencies.
/// External evidence is evaluated in its owner's verified snapshot, including its own dependencies.
pub trait Resolver: ReferenceResolver {
    fn external_run(&self, _key: &Key) -> Option<&RunProvenance> {
        None
    }
    fn has_external_basis(&self, _key: &Key) -> bool {
        false
    }
    fn has_external_claim(&self, _key: &Key) -> bool {
        false
    }
    fn external_basis_support(
        &self,
        _key: &Key,
        _work: &mut Work<'_>,
    ) -> Result<Support, SchemaError> {
        Err(invalid("missing external basis"))
    }
    fn external_claim_support(
        &self,
        _key: &Key,
        _work: &mut Work<'_>,
    ) -> Result<Support, SchemaError> {
        Err(invalid("missing external claim"))
    }
    fn external_record_support(
        &self,
        _record: &RecordRef,
        _work: &mut Work<'_>,
    ) -> Result<Support, SchemaError> {
        Ok(Support::Unknown)
    }
}
pub struct Inputs<'a> {
    pub scope: &'a str,
    pub registry: &'a Registry,
    pub runs: &'a [RunProvenance],
    pub coverage: &'a [CoverageClaim],
    pub resolver: &'a dyn Resolver,
}
struct Environment<'a> {
    scope: &'a str,
    registry: &'a Registry,
    runs: &'a [RunProvenance],
    coverage: &'a [CoverageClaim],
    resolver: ResolverHandle<'a>,
}
enum ResolverHandle<'a> {
    Borrowed(&'a dyn Resolver),
    Owned(std::rc::Rc<dyn Resolver + 'a>),
}
impl<'a> std::ops::Deref for ResolverHandle<'a> {
    type Target = dyn Resolver + 'a;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(r) => *r,
            Self::Owned(r) => r.as_ref(),
        }
    }
}
/// One bounded operation. A reader can supply its cancellation/work-budget callback.
pub struct Work<'a> {
    left: usize,
    external_depth: usize,
    checkpoint: &'a mut dyn FnMut() -> Result<(), SchemaError>,
}
impl<'a> Work<'a> {
    pub fn new(checkpoint: &'a mut dyn FnMut() -> Result<(), SchemaError>) -> Self {
        Self {
            left: MAX_ELEMENTS,
            external_depth: 0,
            checkpoint,
        }
    }
    pub fn tick(&mut self) -> Result<(), SchemaError> {
        self.left = self
            .left
            .checked_sub(1)
            .ok_or(SchemaError::Limit("qualification work"))?;
        (self.checkpoint)()
    }
    fn external<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, SchemaError>,
    ) -> Result<T, SchemaError> {
        self.tick()?;
        if self.external_depth >= crate::registry::MAX_VALUE_DEPTH {
            return Err(SchemaError::Limit("evidence snapshot depth"));
        }
        self.external_depth += 1;
        let result = f(self);
        self.external_depth -= 1;
        result
    }
}
pub struct Qualification<'a> {
    inputs: Environment<'a>,
    items: Vec<Item>,
    runs: BTreeMap<String, usize>,
    bases: BTreeMap<String, usize>,
    batches: BTreeMap<String, usize>,
    members: BTreeMap<RecordRef, usize>,
    anchors: BTreeMap<DomainKey, usize>,
    domains: BTreeMap<String, usize>,
    claims: BTreeMap<String, usize>,
    assignments: BTreeMap<Target, usize>,
}
impl<'a> Qualification<'a> {
    pub fn compile(
        inputs: Inputs<'a>,
        items: impl IntoIterator<Item = Item>,
        work: &mut Work<'_>,
    ) -> Result<Self, SchemaError> {
        Self::build(
            Environment {
                scope: inputs.scope,
                registry: inputs.registry,
                runs: inputs.runs,
                coverage: inputs.coverage,
                resolver: ResolverHandle::Borrowed(inputs.resolver),
            },
            items,
            work,
        )
    }
    pub fn compile_owned(
        scope: &'a str,
        registry: &'a Registry,
        runs: &'a [RunProvenance],
        coverage: &'a [CoverageClaim],
        resolver: std::rc::Rc<dyn Resolver + 'a>,
        items: impl IntoIterator<Item = Item>,
        work: &mut Work<'_>,
    ) -> Result<Self, SchemaError> {
        Self::build(
            Environment {
                scope,
                registry,
                runs,
                coverage,
                resolver: ResolverHandle::Owned(resolver),
            },
            items,
            work,
        )
    }
    fn build(
        inputs: Environment<'a>,
        items: impl IntoIterator<Item = Item>,
        work: &mut Work<'_>,
    ) -> Result<Self, SchemaError> {
        crate::name(inputs.scope)?;
        let mut q = Self {
            inputs,
            items: Vec::new(),
            runs: BTreeMap::new(),
            bases: BTreeMap::new(),
            batches: BTreeMap::new(),
            members: BTreeMap::new(),
            anchors: BTreeMap::new(),
            domains: BTreeMap::new(),
            claims: BTreeMap::new(),
            assignments: BTreeMap::new(),
        };
        for item in items {
            work.tick()?;
            encode_item(&item)?;
            let index = q.items.len();
            let slot = match &item {
                Item::Run { id, .. } => q.runs.insert(id.clone(), index),
                Item::Basis { id, .. } => q.bases.insert(id.clone(), index),
                Item::Batch { id, .. } => q.batches.insert(id.clone(), index),
                Item::BatchMember { record, .. } => q.members.insert(record.clone(), index),
                Item::Domain { id, .. } => q.domains.insert(id.clone(), index),
                Item::Claim { id, .. } => q.claims.insert(id.clone(), index),
                Item::Assignment { target, .. } => q.assignments.insert(target.clone(), index),
            };
            if slot.is_some() {
                return Err(invalid(
                    "duplicate qualification identity or assignment target",
                ));
            }
            q.items.push(item);
        }
        q.validate(work)?;
        for &i in q.domains.values() {
            work.tick()?;
            let Item::Domain { key, .. } = &q.items[i] else {
                unreachable!()
            };
            let anchor = q.canonical_anchor(key)?;
            if q.anchors.insert(anchor, i).is_some() {
                return Err(invalid("duplicate coverage domain anchor"));
            }
        }
        Ok(q)
    }
    pub fn items(&self) -> &[Item] {
        &self.items
    }
    pub fn domain_id(&self, key: &DomainKey) -> Result<Option<&str>, SchemaError> {
        let anchor = self.canonical_anchor(key)?;
        Ok(self.anchors.get(&anchor).map(|i| {
            let Item::Domain { id, .. } = &self.items[*i] else {
                unreachable!()
            };
            id.as_str()
        }))
    }
    fn canonical_anchor(&self, key: &DomainKey) -> Result<DomainKey, SchemaError> {
        use crate::SchemaRegistry;
        let DomainKey::Named { key: t } = key else {
            return Ok(key.clone());
        };
        self.inputs
            .registry
            .check_roles(&t.definition, &t.roles, Some(&*self.inputs.resolver))?;
        let family = self
            .inputs
            .registry
            .definition(&t.definition)
            .ok_or_else(|| SchemaError::MissingDefinition(t.definition.clone()))?;
        let roles = t
            .roles
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    crate::registry::normalized(v, &family.roles[k].value_type),
                )
            })
            .collect();
        Ok(DomainKey::Named {
            key: TypedRoles {
                definition: t.definition.clone(),
                roles,
            },
        })
    }
    fn key(&self, id: &str) -> Key {
        Key {
            scope: self.inputs.scope.to_owned(),
            id: id.to_owned(),
        }
    }
    pub fn run(&self, key: &Key) -> Option<&RunProvenance> {
        if key.scope != self.inputs.scope {
            return self.inputs.resolver.external_run(key);
        }
        match &self.items[*self.runs.get(&key.id)?] {
            Item::Run {
                source: RunSource::Inline { provenance },
                ..
            } => Some(provenance),
            Item::Run {
                source: RunSource::LegacyIndex { index },
                ..
            } => self.inputs.runs.get(*index as usize),
            _ => unreachable!(),
        }
    }
}
