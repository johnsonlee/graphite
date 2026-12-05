//! Resolve evidence and coverage against exact snapshot dependencies and real stored occurrences.
use super::{
    federation::BoundFederation, keys::Keys, FactControl, FactError, FactFederation, FactInventory,
    FactStore,
};
use graphite_schema::{
    qualification::{
        DomainKey, EffectiveCoverage, EffectiveEvidence, Item, Key, Qualification, Resolver,
        Support, Work,
    },
    DefinitionId, RecordRef, ReferenceResolver, Registry, RunProvenance, SchemaError, MAX_ELEMENTS,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

pub trait QualifiedView {
    fn qualify_record(&self, record: &RecordRef) -> Result<EffectiveEvidence, FactError>;
    /// True if the owner published coverage for this exact family and condition set.
    fn has_coverage_claims(
        &self,
        definition: &DefinitionId,
        conditions: &BTreeMap<String, String>,
    ) -> Result<bool, FactError>;
    /// None denotes that no qualifier maps this exact typed anchor. A caller may separately
    /// report a compatible, exact legacy claim; an opaque legacy string never grants parentage.
    fn effective_coverage(
        &self,
        definition: &DefinitionId,
        domain: &DomainKey,
        conditions: &BTreeMap<String, String>,
    ) -> Result<Option<EffectiveCoverage>, FactError>;
}

struct Records<'a> {
    federation: BoundFederation<'a>,
    stores: BTreeMap<&'a str, &'a FactStore>,
    control: &'a dyn FactControl,
    keys: RefCell<Keys<'a>>,
    indexed: RefCell<BTreeMap<(String, DefinitionId), u64>>,
    next: Cell<u64>,
    error: RefCell<Option<FactError>>,
}
impl<'a> Records<'a> {
    fn checked(&self, value: Result<bool, FactError>) -> bool {
        match value {
            Ok(ok) => ok,
            Err(e) => {
                let mut error = self.error.borrow_mut();
                if error.is_none() {
                    *error = Some(e);
                }
                false
            }
        }
    }
    fn work<T>(
        &self,
        f: impl FnOnce(&mut Work<'_>) -> Result<T, FactError>,
    ) -> Result<T, FactError> {
        let mut poll = || {
            if self.checked(self.control.checkpoint(1, 0).map(|_| true)) {
                Ok(())
            } else {
                Err(SchemaError::Invalid(
                    "qualification operation interrupted".into(),
                ))
            }
        };
        let result = f(&mut Work::new(&mut poll));
        if let Some(e) = self.error.borrow_mut().take() {
            Err(e)
        } else {
            result
        }
    }
    fn has(&self, r: &RecordRef) -> Result<bool, FactError> {
        let Some(store) = self.stores.get(r.scope.as_str()) else {
            return Ok(false);
        };
        if !store.families.contains_key(&r.definition) {
            return Ok(false);
        }
        let family = (r.scope.clone(), r.definition.clone());
        let cached = self.indexed.borrow().get(&family).copied();
        let number =
            if let Some(epoch) = cached {
                epoch
            } else {
                let epoch = self.next.get();
                self.next.set(epoch.checked_add(1).ok_or_else(|| {
                    FactError::Invalid("qualification family index overflow".into())
                })?);
                // Each completed validated family is indexed once. A cancelled provisional pass uses
                // its own epoch; any partial keys are invisible on retry. Two temp files serve all families.
                self.federation
                    .scan(&r.scope, &r.definition, self.control, &mut |row| {
                        self.keys
                            .borrow_mut()
                            .insert(&index_key(epoch, &row.reference.id))
                    })?;
                self.indexed.borrow_mut().insert(family, epoch);
                epoch
            };
        self.keys.borrow_mut().contains(&index_key(number, &r.id))
    }
}
fn index_key(epoch: u64, id: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(8 + id.len());
    key.extend(epoch.to_be_bytes());
    key.extend(id.as_bytes());
    key
}
struct State<'a> {
    verified: Qualification<'a>,
    bases: BTreeSet<String>,
    claims: BTreeSet<String>,
}
struct Owner<'a> {
    scope: &'a str,
    deps: BTreeMap<&'a str, Rc<State<'a>>>,
    compatible: RefCell<BTreeSet<(String, DefinitionId)>>,
    domains: BTreeMap<&'a str, &'a FactStore>,
    records: Rc<Records<'a>>,
}
impl Owner<'_> {
    fn check_record(&self, r: &RecordRef) -> Result<bool, FactError> {
        if r.scope != self.scope {
            if !self.deps.contains_key(r.scope.as_str()) {
                return Ok(false);
            }
            let family = (r.scope.clone(), r.definition.clone());
            if !self.compatible.borrow().contains(&family) {
                let source = self.records.stores[r.scope.as_str()];
                let owner = self.records.stores[self.scope];
                // A scoped occurrence is admitted only with the same meaning where both catalogues
                // define its family or a transitive role dependency. Unrelated families are immaterial.
                Registry::compose_controlled(
                    &[&owner.registry, &source.registry],
                    std::slice::from_ref(&r.definition),
                    || self.records.control.checkpoint(1, 0),
                )?;
                self.compatible.borrow_mut().insert(family);
            }
        }
        self.records.has(r)
    }
}
impl ReferenceResolver for Owner<'_> {
    fn has_record(&self, r: &RecordRef) -> bool {
        self.records.checked(self.check_record(r))
    }
    fn has_node(&self, scope: &str, id: u32) -> bool {
        self.domains.get(scope).is_some_and(|s| {
            self.records.checked(
                s.base
                    .node_domain(self.records.control)
                    .and_then(|d| d.contains(id, self.records.control)),
            )
        })
    }
}
impl Resolver for Owner<'_> {
    fn external_run(&self, k: &Key) -> Option<&RunProvenance> {
        self.deps.get(k.scope.as_str())?.verified.run(k)
    }
    fn has_external_basis(&self, k: &Key) -> bool {
        self.deps
            .get(k.scope.as_str())
            .is_some_and(|d| d.bases.contains(&k.id))
    }
    fn has_external_claim(&self, k: &Key) -> bool {
        self.deps
            .get(k.scope.as_str())
            .is_some_and(|d| d.claims.contains(&k.id))
    }
    fn external_basis_support(&self, k: &Key, w: &mut Work<'_>) -> Result<Support, SchemaError> {
        self.deps
            .get(k.scope.as_str())
            .ok_or_else(|| unavailable("basis scope"))?
            .verified
            .basis_support(&k.id, w)?
            .ok_or_else(|| unavailable("basis"))
    }
    fn external_claim_support(&self, k: &Key, w: &mut Work<'_>) -> Result<Support, SchemaError> {
        self.deps
            .get(k.scope.as_str())
            .ok_or_else(|| unavailable("claim scope"))?
            .verified
            .claim_support(&k.id, w)?
            .ok_or_else(|| unavailable("claim"))
    }
    fn external_record_support(
        &self,
        r: &RecordRef,
        w: &mut Work<'_>,
    ) -> Result<Support, SchemaError> {
        self.deps
            .get(r.scope.as_str())
            .ok_or_else(|| unavailable("record scope"))?
            .verified
            .qualify_record(r, w)
            .map(|v| v.support)
    }
}
fn unavailable(name: &str) -> SchemaError {
    SchemaError::Invalid(format!("unavailable qualification {name}"))
}

struct View<'a> {
    records: Rc<Records<'a>>,
    root: usize,
    // Drop dependents first so a long chain of independently published snapshots cannot
    // recursively destroy its parents on the stack. Every state also owns its direct parents.
    ordered: Ordered<'a>,
}
struct Ordered<'a>(Vec<Rc<State<'a>>>);
impl Drop for Ordered<'_> {
    fn drop(&mut self) {
        // Dependents retain their direct dependencies. Release them first, even on error.
        while self.0.pop().is_some() {}
    }
}
impl QualifiedView for View<'_> {
    fn qualify_record(&self, r: &RecordRef) -> Result<EffectiveEvidence, FactError> {
        self.records
            .work(|w| Ok(self.ordered.0[self.root].verified.qualify_record(r, w)?))
    }
    fn has_coverage_claims(
        &self,
        definition: &DefinitionId,
        conditions: &BTreeMap<String, String>,
    ) -> Result<bool, FactError> {
        for item in self.ordered.0[self.root].verified.items() {
            self.records.control.checkpoint(1, 0)?;
            if matches!(item, Item::Claim { definition: d, conditions: c, .. } if d == definition && c == conditions)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn effective_coverage(
        &self,
        d: &DefinitionId,
        key: &DomainKey,
        c: &BTreeMap<String, String>,
    ) -> Result<Option<EffectiveCoverage>, FactError> {
        self.records.work(|w| {
            let Some(id) = self.ordered.0[self.root].verified.domain_id(key)? else {
                return Ok(None);
            };
            Ok(Some(
                self.ordered.0[self.root]
                    .verified
                    .effective_coverage(d, id, c, w)?,
            ))
        })
    }
}

pub fn qualified_view<'a>(
    stores: &[&'a FactStore],
    root_scope: &str,
    control: &'a dyn FactControl,
) -> Result<impl QualifiedView + 'a, FactError> {
    let compiled = compile(stores, Some(root_scope), control)?;
    let index = compiled
        .roots
        .get(root_scope)
        .ok_or_else(|| FactError::Invalid("missing qualification owner".into()))?;
    Ok(View {
        root: *index,
        records: compiled.records,
        ordered: compiled.ordered,
    })
}
/// Full validation is opt-in. Opening an ordinary inventory never reads qualification frames.
pub fn validate_qualifications(
    stores: &[&FactStore],
    control: &dyn FactControl,
) -> Result<(), FactError> {
    if stores
        .iter()
        .any(|store| store.spec().qualification.is_some())
    {
        compile(stores, None, control)?;
    }
    control.checkpoint(0, 0)
}

struct Compilation<'a> {
    records: Rc<Records<'a>>,
    roots: BTreeMap<&'a str, usize>,
    ordered: Ordered<'a>,
}
fn compile<'a>(
    stores: &[&'a FactStore],
    root: Option<&str>,
    control: &'a dyn FactControl,
) -> Result<Compilation<'a>, FactError> {
    let federation = BoundFederation::new(stores, control)?;
    let inventory: BTreeMap<_, _> = stores
        .iter()
        .map(|s| (s.spec().scope.as_str(), *s))
        .collect();
    let mut active = BTreeSet::new();
    let mut pending = if let Some(root) = root {
        vec![inventory
            .get(root)
            .copied()
            .ok_or_else(|| FactError::Invalid("unknown qualification owner".into()))?]
    } else {
        stores
            .iter()
            .copied()
            .filter(|s| s.spec().qualification.is_some())
            .collect()
    };
    while let Some(store) = pending.pop() {
        control.checkpoint(1, 0)?;
        if active.insert(store.spec().scope.as_str()) {
            for dep in &store.spec().dependencies {
                pending.push(inventory[dep.scope.as_str()]);
            }
        }
    }
    let order: Vec<_> = federation
        .ordered_stores()
        .filter(|s| active.contains(s.spec().scope.as_str()))
        .collect();
    let records = Rc::new(Records {
        federation,
        stores: inventory,
        control,
        keys: RefCell::new(Keys::new(0, control)?),
        indexed: RefCell::default(),
        next: Cell::new(0),
        error: RefCell::default(),
    });
    let mut roots = BTreeMap::<&str, usize>::new();
    let mut ordered = Ordered(Vec::<Rc<State<'a>>>::new());
    let mut item_bytes = 0usize;
    let mut item_count = 0usize;
    records.work(|work| {
        for store in order {
            work.tick()?;
            let spec = store.spec();
            let mut deps = BTreeMap::new();
            let mut domains = BTreeMap::from([(spec.base_binding.as_str(), store)]);
            for descriptor in &spec.dependencies {
                work.tick()?;
                let s = descriptor.scope.as_str();
                deps.insert(s, ordered.0[roots[s]].clone());
                domains
                    .entry(descriptor.base_binding.as_str())
                    .or_insert(records.stores[s]);
            }
            let owner = Rc::new(Owner {
                scope: &spec.scope,
                compatible: RefCell::default(),
                deps,
                domains,
                records: records.clone(),
            });
            let mut items = Vec::new();
            let mut bases = BTreeSet::new();
            let mut claims = BTreeSet::new();
            store.scan_qualification_controlled(control, &mut |item| {
                work.tick()?;
                item_count += 1;
                let bytes = graphite_schema::qualification::encode_item(item)?.len();
                item_bytes = item_bytes
                    .checked_add(bytes)
                    .ok_or(SchemaError::Limit("qualification bytes"))?;
                if item_count > MAX_ELEMENTS || item_bytes > 32 * 1024 * 1024 {
                    return Err(SchemaError::Limit("qualification inventory").into());
                }
                match item {
                    Item::Basis { id, .. } => {
                        bases.insert(id.clone());
                    }
                    Item::Claim { id, .. } => {
                        claims.insert(id.clone());
                    }
                    _ => {}
                }
                items.push(item.clone());
                Ok(())
            })?;
            let verified = Qualification::compile_owned(
                &spec.scope,
                &store.registry,
                &spec.runs,
                &spec.coverage,
                owner,
                items,
                work,
            )?;
            roots.insert(spec.scope.as_str(), ordered.0.len());
            ordered.0.push(Rc::new(State {
                verified,
                bases,
                claims,
            }));
        }
        Ok(())
    })?;
    Ok(Compilation {
        records,
        roots,
        ordered,
    })
}
