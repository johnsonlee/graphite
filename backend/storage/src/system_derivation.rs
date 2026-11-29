//! Persist a sealed rule evaluation into a caller-owned staging graph.
use crate::{
    facts::{
        DatasetSpec, FactControl, FactError, FactInventory, FactStore, FactWriter, FamilySpec,
    },
    system_profile::VerifiedSystemView,
    GraphSource,
};
use graphite_schema::{
    system::{derivation, exact_route_resolver, profile, BindingStatus, SystemResolver},
    Coverage, CoverageClaim, FactRecord, RecordRef, RunProvenance, SchemaError, Value,
};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap, path::Path};

/// The stage must already contain its final legacy base and have no fact inventory.
/// The caller publishes the whole stage only after this function succeeds. Inputs
/// are read-only. Transitive stores can validate the inputs without becoming direct
/// evidence in the output. The returned reference identifies its Evaluation row.
pub fn write_system_derivation(
    stage: &Path,
    verified: &dyn VerifiedSystemView,
    stores: &[&FactStore],
    control: &dyn FactControl,
) -> Result<RecordRef, FactError> {
    let snapshots = verified.selected_snapshots();
    let mut supplied = BTreeMap::new();
    for store in stores {
        control.checkpoint(1, 0)?;
        if supplied
            .insert(store.spec().scope.as_str(), *store)
            .is_some()
        {
            return Err(FactError::Invalid(
                "duplicate supplied snapshot scope".into(),
            ));
        }
    }
    let mut pending: Vec<_> = snapshots.iter().collect();
    let mut closure = BTreeMap::new();
    while let Some(source) = pending.pop() {
        control.checkpoint(1, 0)?;
        let store = supplied.get(source.scope.as_str()).ok_or_else(|| {
            FactError::Invalid("missing required system derivation snapshot".into())
        })?;
        if store.snapshot() != *source {
            return Err(FactError::Invalid(
                "derived evidence requires its exact input snapshot".into(),
            ));
        }
        if closure.insert(source.scope.as_str(), *store).is_none() {
            pending.extend(&store.spec().dependencies);
        }
    }
    let view = verified.view();
    let base = FactStore::base_binding_controlled(&GraphSource::Dir(stage.to_owned()), control)?;
    let seed = serde_json::to_vec(&(
        derivation::NAMESPACE,
        "1",
        profile::RULE,
        &view.identity,
        &view.environment,
        &base,
        snapshots,
    ))?;
    let scope = format!(
        "exact-route:{}",
        crate::container::hex(&Sha256::digest(seed))
    );
    let mut rows = Rows::new(&scope, control);
    let evaluation = rows.add(
        "Evaluation",
        "view",
        [
            ("view", reference(&view.identity)),
            ("environment", text(&view.environment)),
            ("rule", text(profile::RULE)),
        ],
    )?;
    let mut anchors = BTreeMap::new();
    for (i, r) in verified.premises().iter().enumerate() {
        let role = match r.definition.name.as_str() {
            "SystemView" => "system_view",
            "ServiceRevision" => "service_revision",
            "Membership" => "membership",
            "Contribution" => "contribution",
            "Request" => "request",
            "Provider" => "provider",
            "RouteDomain" => "route_domain",
            "Route" => "route",
            "Handler" => "handler",
            _ => {
                return Err(FactError::Invalid(
                    "unsupported exact-route premise family".into(),
                ))
            }
        };
        let anchor = rows.add(
            "InputPremise",
            &i.to_string(),
            [("evaluation", reference(&evaluation)), (role, reference(r))],
        )?;
        anchors.insert(r, anchor);
    }
    let conditions = profile::coverage_conditions(&view.environment);
    for (i, basis) in verified.coverage_bases().iter().enumerate() {
        let anchor = anchors.get(&basis.anchor).ok_or_else(|| {
            FactError::Invalid("coverage anchor missing from verified premises".into())
        })?;
        let state = basis
            .claim
            .as_ref()
            .map(|c| &c.coverage)
            .unwrap_or(&Coverage::Unknown);
        let (name, gaps) = match state {
            Coverage::Complete => ("complete", &[][..]),
            Coverage::Unknown => ("unknown", &[][..]),
            Coverage::Partial { gaps } => ("partial", gaps.as_slice()),
        };
        let pairs = conditions
            .iter()
            .map(|(k, v)| {
                Value::Record(BTreeMap::from([
                    ("key".into(), text(k)),
                    ("value".into(), text(v)),
                ]))
            })
            .collect();
        rows.add(
            "CoverageBasis",
            &i.to_string(),
            [
                ("evaluation", reference(&evaluation)),
                ("anchor", reference(anchor)),
                ("source_scope", text(&basis.snapshot.scope)),
                ("base_binding", text(&basis.snapshot.base_binding)),
                ("catalog_sha256", text(&basis.snapshot.catalog_sha256)),
                ("family_namespace", text(&basis.family.namespace)),
                ("family_name", text(&basis.family.name)),
                ("family_version", text(&basis.family.version)),
                ("domain", text(&basis.anchor.id)),
                ("conditions", Value::List(pairs)),
                ("claim_present", Value::Bool(basis.claim.is_some())),
                ("coverage", text(name)),
                ("gaps", strings(gaps)),
            ],
        )?;
    }
    let interrupted = RefCell::new(None);
    let polled = || {
        control.checkpoint(1, 0).map_err(|error| {
            *interrupted.borrow_mut() = Some(error);
            SchemaError::Invalid("interrupted exact-route evaluation".into())
        })
    };
    let result = exact_route_resolver()
        .resolve(view, verified.references(), &polled)
        .map_err(|error| interrupted.into_inner().unwrap_or(FactError::Schema(error)))?;
    let counts = BTreeMap::from([
        ("Evaluation", 1),
        ("InputPremise", verified.premises().len()),
        ("CoverageBasis", verified.coverage_bases().len()),
        ("Resolution", view.requests.len()),
        ("Candidate", result.iter().map(|r| r.candidates.len()).sum()),
    ]);
    for (i, result) in result.into_iter().enumerate() {
        let status = match result.status {
            BindingStatus::Bound => "bound",
            BindingStatus::Candidates => "candidates",
            BindingStatus::Excluded => "excluded",
            BindingStatus::Unresolved => "unresolved",
        };
        let resolution = rows.add(
            "Resolution",
            &i.to_string(),
            [
                ("evaluation", reference(&evaluation)),
                ("request", reference(&result.request)),
                ("caller", reference(&result.caller)),
                ("status", text(status)),
                (
                    "candidate_domain_closed",
                    Value::Bool(result.candidate_domain_closed),
                ),
                ("gaps", strings(&result.gaps)),
            ],
        )?;
        for (j, c) in result.candidates.into_iter().enumerate() {
            rows.add(
                "Candidate",
                &format!("{i}.{j}"),
                [
                    ("resolution", reference(&resolution)),
                    ("service", reference(&c.service)),
                    ("handler", reference(&c.handler)),
                    (
                        "routes",
                        Value::List(c.routes.into_iter().map(Value::RecordRef).collect()),
                    ),
                    (
                        "providers",
                        Value::List(c.providers.into_iter().map(Value::RecordRef).collect()),
                    ),
                ],
            )?;
        }
    }
    let families = profile::definitions()
        .iter()
        .chain(derivation::definitions())
        .map(|def| FamilySpec {
            definition: def.clone(),
            count: if def.id.namespace == derivation::NAMESPACE {
                *counts
                    .get(def.id.name.as_str())
                    .expect("derived inventory family") as u64
            } else {
                0
            },
        })
        .collect();
    let coverage = derivation::definitions()
        .iter()
        .map(|d| CoverageClaim {
            scope: scope.clone(),
            definition: d.id.clone(),
            domain: "records produced by this evaluation of observed inputs".into(),
            conditions: conditions.clone(),
            coverage: Coverage::Complete,
        })
        .collect();
    let spec = DatasetSpec {
        scope: scope.clone(),
        base_binding: base,
        dependencies: snapshots.to_vec(),
        families,
        coverage,
        runs: vec![RunProvenance {
            run_id: Some(scope.clone()),
            producer: Some(profile::RULE.into()),
            version: Some("1".into()),
            inputs: Some(snapshots.iter().map(|s| s.scope.clone()).collect()),
            options: Some(conditions),
        }],
    };
    FactWriter::write_with_dependencies_controlled(
        stage,
        spec,
        rows.records.into_iter().map(Ok),
        &closure.into_values().collect::<Vec<_>>(),
        control,
    )?;
    Ok(evaluation)
}

fn text(s: &str) -> Value {
    Value::String(s.into())
}
fn reference(r: &RecordRef) -> Value {
    Value::RecordRef(r.clone())
}
fn strings(s: &[String]) -> Value {
    Value::List(s.iter().map(|v| text(v)).collect())
}

struct Rows<'a> {
    scope: &'a str,
    control: &'a dyn FactControl,
    records: Vec<FactRecord>,
    bytes: usize,
}
impl<'a> Rows<'a> {
    fn new(scope: &'a str, control: &'a dyn FactControl) -> Self {
        Self {
            scope,
            control,
            records: vec![],
            bytes: 0,
        }
    }
    fn add<const N: usize>(
        &mut self,
        family: &str,
        id: &str,
        roles: [(&str, Value); N],
    ) -> Result<RecordRef, FactError> {
        let r = RecordRef {
            scope: self.scope.into(),
            definition: derivation::definition_id(family),
            id: id.into(),
        };
        let row = FactRecord {
            reference: r.clone(),
            roles: roles.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        };
        let size = graphite_schema::encode_record(&row)?.len();
        self.bytes += size;
        if self.bytes > 32 * 1024 * 1024 || self.records.len() >= graphite_schema::MAX_ELEMENTS {
            return Err(FactError::Invalid(
                "system derivation exceeds its bounded output budget".into(),
            ));
        }
        self.control.checkpoint(1, size as u64)?;
        self.records.push(row);
        Ok(r)
    }
}
