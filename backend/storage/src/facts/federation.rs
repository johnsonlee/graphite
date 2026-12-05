//! Explicit, content-bound external reference domains. No path discovery or alias lookup.
use super::{base::LegacyDomain, keys::Keys, FactControl, FactError, FactInventory, FactStore};
use graphite_schema::{
    DefinitionId, FactRecord, RecordRef, RecordValidator, ReferenceResolver, Registry, TreeToken,
    Value,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[path = "projection_refs.rs"]
mod projection_refs;

pub trait FactFederation {
    /// Verify concrete references in immutable, stored projection parameters.
    fn validate_projection(
        &self,
        scope: &str,
        id: &graphite_schema::projection::ProjectionId,
        control: &dyn FactControl,
    ) -> Result<(), FactError>;
    fn scan(
        &self,
        scope: &str,
        family: &DefinitionId,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError>;
    fn validate_all(&self, control: &dyn FactControl) -> Result<(), FactError>;
}
pub fn federate<'a>(
    stores: &[&'a FactStore],
    control: &dyn FactControl,
) -> Result<impl FactFederation + 'a, FactError> {
    BoundFederation::new(stores, control)
}
pub(super) struct BoundFederation<'a> {
    dependency_order: Vec<usize>,
    stores: Vec<&'a FactStore>,
    scopes: BTreeMap<String, usize>,
    allowed: Vec<BTreeSet<usize>>,
    node_domains: Vec<BTreeMap<String, usize>>,
}
impl<'a> BoundFederation<'a> {
    pub fn new(stores: &[&'a FactStore], control: &dyn FactControl) -> Result<Self, FactError> {
        control.checkpoint(0, 0)?;
        if stores.len() > graphite_schema::MAX_ELEMENTS {
            return Err(invalid("too many dependency snapshots"));
        }
        let mut scopes = BTreeMap::new();
        for (index, store) in stores.iter().enumerate() {
            control.checkpoint(1, 0)?;
            if scopes.insert(store.spec().scope.clone(), index).is_some() {
                return Err(invalid("repeated snapshot scope in federation"));
            }
        }
        let mut allowed: Vec<_> = (0..stores.len())
            .map(|index| BTreeSet::from([index]))
            .collect();
        let mut node_domains: Vec<_> = stores
            .iter()
            .enumerate()
            .map(|(index, store)| BTreeMap::from([(store.spec().base_binding.clone(), index)]))
            .collect();
        let mut remaining = Vec::with_capacity(stores.len());
        let mut dependents = vec![Vec::new(); stores.len()];
        for (index, store) in stores.iter().enumerate() {
            remaining.push(store.spec().dependencies.len());
            for dependency in &store.spec().dependencies {
                control.checkpoint(1, 0)?;
                let &target = scopes
                    .get(&dependency.scope)
                    .ok_or_else(|| invalid("required snapshot dependency is unavailable"))?;
                if stores[target].snapshot() != *dependency {
                    return Err(FactError::Integrity(
                        "snapshot dependency binding mismatch".into(),
                    ));
                }
                dependents[target].push(index);
                allowed[index].insert(target);
                node_domains[index]
                    .entry(dependency.base_binding.clone())
                    .or_insert(target);
            }
        }
        // Iterative DAG check avoids an attacker-controlled recursion depth. Derived
        // snapshots depend on already published evidence; intra-snapshot cycles remain valid.
        let mut ready: Vec<_> = remaining
            .iter()
            .enumerate()
            .filter_map(|(i, n)| (*n == 0).then_some(i))
            .collect();
        let mut dependency_order = Vec::with_capacity(stores.len());
        while let Some(index) = ready.pop() {
            control.checkpoint(1, 0)?;
            dependency_order.push(index);
            for &child in &dependents[index] {
                control.checkpoint(1, 0)?;
                remaining[child] -= 1;
                if remaining[child] == 0 {
                    ready.push(child);
                }
            }
        }
        if dependency_order.len() != stores.len() {
            return Err(invalid("cyclic snapshot dependencies"));
        }
        control.checkpoint(0, 0)?;
        Ok(Self {
            dependency_order,
            stores: stores.to_vec(),
            scopes,
            allowed,
            node_domains,
        })
    }
    pub(super) fn ordered_stores(&self) -> impl Iterator<Item = &'a FactStore> + '_ {
        self.dependency_order
            .iter()
            .map(|index| self.stores[*index])
    }
    fn validate(
        &self,
        owner: usize,
        families: &[DefinitionId],
        requested: Option<&DefinitionId>,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        let mut active = BTreeSet::new();
        let mut pending = vec![owner];
        while let Some(index) = pending.pop() {
            control.checkpoint(1, 0)?;
            if active.insert(index) {
                for &dependency in &self.allowed[index] {
                    control.checkpoint(1, 0)?;
                    if !active.contains(&dependency) {
                        pending.push(dependency);
                    }
                }
            }
        }
        let registries: Vec<_> = active
            .iter()
            .map(|&index| &self.stores[index].registry)
            .collect();
        let registry =
            Registry::compose_controlled(&registries, families, || control.checkpoint(1, 0))?;
        let mut selected = Vec::new();
        let mut count = 0u64;
        for &source in &active {
            let store = self.stores[source];
            for definition in registry.definitions() {
                control.checkpoint(1, 0)?;
                if let Some(&index) = store.families.get(&definition.id) {
                    count = count
                        .checked_add(store.spec().families[index].count)
                        .ok_or_else(|| invalid("federation row count overflow"))?;
                    selected.push((source, index));
                }
            }
        }
        let mut keys = Keys::new(count, control)?;
        let mut node_scopes = BTreeSet::new();
        for &(source, index) in &selected {
            self.stores[source].walk(index, control, &mut |row| {
                registry.validate_structure(row)?;
                keys.insert(&record_key(source, &row.reference)?)?;
                if let Some(values) = registry.identity_values(row)? {
                    keys.insert(&serde_json::to_vec(&(
                        "semantic",
                        source,
                        &row.reference.definition,
                        values,
                    ))?)?;
                }
                for value in row.roles.values() {
                    collect_nodes(value, &self.node_domains[source], &mut node_scopes, control)?;
                }
                Ok(())
            })?;
        }
        let mut nodes = BTreeMap::new();
        for index in node_scopes {
            let store = self.stores[index];
            if !nodes.contains_key(&store.spec().base_binding) {
                nodes.insert(
                    store.spec().base_binding.clone(),
                    store.base.node_domain(control)?,
                );
            }
        }
        let resolver = Resolve {
            federation: self,
            owner: Cell::new(owner),
            keys: RefCell::new(keys),
            nodes,
            control,
            error: Cell::new(None),
        };
        // Validate every participating dependency before visiting requested records.
        let mut requested_index = None;
        for (source, index) in selected {
            if source == owner
                && requested == Some(&self.stores[source].spec().families[index].definition.id)
            {
                requested_index = Some(index);
                continue;
            }
            resolver.owner.set(source);
            self.stores[source].walk(index, control, &mut |row| {
                validate_record(&registry, row, &resolver)
            })?;
        }
        let count = if let Some(index) = requested_index {
            resolver.owner.set(owner);
            self.stores[owner].walk(index, control, &mut |row| {
                validate_record(&registry, row, &resolver)?;
                visit(row)
            })?;
            self.stores[owner].spec().families[index].count
        } else {
            0
        };
        control.checkpoint(0, 0)?;
        Ok(count)
    }
}
impl FactFederation for BoundFederation<'_> {
    fn validate_projection(
        &self,
        scope: &str,
        id: &graphite_schema::projection::ProjectionId,
        control: &dyn FactControl,
    ) -> Result<(), FactError> {
        let owner = *self
            .scopes
            .get(scope)
            .ok_or_else(|| invalid("unknown projection owner"))?;
        let declaration = self.stores[owner]
            .spec()
            .projections
            .iter()
            .find(|p| &p.id == id)
            .ok_or_else(|| invalid("unknown published projection"))?;
        self.check_parameters(owner, std::slice::from_ref(declaration), control)
    }

    fn scan(
        &self,
        scope: &str,
        family: &DefinitionId,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        let owner = *self
            .scopes
            .get(scope)
            .ok_or_else(|| invalid("unknown federation scope"))?;
        if !self.stores[owner].families.contains_key(family) {
            return Err(invalid("family absent from requested snapshot"));
        }
        self.validate(
            owner,
            std::slice::from_ref(family),
            Some(family),
            control,
            visit,
        )
    }
    fn validate_all(&self, control: &dyn FactControl) -> Result<(), FactError> {
        control.checkpoint(0, 0)?;
        for owner in 0..self.stores.len() {
            let families: Vec<_> = self.stores[owner]
                .spec()
                .families
                .iter()
                .map(|family| family.definition.id.clone())
                .collect();
            self.validate(owner, &families, None, control, &mut |_| Ok(()))?;
            self.check_parameters(owner, &self.stores[owner].spec().projections, control)?;
        }
        super::qualification::validate_qualifications(&self.stores, control)?;
        control.checkpoint(0, 0)?;
        Ok(())
    }
}

fn validate_record(
    registry: &Registry,
    row: &FactRecord,
    resolver: &Resolve<'_, '_>,
) -> Result<(), FactError> {
    let result = registry.validate_record(row, resolver);
    if let Some(error) = resolver.error.take() {
        return Err(error);
    }
    result.map_err(Into::into)
}
fn invalid(message: &str) -> FactError {
    FactError::Invalid(message.into())
}
fn record_key(source: usize, reference: &RecordRef) -> Result<Vec<u8>, FactError> {
    Ok(serde_json::to_vec(&(
        "record",
        source,
        &reference.definition,
        &reference.id,
    ))?)
}
fn collect_nodes(
    value: &Value,
    allowed: &BTreeMap<String, usize>,
    scopes: &mut BTreeSet<usize>,
    control: &dyn FactControl,
) -> Result<(), FactError> {
    control.checkpoint(1, 0)?;
    match value {
        Value::NodeRef(reference) => {
            let index = allowed
                .get(&reference.scope)
                .ok_or_else(|| invalid("node reference outside declared snapshot dependencies"))?;
            scopes.insert(*index);
        }
        Value::List(values) => {
            for value in values {
                collect_nodes(value, allowed, scopes, control)?;
            }
        }
        Value::Record(fields) => {
            for value in fields.values() {
                collect_nodes(value, allowed, scopes, control)?;
            }
        }
        Value::ListTree(tokens) => {
            for token in tokens {
                control.checkpoint(1, 0)?;
                if let TreeToken::Leaf { value, .. } = token {
                    collect_nodes(value, allowed, scopes, control)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

struct Resolve<'a, 's> {
    federation: &'a BoundFederation<'s>,
    owner: Cell<usize>,
    keys: RefCell<Keys<'a>>,
    nodes: BTreeMap<String, Arc<LegacyDomain>>,
    control: &'a dyn FactControl,
    error: Cell<Option<FactError>>,
}
impl Resolve<'_, '_> {
    fn checked(&self, result: Result<bool, FactError>) -> bool {
        match result {
            Ok(value) => value,
            Err(error) => {
                self.error.set(Some(error));
                false
            }
        }
    }
}
impl ReferenceResolver for Resolve<'_, '_> {
    fn has_record(&self, reference: &RecordRef) -> bool {
        let Some(&target) = self.federation.scopes.get(&reference.scope) else {
            return false;
        };
        if !self.federation.allowed[self.owner.get()].contains(&target) {
            return false;
        }
        self.checked(
            record_key(target, reference).and_then(|key| self.keys.borrow_mut().contains(&key)),
        )
    }
    fn has_node(&self, scope: &str, id: u32) -> bool {
        if !self.federation.node_domains[self.owner.get()].contains_key(scope) {
            return false;
        }
        self.nodes
            .get(scope)
            .is_some_and(|nodes| self.checked(nodes.contains(id, self.control)))
    }
}
