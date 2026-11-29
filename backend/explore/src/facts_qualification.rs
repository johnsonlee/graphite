//! Evidence and coverage are opt-in operations over validated snapshot qualifications.
use super::*;
use graphite_schema::qualification::{Item, RunSource};
use graphite_storage::facts::qualification::{qualified_view, QualifiedView};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ItemKind {
    Run,
    Basis,
    Batch,
    Domain,
    Claim,
}

impl ItemKind {
    fn matches(&self, item: &Item, key: &str) -> bool {
        match (self, item) {
            (Self::Run, Item::Run { id, .. })
            | (Self::Basis, Item::Basis { id, .. })
            | (Self::Batch, Item::Batch { id, .. })
            | (Self::Domain, Item::Domain { id, .. })
            | (Self::Claim, Item::Claim { id, .. }) => id == key,
            _ => false,
        }
    }
}

pub(super) fn execute(
    request: &Request,
    leases: &[GraphLease],
    inventories: &[Option<Inventory>],
    control: &dyn FactControl,
) -> Result<Vec<u8>, Error> {
    if request.legacy {
        return Err(FactError::Unsupported(
            "qualifications require explicit fact inventories".into(),
        )
        .into());
    }
    let stores = inventories
        .iter()
        .zip(leases)
        .map(|(inventory, lease)| {
            inventory
                .as_ref()
                .and_then(Inventory::stored)
                .ok_or_else(|| Error::UnknownInventory(lease.id.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let scope = match &request.operation {
        Operation::Evidence { record } => &record.scope,
        Operation::Coverage { scope, .. } => scope,
        Operation::Qualification { scope, .. } => scope,
        _ => unreachable!("qualification dispatch"),
    };
    let owner = stores
        .iter()
        .take(request.graphs.len())
        .position(|store| &store.spec().scope == scope)
        .ok_or_else(|| {
            FactError::Invalid("qualification target must belong to a source graph".into())
        })?;
    let view = qualified_view(&stores, scope, control)?;
    let mut output = Output(Vec::new());
    output.raw(b"{\"result\":")?;
    match &request.operation {
        Operation::Evidence { record } => output.json(&view.qualify_record(record)?)?,
        Operation::Qualification { item_kind, id, .. } => {
            let mut found = None;
            stores[owner].scan_qualification_controlled(control, &mut |item| {
                if item_kind.matches(item, id) {
                    found = Some(item.clone());
                }
                Ok(())
            })?;
            let item = found
                .ok_or_else(|| FactError::Invalid("qualification item does not exist".into()))?;
            output.json(&item)?;
            if let Item::Run { source, .. } = &item {
                let provenance = match source {
                    RunSource::Inline { provenance } => provenance,
                    RunSource::LegacyIndex { index } => stores[owner]
                        .spec()
                        .runs
                        .get(*index as usize)
                        .ok_or_else(|| {
                            FactError::Integrity("qualification run index out of bounds".into())
                        })?,
                };
                output.raw(b",\"run_provenance\":")?;
                output.json(provenance)?;
            }
        }
        Operation::Coverage {
            definition,
            domain,
            conditions,
            ..
        } => {
            definition.validate()?;
            if stores[owner].registry().definition(definition).is_none() {
                return Err(
                    graphite_schema::SchemaError::MissingDefinition(definition.clone()).into(),
                );
            }
            output.json(&view.effective_coverage(definition, domain, conditions)?)?;
        }
        _ => unreachable!("qualification dispatch"),
    }
    output.raw(b",\"qualification_available\":")?;
    output.json(&stores[owner].spec().qualification.is_some())?;
    output.raw(b",\"snapshots\":[")?;
    for (index, (store, lease)) in stores.iter().zip(leases).enumerate() {
        control.checkpoint(1, 0)?;
        if index > 0 {
            output.raw(b",")?;
        }
        output.json(&json!({"graph":lease.id,"generation":lease.generation.to_string(),"snapshot":store.snapshot()}))?;
    }
    output.raw(b"],\"execution_complete\":true}")?;
    Ok(output.0)
}
