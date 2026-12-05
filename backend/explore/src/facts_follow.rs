//! One-hop joins over explicitly scoped typed record references.
use graphite_schema::{
    FactRecord, NodeRef, RecordRef, SchemaRegistry, Selection, TreeToken, Value, ValueType,
    MAX_ELEMENTS,
};
use graphite_storage::facts::{FactControl, FactError, FactInventory};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Follow {
    roles: Vec<String>,
    pending: BTreeSet<RecordRef>,
    nodes: BTreeSet<NodeRef>,
    key_bytes: usize,
}
impl Follow {
    pub(super) fn new(
        registry: &dyn SchemaRegistry,
        selection: &Selection,
        roles: &[String],
    ) -> Result<Self, FactError> {
        let definition = registry
            .definition(&selection.definition)
            .ok_or_else(|| invalid("missing selected definition"))?;
        let mut unique = BTreeSet::new();
        for role in roles {
            if !unique.insert(role) {
                return Err(invalid("duplicate follow role"));
            }
            if !selection.roles.is_empty() && !selection.roles.contains(role) {
                return Err(invalid(
                    "follow roles must be included in the projected roles",
                ));
            }
            let role = definition
                .roles
                .get(role)
                .ok_or_else(|| invalid("unknown follow role"))?;
            if !contains_reference(&role.value_type) {
                return Err(invalid(
                    "follow requires a role containing typed record or node references",
                ));
            }
        }
        Ok(Self {
            roles: roles.to_vec(),
            pending: BTreeSet::new(),
            nodes: BTreeSet::new(),
            key_bytes: 0,
        })
    }
    pub(super) fn nodes(&self) -> impl Iterator<Item = &NodeRef> {
        self.nodes.iter()
    }
    /// Called only for emitted page rows, after full record validation. Original roles
    /// retain absent/null, list order and repeated references; targets are returned once.
    pub(super) fn collect(
        &mut self,
        record: &FactRecord,
        control: &dyn FactControl,
    ) -> Result<(), FactError> {
        for i in 0..self.roles.len() {
            if let Some(value) = record.roles.get(&self.roles[i]) {
                self.value(value, control)?;
            }
        }
        Ok(())
    }
    fn value(&mut self, value: &Value, control: &dyn FactControl) -> Result<(), FactError> {
        control.checkpoint(1, 0)?;
        match value {
            Value::RecordRef(reference) => {
                if !self.pending.contains(reference) {
                    let size = [
                        &reference.scope,
                        &reference.definition.namespace,
                        &reference.definition.name,
                        &reference.definition.version,
                        &reference.id,
                    ]
                    .iter()
                    .try_fold(0usize, |sum, value| sum.checked_add(value.len()))
                    .ok_or_else(|| invalid("follow key size overflow"))?;
                    self.key_bytes = self
                        .key_bytes
                        .checked_add(size)
                        .ok_or_else(|| invalid("follow key size overflow"))?;
                    if self.pending.len() + self.nodes.len() >= MAX_ELEMENTS
                        || self.key_bytes > 16 * 1024 * 1024
                    {
                        return Err(invalid(
                            "follow reference budget exceeded; reduce the page size",
                        ));
                    }
                    self.pending.insert(reference.clone());
                }
            }
            Value::NodeRef(reference) => {
                if !self.nodes.contains(reference) {
                    self.key_bytes = self
                        .key_bytes
                        .checked_add(reference.scope.len() + 4)
                        .ok_or_else(|| invalid("follow key size overflow"))?;
                    if self.pending.len() + self.nodes.len() >= MAX_ELEMENTS
                        || self.key_bytes > 16 * 1024 * 1024
                    {
                        return Err(invalid(
                            "follow reference budget exceeded; reduce the page size",
                        ));
                    }
                    self.nodes.insert(reference.clone());
                }
            }
            Value::List(values) => {
                for value in values {
                    self.value(value, control)?;
                }
            }
            Value::Record(fields) => {
                for value in fields.values() {
                    self.value(value, control)?;
                }
            }
            Value::ListTree(tokens) => {
                for token in tokens {
                    control.checkpoint(1, 0)?;
                    if let TreeToken::Leaf { value, .. } = token {
                        self.value(value, control)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn resolve(
        &mut self,
        stores: &[&dyn FactInventory],
        control: &dyn FactControl,
        emit: &mut dyn FnMut(usize, &FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        let by_scope: BTreeMap<_, _> = stores
            .iter()
            .enumerate()
            .map(|(i, store)| (store.spec().scope.as_str(), i))
            .collect();
        let mut families = BTreeSet::new();
        for reference in &self.pending {
            control.checkpoint(1, 0)?;
            let index = *by_scope
                .get(reference.scope.as_str())
                .ok_or_else(|| invalid("referenced scope is not selected"))?;
            families.insert((index, reference.definition.clone()));
        }
        let mut count = 0;
        for (index, definition) in families {
            stores[index].scan_controlled(&definition, control, &mut |record| {
                control.checkpoint(1, 0)?;
                if self.pending.remove(&record.reference) {
                    emit(index, record)?;
                    count += 1;
                }
                Ok(())
            })?;
        }
        if !self.pending.is_empty() {
            return Err(FactError::Integrity(
                "selected record references have no target".into(),
            ));
        }
        Ok(count)
    }
}
fn invalid(message: &str) -> FactError {
    FactError::Invalid(message.into())
}
fn contains_reference(ty: &ValueType) -> bool {
    match ty {
        ValueType::RecordRef { .. } | ValueType::NodeRef => true,
        ValueType::Nullable { inner } => contains_reference(inner),
        ValueType::List { element, .. } => contains_reference(element),
        ValueType::Record { fields } => fields
            .values()
            .any(|role| contains_reference(&role.value_type)),
        ValueType::ListTree { variants } => variants.values().any(contains_reference),
        _ => false,
    }
}
