//! Concrete references in stored plans share the publishing snapshot's direct authority.
use super::{invalid, BoundFederation, FactControl, FactError, FactFederation, FactInventory};
use graphite_schema::{projection::PublishedProjection, DefinitionId, Registry, TreeToken, Value};
use std::collections::{BTreeMap, BTreeSet};

impl BoundFederation<'_> {
    pub(in crate::facts) fn check_parameters(
        &self,
        owner: usize,
        projections: &[PublishedProjection],
        control: &dyn FactControl,
    ) -> Result<(), FactError> {
        // Retain only IDs requested in the bounded catalogue, regardless of source family size.
        let mut records: BTreeMap<(usize, &DefinitionId), BTreeSet<&str>> = BTreeMap::new();
        for binding in projections.iter().flat_map(|p| &p.bindings) {
            visit(&binding.plan.parameters, control, &mut |value| {
                match value {
                    Value::NodeRef(node) => {
                        let index = self.node_domains[owner].get(&node.scope).ok_or_else(|| {
                            invalid("projection node reference outside direct dependencies")
                        })?;
                        if !self.stores[*index]
                            .base
                            .node_domain(control)?
                            .contains(node.id, control)?
                        {
                            return Err(invalid("projection node reference names an absent node"));
                        }
                    }
                    Value::RecordRef(record) => {
                        let target = self
                            .scopes
                            .get(&record.scope)
                            .filter(|index| self.allowed[owner].contains(index))
                            .ok_or_else(|| {
                                invalid("projection record reference outside direct dependencies")
                            })?;
                        records
                            .entry((*target, &record.definition))
                            .or_default()
                            .insert(&record.id);
                    }
                    _ => {}
                }
                Ok(())
            })?;
        }
        for ((target, family), mut pending) in records {
            let store = self.stores[target];
            if target != owner {
                Registry::compose_controlled(
                    &[&self.stores[owner].registry, &store.registry],
                    std::slice::from_ref(family),
                    || control.checkpoint(1, 0),
                )?;
            }
            self.scan(&store.spec().scope, family, control, &mut |row| {
                pending.remove(row.reference.id.as_str());
                Ok(())
            })?;
            if !pending.is_empty() {
                return Err(invalid(
                    "projection record reference names an absent occurrence",
                ));
            }
        }
        Ok(())
    }
}

fn visit<'a>(
    value: &'a Value,
    control: &dyn FactControl,
    check: &mut impl FnMut(&'a Value) -> Result<(), FactError>,
) -> Result<(), FactError> {
    control.checkpoint(1, 0)?;
    match value {
        Value::List(items) => {
            for item in items {
                visit(item, control, check)?;
            }
        }
        Value::Record(items) => {
            for item in items.values() {
                visit(item, control, check)?;
            }
        }
        Value::ListTree(tokens) => {
            for token in tokens {
                control.checkpoint(1, 0)?;
                if let TreeToken::Leaf { value, .. } = token {
                    visit(value, control, check)?;
                }
            }
        }
        _ => check(value)?,
    }
    Ok(())
}
