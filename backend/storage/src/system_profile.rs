//! Decode one explicit static-route view from immutable, verified input inventories.
//! The view owns membership and routing. A service's own snapshot owns observation
//! coverage and can contribute to multiple views without changing request identities.
use crate::facts::{
    federate,
    qualification::{qualified_view, QualifiedView},
    FactControl, FactError, FactFederation, FactInventory, FactStore, SnapshotDependency,
};
use graphite_schema::{
    qualification::{DomainKey, EffectiveCoverage, EffectiveEvidence},
    system::{self, profile},
    Coverage, CoverageClaim, DefinitionId, FactRecord, NodeRef, RecordRef, ReferenceResolver,
    Value,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, serde::Serialize)]
pub struct CoverageBasis {
    pub anchor: RecordRef,
    pub family: DefinitionId,
    pub snapshot: SnapshotDependency,
    pub claim: Option<CoverageClaim>,
    pub effective: Coverage,
    /// Present only if this family and exact conditions have qualified claims.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qualified: Option<QualifiedCoverage>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct QualifiedCoverage {
    /// An absent evaluation means that the producer did not map the exact anchor.
    pub evaluation: Option<EffectiveCoverage>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct Contribution {
    pub evidence: RecordRef,
    pub service: RecordRef,
    pub snapshot: SnapshotDependency,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct Membership {
    pub evidence: RecordRef,
    pub service: RecordRef,
    pub service_key: String,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct ObservationAttribution {
    pub observation: RecordRef,
    pub contribution: RecordRef,
    pub source_node: Option<NodeRef>,
}
mod sealed {
    pub trait Sealed {}
}
/// Only the verified snapshot decoder can supply this evidence to a rule writer.
pub trait VerifiedSystemView: sealed::Sealed {
    fn selected_snapshots(&self) -> &[SnapshotDependency];
    fn premises(&self) -> &BTreeSet<RecordRef>;
    fn attributions(&self) -> &[ObservationAttribution];
    fn view(&self) -> &system::SystemView;
    fn references(&self) -> &dyn ReferenceResolver;
    fn coverage_bases(&self) -> &[CoverageBasis];
    fn premise_evidence(&self) -> &BTreeMap<RecordRef, EffectiveEvidence>;
    fn contributions(&self) -> &[Contribution];
    fn memberships(&self) -> &[Membership];
    fn route_domains(&self) -> &[RecordRef];
}
struct Verified {
    snapshots: Vec<SnapshotDependency>,
    view: system::SystemView,
    references: ReadReferences,
    coverage: Vec<CoverageBasis>,
    evidence: BTreeMap<RecordRef, EffectiveEvidence>,
    contributions: Vec<Contribution>,
    memberships: Vec<Membership>,
    domains: Vec<RecordRef>,
    attributions: Vec<ObservationAttribution>,
}
impl sealed::Sealed for Verified {}
impl VerifiedSystemView for Verified {
    fn selected_snapshots(&self) -> &[SnapshotDependency] {
        &self.snapshots
    }
    fn premises(&self) -> &BTreeSet<RecordRef> {
        &self.references.records
    }
    fn attributions(&self) -> &[ObservationAttribution] {
        &self.attributions
    }
    fn view(&self) -> &system::SystemView {
        &self.view
    }
    fn references(&self) -> &dyn ReferenceResolver {
        &self.references
    }
    fn premise_evidence(&self) -> &BTreeMap<RecordRef, EffectiveEvidence> {
        &self.evidence
    }
    fn coverage_bases(&self) -> &[CoverageBasis] {
        &self.coverage
    }
    fn contributions(&self) -> &[Contribution] {
        &self.contributions
    }
    fn memberships(&self) -> &[Membership] {
        &self.memberships
    }
    fn route_domains(&self) -> &[RecordRef] {
        &self.domains
    }
}
#[derive(Default)]
struct ReadReferences {
    records: BTreeSet<RecordRef>,
    nodes: BTreeSet<NodeRef>,
}
impl ReferenceResolver for ReadReferences {
    fn has_record(&self, r: &RecordRef) -> bool {
        self.records.contains(r)
    }
    fn has_node(&self, scope: &str, id: u32) -> bool {
        self.nodes.contains(&NodeRef {
            scope: scope.into(),
            id,
        })
    }
}
fn invalid(message: &str) -> FactError {
    FactError::Invalid(message.into())
}
fn field<'a>(r: &'a FactRecord, key: &str) -> Result<&'a Value, FactError> {
    r.roles
        .get(key)
        .ok_or_else(|| invalid("missing required static-route field"))
}
fn reference<'a>(r: &'a FactRecord, key: &str) -> Result<&'a RecordRef, FactError> {
    match field(r, key)? {
        Value::RecordRef(v) => Ok(v),
        _ => Err(invalid("invalid static-route reference")),
    }
}
fn label(v: &Value) -> Result<String, FactError> {
    match v {
        Value::String(v)
            if v.len() <= 4096 && !v.trim().is_empty() && !v.chars().any(char::is_control) =>
        {
            Ok(v.clone())
        }
        _ => Err(invalid("invalid or oversized static-route text")),
    }
}
fn text(r: &FactRecord, key: &str) -> Result<String, FactError> {
    label(field(r, key)?)
}
fn optional(r: &FactRecord, key: &str) -> Result<Option<String>, FactError> {
    r.roles.get(key).map(label).transpose()
}

const MAX_VIEW_BYTES: usize = 32 * 1024 * 1024;

struct Inventory<'a> {
    stores: BTreeMap<&'a str, &'a FactStore>,
    qualified: Option<(String, Box<dyn QualifiedView + 'a>)>,
    federation: &'a dyn FactFederation,
    control: &'a dyn FactControl,
    refs: ReadReferences,
    bytes: usize,
    rows: usize,
}
impl<'a> Inventory<'a> {
    fn qualification(&mut self, scope: &str) -> Result<Option<&dyn QualifiedView>, FactError> {
        if self.store(scope)?.spec().qualification.is_none() {
            return Ok(None);
        }
        // Scans are grouped by owner. Keep one validated dependency closure at a time.
        if self
            .qualified
            .as_ref()
            .is_none_or(|(current, _)| current != scope)
        {
            self.qualified = None;
            let stores: Vec<_> = self.stores.values().copied().collect();
            self.qualified = Some((
                scope.to_owned(),
                Box::new(qualified_view(&stores, scope, self.control)?),
            ));
        }
        Ok(self
            .qualified
            .as_ref()
            .map(|(_, view)| view.as_ref() as &dyn QualifiedView))
    }
    fn charge_proof(&mut self, proof: &impl serde::Serialize) -> Result<(), FactError> {
        // Account for repeated keys and escaped strings without allocating a second proof.
        struct Size(usize);
        impl std::io::Write for Size {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0 = self.0.checked_sub(buf.len()).ok_or_else(|| {
                    std::io::Error::other("system profile evidence budget exceeded")
                })?;
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let remaining = MAX_VIEW_BYTES - self.bytes;
        let mut size = Size(remaining);
        serde_json::to_writer(&mut size, proof)?;
        let used = remaining - size.0;
        self.bytes += used;
        self.control.checkpoint(1, used as u64)
    }
    fn store(&self, scope: &str) -> Result<&FactStore, FactError> {
        self.stores
            .get(scope)
            .copied()
            .ok_or_else(|| invalid("missing explicit system snapshot"))
    }
    fn read(
        &mut self,
        scope: &str,
        name: &str,
        mut select: impl FnMut(&FactRecord) -> Result<bool, FactError>,
    ) -> Result<Vec<FactRecord>, FactError> {
        let expected = profile::definitions()
            .iter()
            .find(|d| d.id.name == name)
            .expect("profile family");
        let Some(actual) = self.store(scope)?.registry().definition(&expected.id) else {
            return Ok(vec![]);
        };
        if actual != expected {
            return Err(FactError::Schema(graphite_schema::SchemaError::Conflict(
                expected.id.clone(),
            )));
        }
        let mut out = vec![];
        self.federation
            .scan(scope, &expected.id, self.control, &mut |r| {
                if select(r)? {
                    let bytes = graphite_schema::encode_record(r)?.len();
                    self.rows += 1;
                    self.bytes = self
                        .bytes
                        .checked_add(bytes)
                        .ok_or_else(|| invalid("system profile input size overflow"))?;
                    if self.rows > graphite_schema::MAX_ELEMENTS || self.bytes > MAX_VIEW_BYTES {
                        return Err(invalid("system profile exceeds its bounded view budget"));
                    }
                    self.control.checkpoint(1, bytes as u64)?;
                    self.refs.records.insert(r.reference.clone());
                    if let Some(Value::NodeRef(node)) = r.roles.get("source_node") {
                        self.refs.nodes.insert(node.clone());
                    }
                    out.push(r.clone());
                }
                Ok(())
            })?;
        Ok(out)
    }
    fn coverage(
        &mut self,
        anchor: &RecordRef,
        family: &str,
        environment: &str,
        bases: &mut Vec<CoverageBasis>,
    ) -> Result<Coverage, FactError> {
        let store = self.store(&anchor.scope)?;
        let family = profile::definition_id(family);
        let conditions = profile::coverage_conditions(environment);
        let mut found = None;
        for claim in &store.spec().coverage {
            self.control.checkpoint(1, 0)?;
            if claim.scope == anchor.scope
                && claim.definition == family
                && claim.domain == anchor.id
                && claim.conditions == conditions
            {
                found = Some(claim.clone());
                break;
            }
        }
        let snapshot = store.snapshot();
        let qualified = match self.qualification(&anchor.scope)? {
            Some(q) if q.has_coverage_claims(&family, &conditions)? => Some(QualifiedCoverage {
                evaluation: q.effective_coverage(
                    &family,
                    &DomainKey::Record {
                        reference: anchor.clone(),
                    },
                    &conditions,
                )?,
            }),
            _ => None,
        };
        let state = match &qualified {
            Some(q) => q
                .evaluation
                .as_ref()
                .map_or_else(|| Coverage::Unknown, |e| e.state.clone()),
            None => found
                .as_ref()
                .map_or_else(|| Coverage::Unknown, |c| c.coverage.clone()),
        };
        let basis = CoverageBasis {
            anchor: anchor.clone(),
            snapshot,
            family,
            claim: found,
            effective: state.clone(),
            qualified,
        };
        self.charge_proof(&basis)?;
        bases.push(basis);
        Ok(state)
    }
}
/// Open stores are explicitly supplied by the caller's generation leases. A profile
/// with no matching collection claim stays open even after its physical rows validate.
pub fn decode_system_view(
    stores: &[&FactStore],
    identity: &RecordRef,
    control: &dyn FactControl,
) -> Result<impl VerifiedSystemView, FactError> {
    if identity.definition != profile::definition_id("SystemView") {
        return Err(invalid("unsupported system view profile identity"));
    }
    let federation = federate(stores, control)?;
    let mut input = Inventory {
        stores: stores
            .iter()
            .map(|s| (s.spec().scope.as_str(), *s))
            .collect(),
        qualified: None,
        federation: &federation,
        control,
        refs: Default::default(),
        bytes: 0,
        rows: 0,
    };
    let view_row = input
        .read(&identity.scope, "SystemView", |r| {
            Ok(r.reference == *identity)
        })?
        .pop()
        .ok_or_else(|| invalid("selected system view was not recorded"))?;
    let environment = text(&view_row, "environment")?;
    let mut coverage = vec![];
    let membership_rows = input.read(&identity.scope, "Membership", |r| {
        Ok(reference(r, "view")? == identity)
    })?;
    let service_inventory = input.coverage(identity, "Membership", &environment, &mut coverage)?;
    let mut by_service = BTreeMap::new();
    for r in membership_rows {
        if by_service
            .insert(reference(&r, "service")?.clone(), r.reference)
            .is_some()
        {
            return Err(invalid("repeated service occurrence in view membership"));
        }
    }
    let mut view = system::SystemView {
        identity: identity.clone(),
        environment: environment.clone(),
        service_inventory,
        services: vec![],
        requests: vec![],
        routes: vec![],
        route_domains: vec![],
        providers: vec![],
    };
    let mut memberships = vec![];
    let mut contributions = BTreeMap::new();
    let mut attributions = Vec::new();
    let mut handlers = BTreeSet::new();
    let scopes: BTreeSet<_> = by_service.keys().map(|s| s.scope.clone()).collect();
    for scope in scopes {
        let selected = |r: &FactRecord| -> Result<bool, FactError> {
            let service = reference(r, "service")?;
            if by_service.contains_key(service) && service.scope != scope {
                return Err(invalid("observations of a selected service must be owned by its authoritative snapshot"));
            }
            Ok(by_service.contains_key(service))
        };
        let services = input.read(&scope, "ServiceRevision", |r| {
            Ok(by_service.contains_key(&r.reference))
        })?;
        let mut direct = BTreeSet::from([scope.as_str()]);
        let origin = input.stores[scope.as_str()];
        for dependency in &origin.spec().dependencies {
            control.checkpoint(1, 0)?;
            direct.insert(dependency.scope.as_str());
        }
        for r in input.read(&scope, "Contribution", &selected)? {
            let service = reference(&r, "service")?.clone();
            let source_scope = text(&r, "source_scope")?;
            if !direct.contains(source_scope.as_str()) {
                return Err(invalid(
                    "service contribution points outside its bound source scopes",
                ));
            }
            contributions.insert(
                r.reference.clone(),
                Contribution {
                    evidence: r.reference,
                    service,
                    snapshot: input.store(&source_scope)?.snapshot(),
                },
            );
        }
        for r in input.read(&scope, "Request", &selected)? {
            let c = contribution(&r, &contributions)?;
            if let Some(Value::NodeRef(node)) = r.roles.get("source_node") {
                if node.scope != c.snapshot.base_binding {
                    return Err(invalid("request node is outside its contribution"));
                }
            }
            attributions.push(ObservationAttribution {
                observation: r.reference.clone(),
                contribution: c.evidence.clone(),
                source_node: r.roles.get("source_node").and_then(|v| {
                    if let Value::NodeRef(n) = v {
                        Some(n.clone())
                    } else {
                        None
                    }
                }),
            });
            view.requests.push(system::Request {
                evidence: r.reference.clone(),
                service: c.service.clone(),
                protocol: text(&r, "protocol")?,
                operation: text(&r, "operation")?,
                path: text(&r, "path")?,
                destination_alias: optional(&r, "destination_alias")?,
            });
        }
        for r in input.read(&scope, "Provider", selected)? {
            let c = contribution(&r, &contributions)?;
            let handler = reference(&r, "handler")?.clone();
            if handler.scope != c.snapshot.scope {
                return Err(invalid(
                    "provider handler must come from its attributed contribution snapshot",
                ));
            }
            handlers.insert(handler.clone());
            attributions.push(ObservationAttribution {
                observation: r.reference.clone(),
                contribution: c.evidence.clone(),
                source_node: None,
            });
            view.providers.push(system::Provider {
                evidence: r.reference.clone(),
                service: c.service.clone(),
                protocol: text(&r, "protocol")?,
                operation: text(&r, "operation")?,
                path: text(&r, "path")?,
                handler,
            });
        }
        for r in services {
            memberships.push(Membership {
                evidence: by_service[&r.reference].clone(),
                service: r.reference.clone(),
                service_key: text(&r, "service_key")?,
            });
            view.services.push(system::Service {
                identity: r.reference.clone(),
                revision: optional(&r, "revision")?,
                request_coverage: input.coverage(
                    &r.reference,
                    "Request",
                    &environment,
                    &mut coverage,
                )?,
                provider_coverage: input.coverage(
                    &r.reference,
                    "Provider",
                    &environment,
                    &mut coverage,
                )?,
            });
        }
    }
    if memberships.len() != by_service.len() {
        return Err(invalid("one or more service declarations are unavailable"));
    }
    let handler_scopes: BTreeSet<_> = handlers
        .iter()
        .map(|r: &RecordRef| r.scope.clone())
        .collect();
    for scope in handler_scopes {
        for r in input.read(&scope, "Handler", |r| Ok(handlers.contains(&r.reference)))? {
            let _ = text(&r, "symbol")?;
            handlers.remove(&r.reference);
            if let Some(Value::NodeRef(node)) = r.roles.get("source_node") {
                if node.scope != input.store(&scope)?.spec().base_binding {
                    return Err(invalid("handler node outside provider contribution"));
                }
            }
        }
    }
    if !handlers.is_empty() {
        return Err(invalid("missing handler observation"));
    }
    let mut domains = vec![];
    let mut domain_keys = BTreeSet::new();
    for r in input.read(&identity.scope, "RouteDomain", |r| {
        Ok(reference(r, "view")? == identity)
    })? {
        let caller = reference(&r, "caller")?.clone();
        let alias = text(&r, "alias")?;
        if !by_service.contains_key(&caller) || !domain_keys.insert((caller.clone(), alias.clone()))
        {
            return Err(invalid("ambiguous or unowned route domain"));
        }
        view.route_domains.push(system::RouteDomain {
            caller,
            alias,
            environment: environment.clone(),
            coverage: input.coverage(&r.reference, "Route", &environment, &mut coverage)?,
        });
        domains.push(r.reference);
    }
    for r in input.read(&identity.scope, "Route", |r| {
        Ok(reference(r, "view")? == identity)
    })? {
        let caller = reference(&r, "caller")?.clone();
        let destination = reference(&r, "destination")?.clone();
        if !by_service.contains_key(&caller) || !by_service.contains_key(&destination) {
            return Err(invalid("view route endpoint outside membership"));
        }
        let Value::I32(priority) = field(&r, "priority")? else {
            return Err(invalid("route priority must be i32"));
        };
        view.routes.push(system::Route {
            evidence: r.reference.clone(),
            environment: environment.clone(),
            caller,
            alias: text(&r, "alias")?,
            destination,
            priority: *priority,
        });
    }
    control.checkpoint(0, 0)?;
    let mut evidence = BTreeMap::new();
    let records = std::mem::take(&mut input.refs.records);
    for r in &records {
        if let Some(q) = input.qualification(&r.scope)? {
            let e = q.qualify_record(r)?;
            input.charge_proof(&e)?;
            evidence.insert(r.clone(), e);
        }
    }
    input.refs.records = records;
    let selected: BTreeSet<_> = input
        .refs
        .records
        .iter()
        .map(|r| r.scope.as_str())
        .chain(contributions.values().map(|c| c.snapshot.scope.as_str()))
        .collect();
    let snapshots = selected
        .into_iter()
        .map(|scope| input.store(scope).map(FactStore::snapshot))
        .collect::<Result<_, _>>()?;
    Ok(Verified {
        snapshots,
        view,
        references: input.refs,
        evidence,
        coverage,
        contributions: contributions.into_values().collect(),
        memberships,
        domains,
        attributions,
    })
}
fn contribution<'a>(
    r: &FactRecord,
    contributions: &'a BTreeMap<RecordRef, Contribution>,
) -> Result<&'a Contribution, FactError> {
    let c = contributions
        .get(reference(r, "contribution")?)
        .ok_or_else(|| invalid("missing contribution attribution"))?;
    if reference(r, "service")? != &c.service {
        return Err(invalid(
            "observation attributed to another service occurrence",
        ));
    }
    Ok(c)
}
