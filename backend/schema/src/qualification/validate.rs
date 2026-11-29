use super::*;
use crate::{Coverage, DefinitionId, NodeRef, SchemaRegistry, MAX_ELEMENTS};
use std::collections::BTreeSet;

fn key(k: &Key) -> Result<(), SchemaError> {
    crate::name(&k.scope)?;
    crate::name(&k.id)
}
impl Qualification<'_> {
    fn family(&self, d: &DefinitionId) -> Result<(), SchemaError> {
        self.inputs
            .registry
            .definition(d)
            .ok_or_else(|| SchemaError::MissingDefinition(d.clone()))
            .map(|_| ())
    }
    fn typed(&self, t: &TypedRoles) -> Result<(), SchemaError> {
        self.inputs
            .registry
            .check_roles(&t.definition, &t.roles, Some(&*self.inputs.resolver))
    }
    pub(super) fn record(&self, r: &RecordRef) -> Result<(), SchemaError> {
        r.validate()?;
        if !self.inputs.resolver.has_record(r) {
            return Err(SchemaError::MissingReference(format!("{r:?}")));
        }
        Ok(())
    }
    fn node(&self, n: &NodeRef) -> Result<(), SchemaError> {
        crate::name(&n.scope)?;
        if !self.inputs.resolver.has_node(&n.scope, n.id) {
            return Err(SchemaError::MissingReference(format!("{n:?}")));
        }
        Ok(())
    }
    fn bases_exist(&self, keys: &[Key], work: &mut Work<'_>) -> Result<(), SchemaError> {
        let mut seen = BTreeSet::new();
        for k in keys {
            work.tick()?;
            key(k)?;
            let exists = if k.scope == self.inputs.scope {
                self.bases.contains_key(&k.id)
            } else {
                self.inputs.resolver.has_external_basis(k)
            };
            if !exists || !seen.insert(k) {
                return Err(invalid("missing or duplicate evidence basis"));
            }
        }
        Ok(())
    }
    fn check_basis(&self, b: &Basis, work: &mut Work<'_>) -> Result<(), SchemaError> {
        match b {
            Basis::Direct { run, locator } => {
                key(run)?;
                let run = self.run(run).ok_or_else(|| invalid("missing direct run"))?;
                if let Some(l) = locator {
                    self.typed(&l.details)?;
                    match &l.subject {
                        Subject::RunInput { index } => {
                            run.inputs
                                .as_ref()
                                .and_then(|i| i.get(*index as usize))
                                .ok_or_else(|| invalid("missing run input locator"))?;
                        }
                        Subject::Record { reference } => self.record(reference)?,
                        Subject::Node { reference } => self.node(reference)?,
                    }
                }
            }
            Basis::Derived {
                rule,
                premises,
                context,
                run,
            } => {
                rule.validate()?;
                self.typed(context)?;
                if let Some(r) = run {
                    key(r)?;
                    self.run(r)
                        .ok_or_else(|| invalid("missing executing run"))?;
                }
                if premises.is_empty() {
                    return Err(invalid("derived evidence requires premises"));
                }
                let mut seen = BTreeSet::new();
                for p in premises {
                    work.tick()?;
                    if !seen.insert(p) {
                        return Err(invalid("duplicate derivation premise"));
                    }
                    match p {
                        Premise::Record { reference } => self.record(reference)?,
                        Premise::Coverage { reference: r } => {
                            key(r)?;
                            let exists = if r.scope == self.inputs.scope {
                                self.claims.contains_key(&r.id)
                            } else {
                                self.inputs.resolver.has_external_claim(r)
                            };
                            if !exists {
                                return Err(invalid("missing coverage premise"));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn validate(&self, work: &mut Work<'_>) -> Result<(), SchemaError> {
        let mut bridges = BTreeMap::new();
        let mut branches = BTreeSet::new();
        for item in &self.items {
            work.tick()?;
            match item {
                Item::Run { id, source } => {
                    crate::name(id)?;
                    if let RunSource::LegacyIndex { index } = source {
                        self.inputs
                            .runs
                            .get(*index as usize)
                            .ok_or_else(|| invalid("missing legacy run index"))?;
                    }
                    if let RunSource::Inline { provenance: r } = source {
                        if r.inputs.as_ref().is_some_and(|v| v.len() > MAX_ELEMENTS)
                            || r.options.as_ref().is_some_and(|v| v.len() > MAX_ELEMENTS)
                        {
                            return Err(SchemaError::Limit("run inputs or options"));
                        }
                    }
                }
                Item::Basis { id, source } => {
                    crate::name(id)?;
                    self.check_basis(source, work)?;
                }
                Item::Batch { id, family } => {
                    crate::name(id)?;
                    self.family(family)?;
                }
                Item::BatchMember { batch_id, record } => {
                    self.record(record)?;
                    if record.scope!=self.inputs.scope || !self.batches.get(batch_id).is_some_and(|i|matches!(&self.items[*i],Item::Batch{family,..} if *family==record.definition)) {
                        return Err(invalid("batch membership must identify a local record of the batch family"));
                    }
                }
                Item::Assignment { target, bases, .. } => {
                    match target {
                        Target::Scope => {}
                        Target::Family { definition } => self.family(definition)?,
                        Target::Batch { id } => {
                            if !self.batches.contains_key(id) {
                                return Err(invalid("missing assigned batch"));
                            }
                        }
                        Target::Record { reference } => {
                            if reference.scope != self.inputs.scope {
                                return Err(invalid("external assignment target"));
                            }
                            self.record(reference)?;
                        }
                    }
                    self.bases_exist(bases, work)?;
                }
                Item::Domain {
                    id,
                    key,
                    parent,
                    split,
                } => {
                    crate::name(id)?;
                    if matches!(key, DomainKey::Scope) != parent.is_none() {
                        return Err(invalid("duplicate domain anchor or invalid scope root"));
                    }
                    match key {
                        DomainKey::Scope => {}
                        DomainKey::Record { reference } => self.record(reference)?,
                        DomainKey::Node { reference } => self.node(reference)?,
                        DomainKey::Named { key } => self.typed(key)?,
                    }
                    if let Some(p) = parent {
                        if !self.domains.contains_key(p) {
                            return Err(invalid("missing domain parent"));
                        }
                    }
                    if let Some(s) = split {
                        s.dimension.validate()?;
                        crate::name(&s.branch)?;
                        if parent.is_none() || !branches.insert((parent, s)) {
                            return Err(invalid("ambiguous partition branch"));
                        }
                    }
                }
                Item::Claim {
                    id,
                    definition,
                    domain,
                    conditions,
                    coverage,
                    bases,
                    legacy_index,
                    legacy_domain,
                } => {
                    crate::name(id)?;
                    self.family(definition)?;
                    if !self.domains.contains_key(domain) {
                        return Err(invalid("missing claim domain"));
                    }
                    if conditions.len() > MAX_ELEMENTS {
                        return Err(SchemaError::Limit("coverage conditions"));
                    }
                    if let Coverage::Partial { gaps } = coverage {
                        if gaps.len() > MAX_ELEMENTS
                            || gaps.is_empty()
                            || gaps.iter().any(|s| s.trim().is_empty())
                        {
                            return Err(invalid("partial coverage requires bounded nonempty gaps"));
                        }
                    }
                    self.bases_exist(bases, work)?;
                    if legacy_index.is_some() != legacy_domain.is_some() {
                        return Err(invalid("legacy index and domain must be paired"));
                    }
                    if let (Some(i), Some(spelling)) = (legacy_index, legacy_domain) {
                        let old = self
                            .inputs
                            .coverage
                            .get(*i as usize)
                            .ok_or_else(|| invalid("missing legacy coverage index"))?;
                        if bridges
                            .insert(i, domain)
                            .is_some_and(|previous| previous != domain)
                            || old.domain != *spelling
                            || old.scope != self.inputs.scope
                            || old.definition != *definition
                            || old.conditions != *conditions
                            || old.coverage != *coverage
                        {
                            return Err(invalid("legacy coverage mismatch"));
                        }
                    }
                }
            }
        }
        // A previously checked path reaches the unique scope root.
        let mut checked = BTreeSet::new();
        for id in self.domains.keys() {
            let mut path = BTreeSet::new();
            let mut next = Some(id.as_str());
            while let Some(n) = next {
                work.tick()?;
                if checked.contains(n) {
                    break;
                }
                if !path.insert(n) {
                    return Err(invalid("cyclic coverage domain"));
                }
                next = self.domain(n).0;
            }
            checked.extend(path);
        }
        Ok(())
    }
    pub(super) fn domain(&self, id: &str) -> (Option<&str>, Option<&Split>) {
        match &self.items[self.domains[id]] {
            Item::Domain { parent, split, .. } => (parent.as_deref(), split.as_ref()),
            _ => unreachable!(),
        }
    }
}
