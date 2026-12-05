use super::*;
use crate::facts::{QualificationCounts, QualificationInventory};
use graphite_schema::{
    qualification::{Basis, Item, Key, Mode, Premise, RunSource, Target, TypedRoles},
    DefinitionId,
};
use std::collections::BTreeSet;

pub(super) fn keys<'a>(keys: impl IntoIterator<Item = &'a Key>) -> Value {
    Value::List(
        keys.into_iter()
            .map(|k| {
                Value::Record(BTreeMap::from([
                    ("scope".into(), text(&k.scope)),
                    ("id".into(), text(&k.id)),
                ]))
            })
            .collect(),
    )
}
pub(super) struct Proofs<'a> {
    scope: &'a str,
    context: TypedRoles,
    items: Vec<Item>,
    control: &'a dyn FactControl,
    bytes: usize,
}
impl<'a> Proofs<'a> {
    pub fn new(
        scope: &'a str,
        view: &graphite_schema::system::SystemView,
        control: &'a dyn FactControl,
    ) -> Result<Self, FactError> {
        let mut p = Self {
            scope,
            context: TypedRoles {
                definition: derivation::definition_id("Evaluation"),
                roles: BTreeMap::from([
                    ("view".into(), reference(&view.identity)),
                    ("environment".into(), text(&view.environment)),
                    ("rule".into(), text(profile::RULE)),
                ]),
            },
            items: vec![],
            control,
            bytes: 0,
        };
        // This is our execution of the rule; upstream run inventories supply no implicit evidence.
        p.push(Item::Run {
            id: "evaluation".into(),
            source: RunSource::LegacyIndex { index: 0 },
        })?;
        Ok(p)
    }
    fn key(&self, id: &str) -> Key {
        Key {
            scope: self.scope.into(),
            id: id.into(),
        }
    }
    fn push(&mut self, item: Item) -> Result<(), FactError> {
        let size = graphite_schema::qualification::encode_item(&item)?.len();
        self.bytes = self
            .bytes
            .checked_add(size)
            .ok_or_else(|| FactError::Invalid("system qualification size overflow".into()))?;
        if self.bytes > 32 * 1024 * 1024 || self.items.len() >= graphite_schema::MAX_ELEMENTS {
            return Err(FactError::Invalid(
                "system qualification output exceeds its bounded budget".into(),
            ));
        }
        self.control.checkpoint(1, size as u64)?;
        self.items.push(item);
        Ok(())
    }
    fn basis(&mut self, id: &str, premises: Vec<Premise>) -> Result<(), FactError> {
        self.push(Item::Basis {
            id: id.into(),
            source: Basis::Derived {
                rule: DefinitionId {
                    namespace: "graphite.system.exact-route".into(),
                    name: "highest-priority".into(),
                    version: "1".into(),
                },
                run: Some(self.key("evaluation")),
                premises,
                context: self.context.clone(),
            },
        })
    }
    fn assign(&mut self, target: Target, id: &str) -> Result<(), FactError> {
        self.push(Item::Assignment {
            target,
            mode: Mode::Replace,
            bases: vec![self.key(id)],
        })
    }
    pub fn input(
        &mut self,
        source: &RecordRef,
        output: &RecordRef,
        detail: Option<&RecordRef>,
    ) -> Result<(), FactError> {
        let id = format!("input/{}", output.id);
        self.basis(
            &id,
            vec![Premise::Record {
                reference: source.clone(),
            }],
        )?;
        for r in std::iter::once(output).chain(detail) {
            self.assign(
                Target::Record {
                    reference: r.clone(),
                },
                &id,
            )?;
        }
        Ok(())
    }
    pub fn coverage(
        &mut self,
        source: &crate::system_profile::CoverageBasis,
        output: &RecordRef,
        detail: Option<&RecordRef>,
    ) -> Result<(), FactError> {
        let id = format!("coverage/{}", output.id);
        let mut premises = vec![Premise::Record {
            reference: source.anchor.clone(),
        }];
        premises.extend(
            claim_keys(source)
                .into_iter()
                .map(|reference| Premise::Coverage { reference }),
        );
        self.basis(&id, premises)?;
        for r in std::iter::once(output).chain(detail) {
            self.assign(
                Target::Record {
                    reference: r.clone(),
                },
                &id,
            )?;
        }
        Ok(())
    }
    pub fn finish(
        mut self,
        v: &dyn VerifiedSystemView,
        counts: &BTreeMap<&str, usize>,
    ) -> Result<(QualificationInventory, Vec<Item>), FactError> {
        let mut premises = Vec::new();
        for reference in v.premises() {
            self.control.checkpoint(1, 0)?;
            premises.push(Premise::Record {
                reference: reference.clone(),
            });
        }
        let mut claims = BTreeSet::new();
        for lookup in v.coverage_bases() {
            self.control.checkpoint(1, 0)?;
            claims.extend(claim_keys(lookup));
        }
        premises.extend(
            claims
                .into_iter()
                .map(|reference| Premise::Coverage { reference }),
        );
        self.basis("rule", premises)?;
        for family in ["Evaluation", "Resolution", "Candidate"] {
            self.assign(
                Target::Family {
                    definition: derivation::definition_id(family),
                },
                "rule",
            )?;
        }
        let input = counts["InputPremise"] as u64;
        let coverage = counts["CoverageBasis"] as u64;
        let counts = QualificationCounts {
            runs: 1,
            bases: 1 + input + coverage,
            assignments: 3
                + input
                + coverage
                + counts["SourceEvidence"] as u64
                + counts["CoverageDecision"] as u64,
            ..Default::default()
        };
        Ok((QualificationInventory { version: 1, counts }, self.items))
    }
}
fn claim_keys(b: &crate::system_profile::CoverageBasis) -> BTreeSet<Key> {
    b.qualified
        .as_ref()
        .and_then(|q| q.evaluation.as_ref())
        .into_iter()
        .flat_map(|e| {
            e.applicable
                .iter()
                .chain(&e.conflicts)
                .chain(&e.exceptions)
                .chain(&e.overlaps)
        })
        .cloned()
        .collect()
}
