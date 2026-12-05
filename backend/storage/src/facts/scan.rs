use super::{base::LegacyDomain, keys::Keys, FactControl, FactError, FactInventory, FactStore};
use graphite_schema::{
    decode_record, DefinitionId, FactRecord, RecordRef, RecordValidator, ReferenceResolver,
    Registry, Value, MAX_WIRE_BYTES,
};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::io::Read;

impl FactInventory for FactStore {
    fn scan_qualification_controlled(
        &self,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&graphite_schema::qualification::Item) -> Result<(), FactError>,
    ) -> Result<Option<u64>, FactError> {
        self.walk_qualification(control, visit)
    }
    fn snapshot(&self) -> Option<super::SnapshotDependency> {
        Some(FactStore::snapshot(self))
    }
    fn spec(&self) -> &super::DatasetSpec {
        &self.catalog.spec
    }
    fn registry(&self) -> &dyn graphite_schema::SchemaRegistry {
        &self.registry
    }
    fn scan_controlled(
        &self,
        family: &DefinitionId,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        if !self.catalog.spec.dependencies.is_empty() {
            return Err(FactError::Unsupported(
                "external references require an explicit fact federation".into(),
            ));
        }
        control.checkpoint(0, 0)?;
        let requested = *self.families.get(family).ok_or_else(|| {
            FactError::Invalid(format!("definition not in inventory: {family:?}"))
        })?;
        let closure = Registry::compose(&[&self.registry], std::slice::from_ref(family))?;
        let selected = closure
            .definitions()
            .map(|d| self.families[&d.id])
            .collect();
        self.validate_selected(selected, Some(requested), control, visit)
    }
    fn validate_all_controlled(&self, control: &dyn FactControl) -> Result<(), FactError> {
        if !self.catalog.spec.dependencies.is_empty() {
            return Err(FactError::Unsupported(
                "external references require an explicit fact federation".into(),
            ));
        }
        self.validate_selected((0..self.files.len()).collect(), None, control, &mut |_| {
            Ok(())
        })?;
        if !self.catalog.spec.projections.is_empty() {
            super::federation::BoundFederation::new(&[self], control)?.check_parameters(
                0,
                &self.catalog.spec.projections,
                control,
            )?;
        }
        super::qualification::validate_qualifications(&[self], control)
    }
}

impl FactStore {
    fn validate_selected(
        &self,
        selected: BTreeSet<usize>,
        requested: Option<usize>,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        let count = selected
            .iter()
            .try_fold(0u64, |n, &i| {
                n.checked_add(self.catalog.spec.families[i].count)
            })
            .ok_or_else(|| FactError::Integrity("record count overflows".into()))?;
        let mut keys = Keys::new(count, control)?;
        let mut needs_nodes = false;
        for &i in &selected {
            self.walk(i, control, &mut |row| {
                self.registry.validate_structure(row)?;
                keys.insert(&record_key(i, &row.reference.id))?;
                if let Some(values) = self.registry.identity_values(row)? {
                    keys.insert(&serde_json::to_vec(&("semantic", i, values))?)?;
                }
                needs_nodes |= row.roles.values().any(has_node_ref);
                Ok(())
            })?;
        }
        let nodes = if needs_nodes {
            Some(self.base.node_domain(control)?)
        } else {
            None
        };
        let resolver = Resolve {
            store: self,
            control,
            keys: RefCell::new(keys),
            nodes: nodes.as_deref(),
            error: Cell::new(None),
        };
        // Verify the dependencies before presenting records from the selected family.
        for i in selected
            .into_iter()
            .filter(|i| Some(*i) != requested)
            .chain(requested)
        {
            self.walk(i, control, &mut |row| {
                let check = self.registry.validate_record(row, &resolver);
                if let Some(error) = resolver.error.take() {
                    return Err(error);
                }
                check?;
                if Some(i) == requested {
                    visit(row)?;
                }
                Ok(())
            })?;
        }
        control.checkpoint(0, 0)?;
        Ok(requested.map_or(0, |i| self.catalog.spec.families[i].count))
    }

    pub(super) fn walk(
        &self,
        i: usize,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<(), FactError> {
        let family = &self.catalog.spec.families[i];
        let seal = &self.catalog.payloads[i];
        let compact = if self.catalog.version == super::COMPACT_CATALOG_VERSION {
            Some(graphite_schema::CompactFactRecord::new(
                &self.catalog.spec.scope,
                &family.definition,
            )?)
        } else {
            None
        };
        frames(&self.files[i], seal, family.count, control, |bytes| {
            let row = if let Some(codec) = &compact {
                codec.decode(bytes)?
            } else {
                decode_record(bytes)?
            };
            if row.reference.scope != self.catalog.spec.scope
                || row.reference.definition != family.definition.id
            {
                return Err(FactError::Integrity(
                    "record outside declared scope or family".into(),
                ));
            }
            visit(&row)
        })
    }
}

pub(super) fn frames(
    file: &super::Pinned,
    seal: &super::Seal,
    count: u64,
    control: &dyn FactControl,
    mut visit: impl FnMut(&[u8]) -> Result<(), FactError>,
) -> Result<(), FactError> {
    let mut input = file.reader();
    let mut hash = Sha256::new();
    let mut remaining = seal.bytes;
    let mut bytes = Vec::new();
    for _ in 0..count {
        if remaining < 4 {
            return Err(FactError::Integrity("missing frame length".into()));
        }
        let mut prefix = [0; 4];
        control.checkpoint(1, 4)?;
        input.read_exact(&mut prefix)?;
        let length = u32::from_be_bytes(prefix) as usize;
        if length == 0 || length > MAX_WIRE_BYTES || length as u64 > remaining - 4 {
            return Err(FactError::Integrity("invalid frame length".into()));
        }
        bytes.resize(length, 0);
        for chunk in bytes.chunks_mut(65536) {
            control.checkpoint(1, chunk.len() as u64)?;
            input.read_exact(chunk)?;
        }
        hash.update(prefix);
        hash.update(&bytes);
        remaining -= 4 + length as u64;
        visit(&bytes)?;
    }
    if remaining != 0
        || input.read(&mut [0; 1])? != 0
        || super::hex(&hash.finalize()) != seal.sha256
    {
        return Err(FactError::Integrity(
            "wrong frame count, length or digest".into(),
        ));
    }
    control.checkpoint(0, 0)?;
    Ok(())
}

fn has_node_ref(value: &Value) -> bool {
    match value {
        Value::NodeRef(_) => true,
        Value::List(v) => v.iter().any(has_node_ref),
        Value::Record(m) => m.values().any(has_node_ref),
        Value::ListTree(tokens) => tokens.iter().any(|token|
            matches!(token, graphite_schema::TreeToken::Leaf{value,..} if has_node_ref(value))),
        _ => false,
    }
}
fn record_key(i: usize, id: &str) -> Vec<u8> {
    let mut result = Vec::with_capacity(9 + id.len());
    result.push(0);
    result.extend_from_slice(&(i as u64).to_be_bytes());
    result.extend_from_slice(id.as_bytes());
    result
}

struct Resolve<'a> {
    store: &'a FactStore,
    keys: RefCell<Keys<'a>>,
    control: &'a dyn FactControl,
    nodes: Option<&'a LegacyDomain>,
    error: Cell<Option<FactError>>,
}
impl Resolve<'_> {
    fn checked(&self, result: Result<bool, FactError>) -> bool {
        match result {
            Ok(found) => found,
            Err(error) => {
                self.error.set(Some(error));
                false
            }
        }
    }
}
impl ReferenceResolver for Resolve<'_> {
    fn has_record(&self, target: &RecordRef) -> bool {
        if target.scope != self.store.spec().scope {
            return false;
        }
        self.store
            .families
            .get(&target.definition)
            .is_some_and(|&i| {
                self.checked(self.keys.borrow_mut().contains(&record_key(i, &target.id)))
            })
    }
    fn has_node(&self, scope: &str, id: u32) -> bool {
        scope == self.store.base.binding
            && self
                .nodes
                .is_some_and(|nodes| self.checked(nodes.contains(id, self.control)))
    }
}
