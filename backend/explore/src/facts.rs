//! Explicit typed fact operations over leased graph generations.
use crate::facts_sources::{Inventory, ScopedInventory};
use crate::guard::{Outcome, QueryPermit};
use crate::query_job::{self, JobError};
use crate::registry::{GraphAcquireError, GraphLease};
use crate::routes::AppState;
use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use graphite_cypher::CypherError;
use graphite_schema::{compile_selection, decode_item, FactSelection, Registry, Selection};
use graphite_storage::facts::{
    federate, FactControl, FactError, FactFederation, FactInventory, FactStore, LegacyFactStore,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    io::Write,
    sync::Arc,
};

const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_WORK: u64 = 100_000_000;
const MAX_READ_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[cfg(test)]
#[path = "facts_completion_tests.rs"]
mod completion_tests;
#[path = "facts_projection.rs"]
mod projection;
#[path = "facts_qualification.rs"]
mod qualification;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    graphs: Vec<String>,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    legacy: bool,
    timeout_ms: Option<u64>,
    operation: Operation,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Inventory,
    Projections,
    Evidence {
        record: graphite_schema::RecordRef,
    },
    Qualification {
        scope: String,
        item_kind: qualification::ItemKind,
        id: String,
    },
    Coverage {
        scope: String,
        definition: graphite_schema::DefinitionId,
        domain: graphite_schema::qualification::DomainKey,
        #[serde(default)]
        conditions: std::collections::BTreeMap<String, String>,
    },
    Project {
        projection: graphite_schema::projection::ProjectionId,
        limit: Option<u64>,
        after: Option<Box<Cursor>>,
    },
    SystemResolve {
        view: graphite_schema::RecordRef,
    },
    SystemImpact {
        view: graphite_schema::RecordRef,
        service: graphite_schema::RecordRef,
        handler: graphite_schema::RecordRef,
    },
    Select {
        selection: Selection,
        limit: Option<u64>,
        after: Option<Box<Cursor>>,
        #[serde(default)]
        follow: Vec<String>,
    },
}

/// A continuation descriptor, not an authorization token. Query membership and
/// source versions are checked again on every page. No server-side row cache.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u32,
    query: String,
    snapshots: Vec<Snapshot>,
    /// Decimal string avoids numeric narrowing in JSON clients.
    matched_offset: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    graph: String,
    generation: String,
    scope: String,
    base_binding: String,
}

#[derive(Debug)]
enum Error {
    Facts(FactError),
    Execution(CypherError),
    UnknownInventory(String),
    OutputLimit,
    SchemaLimit(&'static str),
    StaleCursor,
}
impl From<FactError> for Error {
    fn from(error: FactError) -> Self {
        match error {
            FactError::Schema(graphite_schema::SchemaError::Limit(reason)) => {
                Self::SchemaLimit(reason)
            }
            other => Self::Facts(other),
        }
    }
}
impl From<graphite_schema::SchemaError> for Error {
    fn from(error: graphite_schema::SchemaError) -> Self {
        Self::from(FactError::from(error))
    }
}
impl Error {
    fn outcome(&self) -> Outcome {
        match self {
            Self::Execution(error) => Outcome::of(Some(error)),
            Self::OutputLimit | Self::SchemaLimit(_) => Outcome::BudgetExceeded,
            _ => Outcome::Failed,
        }
    }
    fn response(self) -> Response {
        let (status, code, message) = match self {
            Self::SchemaLimit(reason) => (
                StatusCode::TOO_MANY_REQUESTS,
                "facts_work_limit",
                format!("Fact query exceeded its schema operation limit: {reason}"),
            ),
            Self::StaleCursor => (StatusCode::CONFLICT, "facts_cursor_mismatch", "Cursor does not match this query, server session or graph versions; restart selection".into()),
            Self::Execution(CypherError::Timeout(ms)) => (
                StatusCode::GATEWAY_TIMEOUT,
                "facts_timeout",
                format!("Fact query exceeded {ms} ms"),
            ),
            Self::Execution(CypherError::Cancelled) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "facts_cancelled",
                "Fact query cancelled".into(),
            ),
            Self::Execution(CypherError::BudgetExceeded(_)) => (
                StatusCode::TOO_MANY_REQUESTS,
                "facts_work_limit",
                "Fact query exceeded its work or read-byte limit".into(),
            ),
            Self::Execution(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "facts_execution_failed",
                e.to_string(),
            ),
            Self::UnknownInventory(scope) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "facts_inventory_unknown",
                format!("No requested fact inventory for {scope}; coverage is unknown"),
            ),
            Self::OutputLimit => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "facts_response_limit",
                format!(
                    "Fact response exceeds {MAX_RESPONSE_BYTES} bytes; reduce selection or limit"
                ),
            ),
            Self::Facts(e) => {
                let (status, code) = match &e {
                    FactError::Integrity(_) | FactError::Io(_) => {
                        (StatusCode::INTERNAL_SERVER_ERROR, "facts_integrity_failed")
                    }
                    FactError::Unsupported(_) => {
                        (StatusCode::UNPROCESSABLE_ENTITY, "facts_unsupported")
                    }
                    _ => (StatusCode::BAD_REQUEST, "facts_invalid"),
                };
                (status, code, e.to_string())
            }
        };
        (
            status,
            axum::Json(json!({"code":code,"error":message,"execution_complete":false})),
        )
            .into_response()
    }
}

pub(crate) async fn query(State(state): State<Arc<AppState>>, body: axum::body::Bytes) -> Response {
    let request: Request = match decode_item(&body) {
        Ok(request) => request,
        Err(error) => return Error::from(error).response(),
    };
    if request.legacy && !request.dependencies.is_empty() {
        return Error::Facts(FactError::Invalid(
            "legacy projection does not accept external snapshot dependencies".into(),
        ))
        .response();
    }
    let graph_ids: Vec<_> = request
        .graphs
        .iter()
        .chain(&request.dependencies)
        .cloned()
        .collect();
    if request.graphs.is_empty() || graph_ids.len() > 1024 {
        return Error::Facts(FactError::Invalid(
            "graphs must contain 1..1024 explicit graph IDs".into(),
        ))
        .response();
    }
    let unique: BTreeSet<_> = graph_ids.iter().collect();
    if unique.len() != graph_ids.len() {
        return Error::Facts(FactError::Invalid("duplicate graph ID".into())).response();
    }
    let leases =
        match state.registry.acquire_ids(&graph_ids) {
            Ok(leases) => leases,
            Err(GraphAcquireError::NotLoaded(id)) => return (
                StatusCode::NOT_FOUND,
                axum::Json(
                    json!({"code":"facts_graph_not_loaded","graph":id,"execution_complete":false}),
                ),
            )
                .into_response(),
            Err(GraphAcquireError::Invalid(message)) => {
                return Error::Facts(FactError::Invalid(message)).response()
            }
        };
    let permit = match state.guard.try_acquire_facts(request.timeout_ms) {
        Ok(permit) => permit,
        Err(_) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, "1")],
                axum::Json(json!({"code":"facts_concurrency_limit","execution_complete":false})),
            )
                .into_response()
        }
    };
    // The job owns the permit and every lease through full response serialization.
    let epoch = state.fact_cursor_epoch.clone();
    #[cfg(test)]
    let before_execute = state.facts_before_execute.clone();
    let result = query_job::run_classified(
        permit,
        move |permit| {
            #[cfg(test)]
            if let Some(hook) = before_execute {
                hook();
            }
            let control = Control::new(permit);
            let result = execute(&request, &leases, &control, &epoch);
            match control.error.into_inner() {
                Some(error) => Err(Error::Execution(error)),
                None => result,
            }
        },
        Error::outcome,
    )
    .await;
    match result {
        Ok(bytes) => ([(header::CONTENT_TYPE, "application/json")], bytes).into_response(),
        Err(JobError::Query(error)) => error.response(),
        Err(JobError::Failed) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({"code":"facts_execution_failed","execution_complete":false})),
        )
            .into_response(),
    }
}

struct Control<'a> {
    permit: &'a QueryPermit,
    work: Cell<u64>,
    bytes: Cell<u64>,
    error: RefCell<Option<CypherError>>,
}
impl<'a> Control<'a> {
    fn new(permit: &'a QueryPermit) -> Self {
        Self {
            permit,
            work: Cell::new(0),
            bytes: Cell::new(0),
            error: RefCell::new(None),
        }
    }
}
impl FactControl for Control<'_> {
    fn checkpoint(&self, work: u64, bytes: u64) -> Result<(), FactError> {
        if self.error.borrow().is_some() {
            return Err(FactError::Interrupted);
        }
        let check = self.permit.cancel.check().and_then(|()| {
            let work = self.work.get().checked_add(work).filter(|n| *n <= MAX_WORK);
            let bytes = self
                .bytes
                .get()
                .checked_add(bytes)
                .filter(|n| *n <= MAX_READ_BYTES);
            match (work, bytes) {
                (Some(work), Some(bytes)) => {
                    self.work.set(work);
                    self.bytes.set(bytes);
                    Ok(())
                }
                _ => Err(CypherError::BudgetExceeded(MAX_WORK)),
            }
        });
        check.map_err(|error| {
            *self.error.borrow_mut() = Some(error);
            FactError::Interrupted
        })
    }
}

struct Output(Vec<u8>);
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_RESPONSE_BYTES.saturating_sub(self.0.len()) {
            return Err(std::io::Error::other("fact response limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Output {
    fn json(&mut self, value: &impl Serialize) -> Result<(), Error> {
        serde_json::to_writer(self, value).map_err(|_| Error::OutputLimit)
    }
    fn raw(&mut self, value: &[u8]) -> Result<(), Error> {
        self.write_all(value).map_err(|_| Error::OutputLimit)
    }
}

fn execute(
    request: &Request,
    leases: &[GraphLease],
    control: &dyn FactControl,
    epoch: &str,
) -> Result<Vec<u8>, Error> {
    let bytes = execute_inner(request, leases, control, epoch)?;
    // Every operation, including delegated projection and qualification queries,
    // must observe cancellation after constructing its complete atomic response.
    control.checkpoint(0, 0)?;
    Ok(bytes)
}

fn execute_inner(
    request: &Request,
    leases: &[GraphLease],
    control: &dyn FactControl,
    epoch: &str,
) -> Result<Vec<u8>, Error> {
    let root_count = request.graphs.len();
    let mut stores: Vec<Option<Inventory>> = Vec::with_capacity(leases.len());
    for lease in leases {
        control.checkpoint(1, 0)?;
        stores.push(if request.legacy {
            Some(Inventory::Legacy(Box::new(
                LegacyFactStore::open_controlled(lease.source(), control)?,
            )))
        } else {
            FactStore::open_controlled(lease.source(), control)?
                .map(|store| Inventory::Stored(Box::new(store)))
        });
    }
    let mut output = Output(Vec::new());
    match &request.operation {
        Operation::Evidence { .. }
        | Operation::Coverage { .. }
        | Operation::Qualification { .. } => {
            return qualification::execute(request, leases, &stores, control);
        }
        Operation::Project {
            projection,
            limit,
            after,
        } => {
            return projection::execute(
                request,
                leases,
                &stores,
                projection,
                *limit,
                after.as_deref(),
                control,
                epoch,
            );
        }
        Operation::Projections => {
            output.raw(b"{\"sources\":[")?;
            for (index, (lease, store)) in leases.iter().zip(&stores).take(root_count).enumerate() {
                control.checkpoint(1, 0)?;
                let store = store
                    .as_ref()
                    .ok_or_else(|| Error::UnknownInventory(lease.id.clone()))?;
                let registry =
                    Registry::new(store.spec().families.iter().map(|f| f.definition.clone()))?;
                if index > 0 {
                    output.raw(b",")?;
                }
                output.raw(b"{\"graph\":")?;
                output.json(&lease.id)?;
                output.raw(b",\"generation\":")?;
                output.json(&lease.generation.to_string())?;
                output.raw(b",\"snapshot\":")?;
                output.json(&store.snapshot())?;
                output.raw(b",\"projections\":[")?;
                for (position, declaration) in store.spec().projections.iter().enumerate() {
                    control.checkpoint(1, 0)?;
                    let statement = store
                        .spec()
                        .projection_applicability
                        .iter()
                        .find(|s| s.projection == declaration.id);
                    let capability = graphite_schema::projection::discover_scoped(
                        declaration,
                        &registry,
                        &store.spec().scope,
                        statement,
                    )?;
                    if position > 0 {
                        output.raw(b",")?;
                    }
                    #[derive(Serialize)]
                    struct Entry<'a> {
                        declaration: &'a graphite_schema::projection::PublishedProjection,
                        capability: graphite_schema::projection::ProjectionCapability,
                    }
                    output.json(&Entry {
                        declaration,
                        capability,
                    })?;
                }
                output.raw(b"]}")?;
            }
            output.raw(b"],\"payloads_validated\":false,\"execution_complete\":true}")?;
        }
        Operation::SystemResolve { view } | Operation::SystemImpact { view, .. } => {
            use graphite_schema::system::{exact_route_resolver, SystemResolver};
            use graphite_storage::system_profile::{decode_system_view, VerifiedSystemView};
            if request.legacy {
                return Err(FactError::Unsupported(
                    "system rules require an explicit static-route profile".into(),
                )
                .into());
            }
            let concrete = stores
                .iter()
                .zip(leases)
                .map(|(store, lease)| {
                    store
                        .as_ref()
                        .and_then(Inventory::stored)
                        .ok_or_else(|| Error::UnknownInventory(lease.id.clone()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if !concrete
                .iter()
                .take(root_count)
                .any(|store| store.spec().scope == view.scope)
            {
                return Err(
                    FactError::Invalid("system view must belong to a source graph".into()).into(),
                );
            }
            let verified = decode_system_view(&concrete, view, control)?;
            let rule_control = || {
                control
                    .checkpoint(1, 0)
                    .map_err(|_| graphite_schema::SchemaError::Limit("system request interrupted"))
            };
            #[derive(Serialize)]
            #[serde(tag = "kind", content = "value", rename_all = "snake_case")]
            enum ResultValue {
                SystemResolve(Vec<graphite_schema::system::Resolution>),
                SystemImpact(Box<graphite_schema::system::Impact>),
            }
            let resolver = exact_route_resolver();
            let result = match &request.operation {
                Operation::SystemImpact {
                    service, handler, ..
                } => {
                    if handler.definition
                        != graphite_schema::system::profile::definition_id("Handler")
                    {
                        return Err(FactError::Invalid(
                            "system impact target must use the static-route Handler definition"
                                .into(),
                        )
                        .into());
                    }
                    ResultValue::SystemImpact(Box::new(resolver.impact(
                        verified.view(),
                        verified.references(),
                        service,
                        handler,
                        &rule_control,
                    )?))
                }
                _ => ResultValue::SystemResolve(resolver.resolve(
                    verified.view(),
                    verified.references(),
                    &rule_control,
                )?),
            };
            // Serialize directly into the bounded response; do not duplicate the
            // decoded inventories in an unbounded intermediate JSON value.
            output.raw(b"{\"result\":")?;
            output.json(&result)?;
            output.raw(b",\"view\":")?;
            output.json(&verified.view().identity)?;
            output.raw(b",\"environment\":")?;
            output.json(&verified.view().environment)?;
            output.raw(b",\"coverage_bases\":")?;
            output.json(&verified.coverage_bases())?;
            output.raw(b",\"contributions\":")?;
            output.json(&verified.contributions())?;
            output.raw(b",\"memberships\":")?;
            output.json(&verified.memberships())?;
            output.raw(b",\"attributions\":")?;
            output.json(&verified.attributions())?;
            output.raw(b",\"route_domains\":")?;
            output.json(&verified.route_domains())?;
            output.raw(b",\"snapshots\":[")?;
            for (index, (store, lease)) in concrete.iter().zip(leases).enumerate() {
                control.checkpoint(1, 0)?;
                if index > 0 {
                    output.raw(b",")?;
                }
                output.json(&json!({"graph":lease.id,"generation":lease.generation.to_string(),"snapshot":store.snapshot()}))?;
            }
            output.raw(b"],\"execution_complete\":true}")?;
        }
        Operation::Inventory => {
            output.raw(b"{\"inventories\":[")?;
            for (i, (lease, store)) in leases.iter().zip(&stores).take(root_count).enumerate() {
                control.checkpoint(1, 0)?;
                if i > 0 {
                    output.raw(b",")?;
                }
                #[derive(Serialize)]
                struct Entry<'a> {
                    graph: &'a str,
                    generation: u64,
                    inventory: Option<&'a graphite_storage::facts::DatasetSpec>,
                    snapshot: Option<graphite_storage::facts::SnapshotDependency>,
                }
                output.json(&Entry {
                    graph: &lease.id,
                    generation: lease.generation,
                    inventory: store.as_ref().map(|store| store.spec()),
                    snapshot: store.as_ref().and_then(|store| store.snapshot()),
                })?;
            }
            output.raw(b"]")?;
            if request.legacy {
                output.raw(b",\"coverage_rules\":[")?;
                output.json(&graphite_storage::facts::method_body_rule())?;
                output.raw(b"]")?;
            }
            output.raw(b",\"payloads_validated\":false,\"execution_complete\":true}")?;
        }
        Operation::Select {
            selection,
            limit,
            after,
            follow,
        } => {
            let concrete: Vec<_> = stores
                .iter()
                .filter_map(|store| store.as_ref().and_then(Inventory::stored))
                .collect();
            let federation = if request.legacy {
                None
            } else {
                Some(federate(&concrete, control)?)
            };
            let mut scopes = BTreeSet::new();
            let mut all_scopes = BTreeSet::new();
            let stores = stores
                .iter()
                .zip(leases)
                .enumerate()
                .map(|(index, (store, lease))| {
                    let store = store
                        .as_ref()
                        .ok_or_else(|| Error::UnknownInventory(lease.id.clone()))?;
                    if !all_scopes.insert(store.spec().scope.clone()) {
                        return Err(Error::Facts(FactError::Invalid(
                            "repeated snapshot scope".into(),
                        )));
                    }
                    if index < root_count {
                        scopes.insert(store.spec().scope.clone());
                    }
                    if index < root_count
                        && store.registry().definition(&selection.definition).is_none()
                    {
                        return Err(Error::UnknownInventory(store.spec().scope.clone()));
                    }
                    Ok(ScopedInventory {
                        inventory: &**store,
                        federation: federation
                            .as_ref()
                            .map(|value| value as &dyn FactFederation),
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?;
            let registries = stores
                .iter()
                .take(root_count)
                .map(|store| {
                    Registry::new(store.spec().families.iter().map(|f| f.definition.clone()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let composed = Registry::compose_controlled(
                &registries.iter().collect::<Vec<_>>(),
                std::slice::from_ref(&selection.definition),
                || control.checkpoint(1, 0),
            )?;
            let compiled = compile_selection(&composed, selection.clone())?;
            let mut related = crate::facts_follow::Follow::new(&composed, selection, follow)?;
            let snapshots: Vec<_> = leases
                .iter()
                .zip(&stores)
                .map(|(lease, store)| Snapshot {
                    graph: lease.id.clone(),
                    generation: lease.generation.to_string(),
                    scope: store.spec().scope.clone(),
                    base_binding: store.spec().base_binding.clone(),
                })
                .collect();
            let identity = serde_json::to_vec(&(
                "graphite.fact-selection.v1",
                epoch,
                request.legacy,
                &request.graphs,
                &request.dependencies,
                selection,
                follow,
            ))
            .map_err(|error| Error::Facts(error.into()))?;
            let query: String = Sha256::digest(identity)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let offset = if let Some(cursor) = after {
                if cursor.version != 1 || cursor.query != query || cursor.snapshots != snapshots {
                    return Err(Error::StaleCursor);
                }
                let offset = cursor
                    .matched_offset
                    .parse::<u64>()
                    .map_err(|_| Error::StaleCursor)?;
                if offset.to_string() != cursor.matched_offset {
                    return Err(Error::StaleCursor);
                }
                offset
            } else {
                0
            };

            let limit = limit.unwrap_or(1000).min(5000);
            let (mut scanned, mut matched, mut emitted) = (0_u64, 0_u64, 0_u64);
            output.raw(b"{\"records\":[")?;
            let mut output_failed = false;
            for (lease, store) in leases.iter().zip(&stores).take(root_count) {
                let result = store.scan_controlled(&selection.definition, control, &mut |record| {
                    control.checkpoint(1, 0)?;
                    if let Some(record) = compiled.select(record)? {
                        matched = matched
                            .checked_add(1)
                            .ok_or_else(|| FactError::Invalid("matched count overflow".into()))?;
                        if matched > offset && emitted < limit {
                            related.collect(&record, control)?;
                            #[derive(Serialize)]
                            struct Row<'a> {
                                graph: &'a str,
                                generation: u64,
                                base_binding: &'a str,
                                record: &'a graphite_schema::FactRecord,
                            }
                            let row = Row {
                                graph: &lease.id,
                                generation: lease.generation,
                                base_binding: &store.spec().base_binding,
                                record: &record,
                            };
                            let result = (|| {
                                if emitted > 0 {
                                    output.raw(b",")?;
                                }
                                output.json(&row)
                            })();
                            if result.is_err() {
                                output_failed = true;
                                return Err(FactError::Interrupted);
                            }
                            emitted += 1;
                        }
                    }
                    Ok(())
                });
                if output_failed {
                    return Err(Error::OutputLimit);
                }
                scanned = scanned.checked_add(result?).ok_or_else(|| {
                    Error::Facts(FactError::Invalid("scan count overflow".into()))
                })?;
            }
            if offset > matched {
                return Err(Error::StaleCursor);
            }
            let next_offset = offset.checked_add(emitted).ok_or(Error::StaleCursor)?;
            let has_more = matched > next_offset;
            let next = has_more.then(|| Cursor {
                version: 1,
                query,
                snapshots,
                matched_offset: next_offset.to_string(),
            });
            output.raw(b"],\"related_records\":[")?;
            let mut related_count = 0u64;
            let mut related_families = BTreeSet::new();
            let store_refs: Vec<&dyn FactInventory> = stores
                .iter()
                .map(|store| store as &dyn FactInventory)
                .collect();
            let result = related.resolve(&store_refs, control, &mut |index, record| {
                #[derive(Serialize)]
                struct Related<'a> {
                    graph: &'a str,
                    generation: u64,
                    base_binding: &'a str,
                    record: &'a graphite_schema::FactRecord,
                }
                let row = Related {
                    graph: &leases[index].id,
                    generation: leases[index].generation,
                    base_binding: &stores[index].spec().base_binding,
                    record,
                };
                let result = (|| {
                    if related_count > 0 {
                        output.raw(b",")?;
                    }
                    output.json(&row)
                })();
                if result.is_err() {
                    output_failed = true;
                    return Err(FactError::Interrupted);
                }
                related_families.insert((
                    record.reference.scope.clone(),
                    record.reference.definition.clone(),
                ));
                related_count += 1;
                Ok(())
            });
            if output_failed {
                return Err(Error::OutputLimit);
            }
            result?;
            output.raw(b"],\"related_nodes\":[")?;
            let related_nodes = emit_node_targets(&related, &stores, leases, control, &mut output)?;
            output.raw(b"],\"coverage\":[")?;
            for (i, claim) in stores
                .iter()
                .take(root_count)
                .flat_map(|s| &s.spec().coverage)
                .filter(|c| c.definition == selection.definition)
                .enumerate()
            {
                control.checkpoint(1, 0)?;
                if i > 0 {
                    output.raw(b",")?;
                }
                output.json(claim)?;
            }
            output.raw(b"],\"related_coverage\":[")?;
            for (i, claim) in stores
                .iter()
                .flat_map(|store| &store.spec().coverage)
                .filter(|claim| {
                    related_families.contains(&(claim.scope.clone(), claim.definition.clone()))
                })
                .enumerate()
            {
                control.checkpoint(1, 0)?;
                if i > 0 {
                    output.raw(b",")?;
                }
                output.json(claim)?;
            }
            output.raw(b"],\"summary\":")?;
            output.json(&json!({"records_scanned":scanned,"records_matched":matched,"records_emitted":emitted,"truncated":has_more,"limit":limit,"scopes":scopes,"matched_offset":offset.to_string(),"related_records":related_count,"related_nodes":related_nodes}))?;
            output.raw(b",\"next\":")?;
            output.json(&next)?;
            output.raw(b",\"execution_complete\":true}")?;
        }
    }
    Ok(output.0)
}

fn emit_node_targets(
    follow: &crate::facts_follow::Follow,
    stores: &[ScopedInventory<'_>],
    leases: &[GraphLease],
    control: &dyn FactControl,
    output: &mut Output,
) -> Result<u64, Error> {
    use graphite_storage::facts::{node_projection, NodeProjection};
    let mut groups = std::collections::BTreeMap::<&str, Vec<_>>::new();
    for reference in follow.nodes() {
        control.checkpoint(1, 0)?;
        groups.entry(&reference.scope).or_default().push(reference);
    }
    let mut count = 0;
    for (base, references) in groups {
        let owners: Vec<_> = stores
            .iter()
            .enumerate()
            .filter(|(_, store)| store.spec().base_binding == base)
            .map(|(index, _)| index)
            .collect();
        let first = *owners
            .first()
            .ok_or_else(|| FactError::Integrity("follow node domain is unavailable".into()))?;
        let projection = node_projection(leases[first].source(), base, control)?;
        for reference in references {
            control.checkpoint(1, 0)?;
            let record = projection.lookup(reference, control)?;
            if count > 0 {
                output.raw(b",")?;
            }
            output.raw(b"{\"reference\":")?;
            output.json(reference)?;
            output.raw(b",\"record\":")?;
            output.json(&record)?;
            output.raw(b",\"sources\":[")?;
            for (position, index) in owners.iter().enumerate() {
                control.checkpoint(1, 0)?;
                if position > 0 {
                    output.raw(b",")?;
                }
                output.json(&json!({"graph":leases[*index].id,"generation":leases[*index].generation.to_string(),"base_binding":base}))?;
            }
            output.raw(b"]}")?;
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        guard::CypherGuard,
        registry::{GraphRegistry, LoadMode},
        routes::router,
    };
    use axum::{
        body::{to_bytes, Body},
        http::Request as HttpRequest,
    };
    use graphite_storage::{
        facts::{DatasetSpec, FactWriter},
        GraphSource,
    };
    use serde_json::Value;
    use tower::ServiceExt;

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("graphite-facts-api-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn graph(&self, name: &str, scope: Option<&str>) -> std::path::PathBuf {
            let path = self.0.join(name);
            graphite_storage::interchange::import_json(&br#"{"version":1,"methods":[],"nodes":[{"id":0,"kind":"StringConstant","value":"legacy"}],"edges":[]}"#[..], &path).unwrap();
            if let Some(scope) = scope {
                let binding = FactStore::base_binding(&GraphSource::open(&path).unwrap()).unwrap();
                let spec: DatasetSpec = serde_json::from_value(json!({
                    "scope":scope,"base_binding":binding,"runs":[],"coverage":[],
                    "families":[{"count":1,"definition":{
                        "id":definition(),"meaning":"An independent test declaration",
                        "roles":{"name":{"value_type":{"kind":"string"},"required":true}},
                        "identity":[],"dependencies":[]
                    }}]
                }))
                .unwrap();
                let record = serde_json::from_value(json!({"reference":{"scope":scope,"definition":definition(),"id":"same-local-id"},"roles":{"name":{"kind":"string","value":name}}})).unwrap();
                FactWriter::write(&path, spec, [Ok(record)]).unwrap();
            }
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn definition() -> Value {
        json!({"namespace":"third.party","name":"declaration","version":"1"})
    }
    fn state(fixture: &Fixture) -> Arc<AppState> {
        Arc::new(AppState::new(
            Arc::new(GraphRegistry::new(fixture.0.clone(), LoadMode::Mapped)),
            Arc::new(CypherGuard::new(1, 60_000)),
            "test".into(),
            false,
        ))
    }
    async fn request(state: Arc<AppState>, body: Value) -> (StatusCode, Value) {
        let response = post(state, "/api/facts", body).await;
        response_json(response).await
    }

    async fn post(state: Arc<AppState>, path: &str, body: Value) -> Response {
        router(state)
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn response_json(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MAX_RESPONSE_BYTES + 1)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }
    fn select(graphs: &[&str], limit: u64) -> Value {
        json!({"graphs":graphs,"operation":{"kind":"select","selection":{"definition":definition()},"limit":limit}})
    }

    #[tokio::test]
    async fn actual_cross_graph_selection_preserves_scopes_and_reports_filtered_counts() {
        let fixture = Fixture::new();
        let state = state(&fixture);
        for (name, scope) in [("one", "snapshot-one"), ("two", "snapshot-two")] {
            state
                .registry
                .load(name, &fixture.graph(name, Some(scope)), None)
                .unwrap();
        }
        let (status, body) = request(state.clone(), select(&["one", "two"], 1)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["records"][0]["record"]["reference"]["scope"],
            "snapshot-one"
        );
        assert_eq!(
            body["records"][0]["record"]["roles"]["name"]["value"],
            "one"
        );
        assert_eq!(body["summary"]["records_scanned"], 2);
        assert_eq!(body["summary"]["records_matched"], 2);
        assert_eq!(body["summary"]["records_emitted"], 1);
        assert_eq!(body["summary"]["truncated"], true);
        assert_eq!(body["execution_complete"], true);
        assert_eq!(body["coverage"], json!([]));
        let mut filtered = select(&["one", "two"], 10);
        filtered["operation"]["selection"]["predicates"] =
            json!([{"op":"equals","role":"name","value":{"kind":"string","value":"two"}}]);
        let (status, body) = request(state, filtered).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["summary"]["records_matched"], 1);
        assert_eq!(body["summary"]["truncated"], false);
        assert_eq!(body["records"][0]["graph"], "two");
        assert_eq!(
            body["records"][0]["record"]["reference"]["scope"],
            "snapshot-two"
        );
    }

    #[tokio::test]
    async fn pages_resume_matching_rows_and_reject_changed_query_or_generation() {
        let fixture = Fixture::new();
        let app = state(&fixture);
        for name in ["one", "two", "three"] {
            app.registry
                .load(name, &fixture.graph(name, Some(name)), None)
                .unwrap();
        }
        let initial = select(&["one", "two", "three"], 1);
        let (status, first) = request(app.clone(), initial.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["records"][0]["graph"], "one");
        assert_eq!(first["next"]["matched_offset"], "1");
        let mut continuation = initial.clone();
        continuation["operation"]["after"] = first["next"].clone();
        continuation["operation"]["limit"] = json!(2);
        let (status, last) = request(app.clone(), continuation.clone()).await;
        assert_eq!(status, StatusCode::OK, "{last}");
        assert_eq!(last["records"][0]["graph"], "two");
        assert_eq!(last["records"][1]["graph"], "three");
        assert_eq!(last["records"].as_array().unwrap().len(), 2);
        assert_eq!(last["summary"]["records_matched"], 3);
        assert_eq!(last["summary"]["truncated"], false);
        assert_eq!(last["next"], serde_json::Value::Null);
        let mut changed = continuation.clone();
        changed["operation"]["selection"]["predicates"] =
            json!([{"op":"equals","role":"name","value":{"kind":"string","value":"two"}}]);
        let (status, error) = request(app.clone(), changed).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["code"], "facts_cursor_mismatch");
        let mut changed = continuation.clone();
        changed["graphs"] = json!(["two", "one", "three"]);
        assert_eq!(request(app.clone(), changed).await.0, StatusCode::CONFLICT);
        let restarted = state(&fixture);
        for name in ["one", "two", "three"] {
            restarted
                .registry
                .load(name, &fixture.0.join(name), None)
                .unwrap();
        }
        assert_eq!(
            request(restarted, continuation.clone()).await.0,
            StatusCode::CONFLICT
        );
        app.registry
            .load("two", &fixture.0.join("two"), None)
            .unwrap();
        let (status, error) = request(app, continuation).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["execution_complete"], false);
        assert!(error.get("records").is_none());
    }

    #[tokio::test]
    async fn zero_limit_and_filtered_pages_count_matches_without_claiming_coverage() {
        let fixture = Fixture::new();
        let app = state(&fixture);
        for name in ["one", "two"] {
            app.registry
                .load(name, &fixture.graph(name, Some(name)), None)
                .unwrap();
        }
        let mut selected = select(&["one", "two"], 0);
        selected["operation"]["selection"]["predicates"] =
            json!([{"op":"equals","role":"name","value":{"kind":"string","value":"two"}}]);
        let (status, zero) = request(app.clone(), selected.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(zero["summary"]["records_matched"], 1);
        assert_eq!(zero["next"]["matched_offset"], "0");
        selected["operation"]["after"] = zero["next"].clone();
        selected["operation"]["limit"] = json!(1);
        let (status, page) = request(app.clone(), selected.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["records"][0]["graph"], "two");
        assert_eq!(page["next"], serde_json::Value::Null);
        assert_eq!(page["coverage"], json!([]));
        selected["operation"]["after"]["matched_offset"] = json!("2");
        assert_eq!(
            request(app.clone(), selected.clone()).await.0,
            StatusCode::CONFLICT
        );
        selected["operation"]["after"]["matched_offset"] = json!("01");
        assert_eq!(request(app, selected).await.0, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn follow_joins_exact_scoped_references_and_preserves_parent_multiplicity() {
        let fixture = Fixture::new();
        let app = state(&fixture);
        let link = json!({"namespace":"third.party","name":"link","version":"1"});
        for name in ["one", "two"] {
            let path = fixture.graph(name, None);
            let binding = FactStore::base_binding(&GraphSource::open(&path).unwrap()).unwrap();
            let reference = json!({"scope":name,"definition":definition(),"id":"same-target-id"});
            let spec: DatasetSpec = serde_json::from_value(json!({"scope":name,"base_binding":binding,"runs":[],"coverage":[],"families":[
                {"count":1,"definition":{"id":definition(),"meaning":"target","roles":{"name":{"required":true,"value_type":{"kind":"string"}}},"identity":[],"dependencies":[]}},
                {"count":1,"definition":{"id":link,"meaning":"ordered links","roles":{
                    "targets":{"required":true,"value_type":{"kind":"list","element":{"kind":"record_ref","definition":definition()},"ordered":true,"allow_duplicates":true}},
                    "unknown":{"required":false,"value_type":{"kind":"record_ref","definition":definition()}},
                    "none":{"required":true,"value_type":{"kind":"nullable","inner":{"kind":"record_ref","definition":definition()}}}
                },"identity":[],"dependencies":[definition()]}}
            ]})).unwrap();
            let rows = [
                json!({"reference":reference,"roles":{"name":{"kind":"string","value":name}}}),
                json!({"reference":{"scope":name,"definition":link,"id":"same-link-id"},"roles":{
                    "targets":{"kind":"list","value":[{"kind":"record_ref","value":reference},{"kind":"record_ref","value":reference}]},
                    "none":{"kind":"null"}
                }}),
            ];
            FactWriter::write(
                &path,
                spec,
                rows.into_iter()
                    .map(|row| Ok(serde_json::from_value(row).unwrap())),
            )
            .unwrap();
            app.registry.load(name, &path, None).unwrap();
        }
        let mut query = select(&["one", "two"], 10);
        query["operation"]["selection"]["definition"] = link;
        query["operation"]["follow"] = json!(["targets", "unknown", "none"]);
        let (status, body) = request(app.clone(), query.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["records"].as_array().unwrap().len(), 2);
        assert_eq!(body["related_records"].as_array().unwrap().len(), 2);
        for (i, name) in ["one", "two"].iter().enumerate() {
            let row = &body["records"][i]["record"];
            assert_eq!(row["reference"]["scope"], *name);
            assert_eq!(
                row["roles"]["targets"]["value"].as_array().unwrap().len(),
                2
            );
            assert!(row["roles"].get("unknown").is_none());
            assert_eq!(row["roles"]["none"], json!({"kind":"null"}));
            let target = &body["related_records"][i];
            assert_eq!(target["graph"], *name);
            assert_eq!(target["record"]["reference"]["scope"], *name);
            assert_eq!(target["record"]["roles"]["name"]["value"], *name);
        }
        query["operation"]["limit"] = json!(1);
        let (_, page) = request(app.clone(), query.clone()).await;
        assert_eq!(page["related_records"].as_array().unwrap().len(), 1);
        query["operation"]["after"] = page["next"].clone();
        query["operation"]["follow"] = json!([]);
        assert_eq!(
            request(app.clone(), query.clone()).await.0,
            StatusCode::CONFLICT
        );
        query["operation"].as_object_mut().unwrap().remove("after");
        query["operation"]["follow"] = json!(["not_declared"]);
        let (status, error) = request(app, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error.get("records").is_none());
    }

    #[tokio::test]
    async fn external_dependencies_validate_follow_and_bind_continuations_without_extra_rows() {
        let fixture = Fixture::new();
        let app = state(&fixture);
        let source_path = fixture.graph("evidence", Some("evidence-snapshot"));
        let source = FactStore::open(&GraphSource::capture(&source_path).unwrap())
            .unwrap()
            .unwrap();
        let derived_path = fixture.graph("derived", None);
        let claim = json!({"namespace":"third.party","name":"Claim","version":"1"});
        let spec: DatasetSpec = serde_json::from_value(json!({
            "scope":"derived-snapshot", "base_binding":FactStore::base_binding(&GraphSource::capture(&derived_path).unwrap()).unwrap(),
            "dependencies":[source.snapshot()],"runs":[],"coverage":[],"families":[
                {"definition":source.spec().families[0].definition,"count":0},
                {"definition":{"id":claim,"meaning":"claim backed by external evidence","roles":{"premise":{"required":true,"value_type":{"kind":"record_ref","definition":definition()}}},"identity":[],"dependencies":[definition()]},"count":2}
            ]
        })).unwrap();
        let rows = ["claim-1", "claim-2"].into_iter().map(|id| Ok(serde_json::from_value(json!({
            "reference":{"scope":"derived-snapshot","definition":claim,"id":id},
            "roles":{"premise":{"kind":"record_ref","value":{"scope":"evidence-snapshot","definition":definition(),"id":"same-local-id"}}}
        })).unwrap()));
        FactWriter::write_with_dependencies(&derived_path, spec, rows, &[&source]).unwrap();
        app.registry.load("derived", &derived_path, None).unwrap();
        app.registry.load("evidence", &source_path, None).unwrap();
        let mut selected = select(&["derived"], 1);
        selected["operation"]["selection"]["definition"] = claim;
        selected["operation"]["follow"] = json!(["premise"]);
        let (status, missing) = request(app.clone(), selected.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(missing["execution_complete"], false);
        selected["dependencies"] = json!(["evidence"]);
        let (status, first) = request(app.clone(), selected.clone()).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["summary"]["records_scanned"], 2);
        assert_eq!(first["summary"]["records_emitted"], 1);
        assert_eq!(first["summary"]["scopes"], json!(["derived-snapshot"]));
        assert_eq!(first["records"][0]["graph"], "derived");
        assert_eq!(first["related_records"][0]["graph"], "evidence");
        assert_eq!(
            first["related_records"][0]["record"]["roles"]["name"]["value"],
            "evidence"
        );
        let server = crate::mcp::McpServer::new(router(app.clone()));
        let response = server.handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"facts","arguments":selected}})).await.unwrap();
        assert_ne!(response["result"]["isError"], true, "{response}");
        let via_mcp: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(via_mcp, first);
        let mut continuation = selected.clone();
        continuation["operation"]["after"] = first["next"].clone();
        let (status, second) = request(app.clone(), continuation.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(second["records"][0]["record"]["reference"]["id"], "claim-2");
        assert_eq!(second["next"], Value::Null);
        // Identical bytes reloaded as a new dependency generation still invalidate cursors.
        app.registry.load("evidence", &source_path, None).unwrap();
        assert_eq!(
            request(app.clone(), continuation).await.0,
            StatusCode::CONFLICT
        );
        let replacement = fixture.graph("changed-evidence", Some("evidence-snapshot"));
        app.registry.load("evidence", &replacement, None).unwrap();
        let (status, changed) = request(app, selected).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(changed["code"], "facts_integrity_failed");
        assert!(changed.get("records").is_none());
    }

    #[tokio::test]
    async fn unknown_inventory_timeout_and_corruption_never_return_partial_success() {
        let fixture = Fixture::new();
        let state = state(&fixture);
        state
            .registry
            .load("old", &fixture.graph("old", None), None)
            .unwrap();
        let (status, body) = request(
            state.clone(),
            json!({"graphs":["old"],"operation":{"kind":"inventory"}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["inventories"][0]["inventory"], Value::Null);
        assert_eq!(body["payloads_validated"], false);
        let (status, body) = request(state.clone(), select(&["old"], 1)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "facts_inventory_unknown");
        let path = fixture.graph("one", Some("snapshot-one"));
        state.registry.load("one", &path, None).unwrap();
        let mut timed = select(&["one"], 1);
        timed["timeout_ms"] = json!(0);
        let (status, body) = request(state.clone(), timed).await;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(body["code"], "facts_timeout");
        std::fs::write(path.join("graph.facts.00000000"), b"broken").unwrap();
        let (status, body) = request(state, select(&["one"], 0)).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert_eq!(body["execution_complete"], false);
        assert!(body.get("records").is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn facts_lane_keeps_cypher_available_until_cancelled_worker_exits() {
        use std::sync::{atomic::Ordering, mpsc, Mutex};
        use std::time::Duration;
        const BOUND: Duration = Duration::from_secs(10);
        let fixture = Fixture::new();
        let guard = Arc::new(CypherGuard::new(2, 60_000));
        let mut state = AppState::new(
            Arc::new(GraphRegistry::new(fixture.0.clone(), LoadMode::Mapped)),
            guard.clone(),
            "test".into(),
            true,
        );
        state
            .registry
            .load("one", &fixture.graph("one", Some("s1")), None)
            .unwrap();
        let (entered, entry) = tokio::sync::oneshot::channel();
        let (release, wait) = mpsc::channel();
        let gate = Mutex::new(Some((entered, wait)));
        state.facts_before_execute = Some(Arc::new(move || {
            let first = gate.lock().unwrap().take();
            if let Some((entered, wait)) = first {
                entered.send(()).unwrap();
                // Dropping the sender on a test failure also releases the worker.
                let _ = wait.recv_timeout(BOUND);
            }
        }));
        let state = Arc::new(state);
        let selection = select(&["one"], 1);
        let worker = tokio::spawn(request(state.clone(), selection.clone()));
        tokio::time::timeout(BOUND, entry).await.unwrap().unwrap();

        async fn assert_facts_busy(state: Arc<AppState>, selection: Value) {
            let response = post(state, "/api/facts", selection).await;
            assert_eq!(response.headers()[header::RETRY_AFTER], "1");
            assert_eq!(
                response_json(response).await,
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({"code":"facts_concurrency_limit","execution_complete":false})
                )
            );
        }
        assert_facts_busy(state.clone(), selection.clone()).await;
        let (status, result) = response_json(
            post(
                state.clone(),
                "/api/cypher",
                json!({"query":"RETURN 1 AS ok"}),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["columns"], json!(["ok"]));
        assert_eq!(
            result["rows"],
            json!([{"ok":1,"$metadata":{"graphIds":[]}}])
        );
        assert_eq!(result["rowCount"], 1);
        assert_eq!(guard.metrics.rejected.load(Ordering::Relaxed), 0);
        assert_eq!(guard.facts_metrics.active.load(Ordering::Relaxed), 1);
        assert_eq!(guard.facts_metrics.rejected.load(Ordering::Relaxed), 1);

        // Together the active facts worker and one Cypher permit fill the global limit.
        let other = guard.try_acquire(None).ok().unwrap();
        let response = post(
            state.clone(),
            "/api/cypher",
            json!({"query":"RETURN 1 AS ok"}),
        )
        .await;
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");
        let (status, error) = response_json(response).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error["code"], "cypher_concurrency_limit");
        drop(other);

        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
        assert_facts_busy(state.clone(), selection.clone()).await;
        release.send(()).unwrap();
        let recovered = tokio::time::timeout(BOUND, async {
            loop {
                let (status, body) = request(state.clone(), selection.clone()).await;
                if status == StatusCode::OK {
                    break body;
                }
                assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
                assert_eq!(body["code"], "facts_concurrency_limit");
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            recovered["records"][0]["record"]["roles"]["name"]["value"],
            "one"
        );
        let metrics = router(state)
            .oneshot(
                HttpRequest::builder()
                    .uri("/metrics")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(metrics.status(), StatusCode::OK);
        let metrics = String::from_utf8(
            to_bytes(metrics.into_body(), MAX_RESPONSE_BYTES)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        for sample in [
            "graphite_facts_queries_active 0",
            "graphite_facts_queries_completed_total{outcome=\"cancelled\"} 1",
            "graphite_facts_queries_completed_total{outcome=\"success\"} 1",
            "graphite_cypher_query_duration_seconds_count{outcome=\"success\"} 1",
            "graphite_cypher_queries_rejected_total 1.0",
        ] {
            assert!(metrics.lines().any(|line| line == sample), "{sample}");
        }
    }

    #[tokio::test]
    async fn leases_survive_registry_replacement_and_shared_capacity_is_enforced() {
        let fixture = Fixture::new();
        let state = state(&fixture);
        state
            .registry
            .load("service", &fixture.graph("old", Some("old-snapshot")), None)
            .unwrap();
        let leases = state
            .registry
            .acquire_ids(&["service".into()])
            .ok()
            .unwrap();
        state
            .registry
            .load("service", &fixture.graph("new", Some("new-snapshot")), None)
            .unwrap();
        let permit = state.guard.try_acquire(None).ok().unwrap();
        let control = Control::new(&permit);
        let selected: Request = serde_json::from_value(select(&["service"], 10)).unwrap();
        let bytes = execute(&selected, &leases, &control, &state.fact_cursor_epoch).unwrap();
        let old: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            old["records"][0]["record"]["reference"]["scope"],
            "old-snapshot"
        );
        assert_eq!(old["records"][0]["generation"], leases[0].generation);
        let (status, body) = request(state.clone(), select(&["service"], 10)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(body["code"], "facts_concurrency_limit");
        drop(permit);
        let (status, current) = request(state, select(&["service"], 10)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            current["records"][0]["record"]["reference"]["scope"],
            "new-snapshot"
        );
        assert_ne!(
            old["records"][0]["generation"],
            current["records"][0]["generation"]
        );
    }

    #[tokio::test]
    async fn mcp_uses_the_same_typed_operation_and_error_contract() {
        let fixture = Fixture::new();
        let state = state(&fixture);
        for name in ["one", "two"] {
            state
                .registry
                .load(name, &fixture.graph(name, Some(name)), None)
                .unwrap();
        }
        let server = crate::mcp::McpServer::new(router(state));
        let response = server
            .handle(
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                    "name":"facts","arguments":select(&["one","two"],10)
                }}),
            )
            .await
            .unwrap();
        assert_ne!(response["result"]["isError"], true, "{response}");
        assert!(!response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains('\n'));
        let body: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(body["summary"]["records_emitted"], 2);
        assert_eq!(body["records"][0]["record"]["reference"]["scope"], "one");
        assert_eq!(body["records"][1]["record"]["reference"]["scope"], "two");
        let failure = server
            .handle(
                &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                    "name":"facts","arguments":select(&["missing"],10)
                }}),
            )
            .await
            .unwrap();
        assert_eq!(failure["result"]["isError"], true);
        assert!(failure["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("facts_graph_not_loaded"));
    }

    #[test]
    fn cancellation_and_resource_limits_are_failure_outcomes() {
        let guard = CypherGuard::new(1, 60_000);
        let permit = guard.try_acquire(None).ok().unwrap();
        let control = Control::new(&permit);
        assert!(matches!(
            control.checkpoint(MAX_WORK + 1, 0),
            Err(FactError::Interrupted)
        ));
        assert!(matches!(
            *control.error.borrow(),
            Some(CypherError::BudgetExceeded(_))
        ));
        let control = Control::new(&permit);
        assert!(control.checkpoint(0, MAX_READ_BYTES + 1).is_err());
        assert_eq!(Error::OutputLimit.outcome(), Outcome::BudgetExceeded);
        for error in [
            Error::from(graphite_schema::SchemaError::Limit(
                "system resolution work",
            )),
            Error::from(FactError::Schema(graphite_schema::SchemaError::Limit(
                "definition composition",
            ))),
        ] {
            assert_eq!(error.outcome(), Outcome::BudgetExceeded);
            assert_eq!(error.response().status(), StatusCode::TOO_MANY_REQUESTS);
        }
        let control = Control::new(&permit);
        permit.cancel.cancel();
        assert!(control.checkpoint(0, 0).is_err());
        assert!(matches!(
            *control.error.borrow(),
            Some(CypherError::Cancelled)
        ));
        let mut output = Output(vec![0; MAX_RESPONSE_BYTES]);
        assert!(output.raw(b"x").is_err());
        assert_eq!(output.0.len(), MAX_RESPONSE_BYTES);
    }
}
