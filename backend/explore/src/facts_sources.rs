//! Owned opened inventories and request-scoped federation views share one pinned source.
use graphite_schema::{DefinitionId, FactRecord, SchemaRegistry};
use graphite_storage::facts::{
    DatasetSpec, FactControl, FactError, FactFederation, FactInventory, FactStore, LegacyFactStore,
    SnapshotDependency,
};

pub(super) enum Inventory {
    Stored(Box<FactStore>),
    Legacy(Box<LegacyFactStore>),
}
impl Inventory {
    pub(super) fn stored(&self) -> Option<&FactStore> {
        match self {
            Self::Stored(store) => Some(store),
            _ => None,
        }
    }
}
impl std::ops::Deref for Inventory {
    type Target = dyn FactInventory;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Stored(store) => store.as_ref(),
            Self::Legacy(store) => store.as_ref(),
        }
    }
}

pub(super) struct ScopedInventory<'a> {
    pub inventory: &'a dyn FactInventory,
    pub federation: Option<&'a dyn FactFederation>,
}
impl FactInventory for ScopedInventory<'_> {
    fn scan_qualification_controlled(
        &self,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&graphite_schema::qualification::Item) -> Result<(), FactError>,
    ) -> Result<Option<u64>, FactError> {
        self.inventory.scan_qualification_controlled(control, visit)
    }
    fn snapshot(&self) -> Option<SnapshotDependency> {
        self.inventory.snapshot()
    }
    fn spec(&self) -> &DatasetSpec {
        self.inventory.spec()
    }
    fn registry(&self) -> &dyn SchemaRegistry {
        self.inventory.registry()
    }
    fn scan_controlled(
        &self,
        family: &DefinitionId,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&FactRecord) -> Result<(), FactError>,
    ) -> Result<u64, FactError> {
        match self.federation {
            Some(federation) => federation.scan(&self.spec().scope, family, control, visit),
            None => self.inventory.scan_controlled(family, control, visit),
        }
    }
    fn validate_all_controlled(&self, control: &dyn FactControl) -> Result<(), FactError> {
        for family in &self.spec().families {
            self.scan_controlled(&family.definition.id, control, &mut |_| Ok(()))?;
        }
        control.checkpoint(0, 0)
    }
}
