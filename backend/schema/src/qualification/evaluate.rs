use super::*;
use crate::{Coverage, DefinitionId};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Grounded,
    Unknown,
    Cyclic,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Layer {
    pub target: Target,
    pub mode: Mode,
    pub bases: Vec<Key>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EffectiveEvidence {
    pub layers: Vec<Layer>,
    pub bases: BTreeSet<Key>,
    pub support: Support,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EffectiveCoverage {
    pub state: Coverage,
    pub applicable: Vec<Key>,
    pub conflicts: Vec<Key>,
    pub exceptions: Vec<Key>,
    pub overlaps: Vec<Key>,
}
impl EffectiveCoverage {
    pub fn closed(&self) -> bool {
        self.state == Coverage::Complete
    }
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Visit {
    Record(RecordRef),
    Basis(Key),
    Claim(Key),
}
impl Qualification<'_> {
    fn layers(
        &self,
        record: &RecordRef,
        work: &mut Work<'_>,
    ) -> Result<(Vec<Layer>, BTreeSet<Key>), SchemaError> {
        if record.scope != self.inputs.scope {
            return Err(invalid("record belongs to another qualification snapshot"));
        }
        self.record(record)?;
        let mut targets = vec![
            Target::Scope,
            Target::Family {
                definition: record.definition.clone(),
            },
        ];
        if let Some(index) = self.members.get(record) {
            let Item::BatchMember { batch_id, .. } = &self.items[*index] else {
                unreachable!()
            };
            targets.push(Target::Batch {
                id: batch_id.clone(),
            });
        }
        targets.push(Target::Record {
            reference: record.clone(),
        });
        let mut bases = BTreeSet::new();
        let mut layers = Vec::new();
        for target in targets {
            work.tick()?;
            if let Some(i) = self.assignments.get(&target) {
                let Item::Assignment {
                    mode,
                    bases: assigned,
                    ..
                } = &self.items[*i]
                else {
                    unreachable!()
                };
                if *mode == Mode::Replace {
                    bases.clear()
                }
                for k in assigned {
                    work.tick()?;
                    bases.insert(k.clone());
                }
                layers.push(Layer {
                    target,
                    mode: *mode,
                    bases: assigned.clone(),
                });
            }
        }
        Ok((layers, bases))
    }
    pub fn qualify_record(
        &self,
        record: &RecordRef,
        work: &mut Work<'_>,
    ) -> Result<EffectiveEvidence, SchemaError> {
        let (layers, bases) = self.layers(record, work)?;
        let mut path = BTreeSet::from([Visit::Record(record.clone())]);
        let support = self.alternatives(bases.iter(), &mut path, work)?;
        Ok(EffectiveEvidence {
            layers,
            bases,
            support,
        })
    }
    /// Resolve an exact local basis or claim for a verified dependent snapshot.
    pub fn basis_support(
        &self,
        id: &str,
        work: &mut Work<'_>,
    ) -> Result<Option<Support>, SchemaError> {
        if !self.bases.contains_key(id) {
            return Ok(None);
        }
        self.trace(Visit::Basis(self.key(id)), &mut BTreeSet::new(), work)
            .map(Some)
    }
    pub fn claim_support(
        &self,
        id: &str,
        work: &mut Work<'_>,
    ) -> Result<Option<Support>, SchemaError> {
        if !self.claims.contains_key(id) {
            return Ok(None);
        }
        self.trace(Visit::Claim(self.key(id)), &mut BTreeSet::new(), work)
            .map(Some)
    }
    fn alternatives<'a>(
        &self,
        keys: impl IntoIterator<Item = &'a Key>,
        path: &mut BTreeSet<Visit>,
        work: &mut Work<'_>,
    ) -> Result<Support, SchemaError> {
        let mut result = Support::Unknown;
        for key in keys {
            match self.trace(Visit::Basis(key.clone()), path, work)? {
                Support::Grounded => return Ok(Support::Grounded),
                Support::Cyclic => result = Support::Cyclic,
                _ => {}
            }
        }
        Ok(result)
    }
    fn trace(
        &self,
        v: Visit,
        path: &mut BTreeSet<Visit>,
        work: &mut Work<'_>,
    ) -> Result<Support, SchemaError> {
        work.tick()?;
        if path.contains(&v) {
            return Ok(Support::Cyclic);
        }
        if path.len() >= crate::registry::MAX_VALUE_DEPTH {
            return Err(SchemaError::Limit("evidence explanation depth"));
        }
        path.insert(v.clone());
        let result = match &v {
            Visit::Record(r) if r.scope != self.inputs.scope => {
                work.external(|w| self.inputs.resolver.external_record_support(r, w))?
            }
            Visit::Record(r) => self.alternatives(self.layers(r, work)?.1.iter(), path, work)?,
            Visit::Claim(k) if k.scope != self.inputs.scope => {
                work.external(|w| self.inputs.resolver.external_claim_support(k, w))?
            }
            Visit::Claim(k) => {
                let Item::Claim { bases, .. } = &self.items[self.claims[&k.id]] else {
                    unreachable!()
                };
                self.alternatives(bases, path, work)?
            }
            Visit::Basis(k) if k.scope != self.inputs.scope => {
                work.external(|w| self.inputs.resolver.external_basis_support(k, w))?
            }
            Visit::Basis(k) => {
                let Item::Basis { source, .. } = &self.items[self.bases[&k.id]] else {
                    unreachable!()
                };
                match source {
                    Basis::Direct { .. } => Support::Grounded,
                    Basis::Derived { premises, .. } => {
                        let mut result = Support::Grounded;
                        for premise in premises {
                            let target = match premise {
                                Premise::Record { reference } => Visit::Record(reference.clone()),
                                Premise::Coverage { reference } => Visit::Claim(reference.clone()),
                            };
                            match self.trace(target, path, work)? {
                                Support::Grounded => {}
                                Support::Cyclic => result = Support::Cyclic,
                                Support::Unknown if result == Support::Grounded => {
                                    result = Support::Unknown
                                }
                                _ => {}
                            }
                        }
                        result
                    }
                }
            }
        };
        path.remove(&v);
        Ok(result)
    }
    fn lineage<'a>(
        &'a self,
        domain: &'a str,
        work: &mut Work<'_>,
    ) -> Result<Vec<&'a str>, SchemaError> {
        let mut p = Some(domain);
        let mut path = Vec::new();
        while let Some(id) = p {
            work.tick()?;
            path.push(id);
            p = self.domain(id).0;
        }
        path.reverse();
        Ok(path)
    }
    /// Selects exact conditions. Different partition dimensions may intersect.
    pub fn effective_coverage(
        &self,
        family: &DefinitionId,
        domain: &str,
        conditions: &BTreeMap<String, String>,
        work: &mut Work<'_>,
    ) -> Result<EffectiveCoverage, SchemaError> {
        let mut out = EffectiveCoverage {
            state: Coverage::Unknown,
            applicable: vec![],
            conflicts: vec![],
            exceptions: vec![],
            overlaps: vec![],
        };
        if !self.domains.contains_key(domain) {
            return Ok(out);
        }
        let query = self.lineage(domain, work)?;
        let mut nearest = 0;
        let mut containing = Vec::new();
        for (id, i) in &self.claims {
            work.tick()?;
            let Item::Claim {
                definition,
                domain: d,
                conditions: c,
                coverage,
                legacy_index,
                ..
            } = &self.items[*i]
            else {
                unreachable!()
            };
            if definition != family || c != conditions {
                continue;
            }
            let other = self.lineage(d, work)?;
            let mut common = 0;
            for (x, y) in query.iter().zip(&other) {
                work.tick()?;
                if x != y {
                    break;
                }
                common += 1;
            }
            let overlap = common < query.len() && common < other.len();
            if overlap {
                let a = self.domain(query[common]).1;
                let b = self.domain(other[common]).1;
                if matches!((a,b),(Some(a),Some(b)) if a.dimension==b.dimension&&a.branch!=b.branch)
                {
                    continue;
                }
            }
            let k = self.key(id);
            let state = if legacy_index.is_some()
                || self.trace(Visit::Claim(k.clone()), &mut BTreeSet::new(), work)?
                    == Support::Grounded
            {
                coverage
            } else {
                &Coverage::Unknown
            };
            if common == other.len() {
                if other.len() > nearest {
                    containing.clear();
                    nearest = other.len();
                }
                if other.len() == nearest {
                    containing.push((k, state));
                }
            } else if !matches!(state, Coverage::Complete) {
                if overlap {
                    out.overlaps.push(k)
                } else {
                    out.exceptions.push(k)
                }
            }
        }
        let mut gaps = BTreeSet::new();
        let mut kinds = BTreeSet::new();
        for (k, s) in &containing {
            out.applicable.push(k.clone());
            kinds.insert(match s {
                Coverage::Complete => 0,
                Coverage::Partial { gaps: g } => {
                    for gap in g {
                        work.tick()?;
                        gaps.insert(gap.clone());
                    }
                    1
                }
                Coverage::Unknown => 2,
            });
        }
        if kinds.len() > 1 {
            out.conflicts = out.applicable.clone();
        }
        if kinds.len() == 1 {
            out.state = match *kinds.first().unwrap() {
                0 => Coverage::Complete,
                1 => Coverage::Partial {
                    gaps: gaps.into_iter().collect(),
                },
                _ => Coverage::Unknown,
            };
        }
        if out.closed() && (!out.exceptions.is_empty() || !out.overlaps.is_empty()) {
            out.state = Coverage::Partial {
                gaps: vec!["qualification domain exceptions".into()],
            };
        }
        Ok(out)
    }
}
