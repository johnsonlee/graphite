//! Producer-authored evidence: extraction is distinct from candidate derivation.
use super::*;
use graphite_schema::qualification::{
    Basis, DomainKey, Item, Key, Mode, Premise, RunSource, Target, TypedRoles,
};
use graphite_storage::facts::{QualificationCounts, QualificationInventory};

fn definition(name: &str) -> DefinitionId {
    DefinitionId {
        namespace: "graphite.native.evidence".into(),
        name: name.into(),
        version: "1".into(),
    }
}
pub(super) fn definitions() -> Vec<Definition> {
    [
        ("DebugMatchStatus", "Determine a supplied dSYM slice status against the exact ordered main-image observations in DebugComparisonInput using present LC_UUID and exact CPU type and subtype."),
        ("DebugUuidArchitecture", "Match supplied dSYM and image by present LC_UUID and exact CPU type and subtype."),
        ("PackageLoaderPath", "Normalize literal loader-relative or image-local loader-relative rpath requests; match package paths and exact CPU type/subtype, without asserting runtime binding."),
        ("CoverageDomain", "Exact native extractor enumeration domain label; unequal labels imply no disjointness or containment."),
    ].into_iter().map(|(name, meaning)| Definition {
        id: definition(name), meaning: meaning.into(), identity: vec![], dependencies: BTreeSet::new(),
        roles: if name == "CoverageDomain" { BTreeMap::from([("label".into(),Role { required:true,value_type:ValueType::String })]) } else { BTreeMap::new() },
    }).collect()
}
fn key(scope: &str, id: &str) -> Key {
    Key {
        scope: scope.into(),
        id: id.into(),
    }
}
pub(super) fn derived(
    items: &mut Vec<Item>,
    record: &RecordRef,
    rule: &str,
    premises: Vec<RecordRef>,
) -> Result<()> {
    anyhow::ensure!(
        items.len() + 2 <= graphite_schema::MAX_ELEMENTS,
        "native qualification inventory exceeds limit"
    );
    let id = format!("{}/{}", record.definition.name, record.id);
    items.push(Item::Basis {
        id: id.clone(),
        source: Basis::Derived {
            rule: definition(rule),
            premises: premises
                .into_iter()
                .map(|reference| Premise::Record { reference })
                .collect(),
            context: TypedRoles {
                definition: definition(rule),
                roles: BTreeMap::new(),
            },
            run: Some(key(&record.scope, "extract")),
        },
    });
    items.push(Item::Assignment {
        target: Target::Record {
            reference: record.clone(),
        },
        mode: Mode::Replace,
        bases: vec![key(&record.scope, &id)],
    });
    Ok(())
}
pub(super) fn finish(
    scope: &str,
    claims: &[CoverageClaim],
    mut items: Vec<Item>,
) -> Result<(QualificationInventory, Vec<Item>)> {
    items.extend([
        Item::Run {
            id: "extract".into(),
            source: RunSource::LegacyIndex { index: 0 },
        },
        Item::Basis {
            id: "extraction".into(),
            source: Basis::Direct {
                run: key(scope, "extract"),
                locator: None,
            },
        },
        Item::Assignment {
            target: Target::Scope,
            mode: Mode::Append,
            bases: vec![key(scope, "extraction")],
        },
        Item::Domain {
            id: "snapshot".into(),
            key: DomainKey::Scope,
            parent: None,
            split: None,
        },
    ]);
    let mut domains = BTreeMap::new();
    for (index, claim) in claims.iter().enumerate() {
        let next = format!("domain-{}", domains.len());
        let domain = domains.entry(claim.domain.clone()).or_insert_with(|| {
            items.push(Item::Domain {
                id: next.clone(),
                key: DomainKey::Named {
                    key: TypedRoles {
                        definition: definition("CoverageDomain"),
                        roles: BTreeMap::from([(
                            "label".into(),
                            Value::String(claim.domain.clone()),
                        )]),
                    },
                },
                parent: Some("snapshot".into()),
                split: None,
            });
            next
        });
        items.push(Item::Claim {
            id: format!("claim-{index}"),
            definition: claim.definition.clone(),
            domain: domain.clone(),
            conditions: claim.conditions.clone(),
            coverage: claim.coverage.clone(),
            bases: vec![key(scope, "extraction")],
            legacy_index: Some(u32::try_from(index)?),
            legacy_domain: Some(claim.domain.clone()),
        });
    }
    anyhow::ensure!(
        items.len() <= graphite_schema::MAX_ELEMENTS,
        "native qualification inventory exceeds limit"
    );
    let mut counts = QualificationCounts::default();
    for item in &items {
        match item {
            Item::Run { .. } => counts.runs += 1,
            Item::Basis { .. } => counts.bases += 1,
            Item::Assignment { .. } => counts.assignments += 1,
            Item::Domain { .. } => counts.domains += 1,
            Item::Claim { .. } => counts.claims += 1,
            Item::Batch { .. } => counts.batches += 1,
            Item::BatchMember { .. } => counts.batch_members += 1,
        }
    }
    Ok((QualificationInventory { version: 1, counts }, items))
}
