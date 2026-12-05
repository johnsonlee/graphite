//! Structural transport and independently declared inventory for qualification records.
use super::{FactControl, FactError, FactStore};
use graphite_schema::qualification::Item;
use serde::{Deserialize, Serialize};

pub const QUALIFICATION_NAME: &str = "graph.facts.qualification";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualificationCounts {
    pub runs: u64,
    pub bases: u64,
    pub batches: u64,
    pub batch_members: u64,
    pub assignments: u64,
    pub domains: u64,
    pub claims: u64,
}
impl QualificationCounts {
    pub fn total(&self) -> Result<u64, FactError> {
        [
            self.runs,
            self.bases,
            self.batches,
            self.batch_members,
            self.assignments,
            self.domains,
            self.claims,
        ]
        .into_iter()
        .try_fold(0u64, |n, v| {
            n.checked_add(v)
                .ok_or_else(|| FactError::Invalid("qualification count overflow".into()))
        })
    }
    pub(super) fn consume(&mut self, item: &Item) -> Result<(), FactError> {
        let remaining = match item {
            Item::Run { .. } => &mut self.runs,
            Item::Basis { .. } => &mut self.bases,
            Item::Batch { .. } => &mut self.batches,
            Item::BatchMember { .. } => &mut self.batch_members,
            Item::Assignment { .. } => &mut self.assignments,
            Item::Domain { .. } => &mut self.domains,
            Item::Claim { .. } => &mut self.claims,
        };
        *remaining = remaining.checked_sub(1).ok_or_else(|| {
            FactError::Integrity("qualification exceeds declared count for its item kind".into())
        })?;
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualificationInventory {
    pub version: u32,
    pub counts: QualificationCounts,
}
impl QualificationInventory {
    pub(super) fn validate(&self) -> Result<(), FactError> {
        if self.version != 1 {
            return Err(FactError::Unsupported(format!(
                "qualification version {}",
                self.version
            )));
        }
        self.counts.total()?;
        Ok(())
    }
}
impl FactStore {
    pub(super) fn walk_qualification(
        &self,
        control: &dyn FactControl,
        visit: &mut dyn FnMut(&Item) -> Result<(), FactError>,
    ) -> Result<Option<u64>, FactError> {
        let Some(inventory) = &self.catalog.spec.qualification else {
            return Ok(None);
        };
        let (file, seal) = (
            self.qualification_file.as_ref().expect("checked at open"),
            self.catalog
                .qualification_payload
                .as_ref()
                .expect("checked at open"),
        );
        let count = inventory.counts.total()?;
        let mut remaining = inventory.counts.clone();
        super::scan::frames(file, seal, count, control, |bytes| {
            let item: Item = graphite_schema::decode_item(bytes)?;
            remaining.consume(&item)?;
            visit(&item)
        })?;
        if remaining.total()? != 0 {
            return Err(FactError::Integrity(
                "qualification per-kind count mismatch".into(),
            ));
        }
        Ok(Some(count))
    }
}
