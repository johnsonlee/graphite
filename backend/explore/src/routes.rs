//! HTTP surface of the Explorer.
//!
//! Two shapes exist for most endpoints. Under `/api/graphs/{graphId}/…` a route serves
//! one graph and returns its payload directly. Under `/api/…` the same route serves
//! every loaded graph and wraps the per-graph payloads in a grouped envelope.

use crate::graph_updates::{GraphUpdate, ServedTopology};
use crate::guard::*;
use crate::helpers::*;
use crate::registry::*;
use axum::body::Body;
use axum::extract::{Path as AxPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use graphite_cypher::engine::{CancelToken, Executor, QueryResult, Source};
use graphite_cypher::materialize::materialize;
use graphite_cypher::{CypherDialect, CypherError};
use serde_json::{json, Map, Value as J};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

pub const DEFAULT_RESOURCE_LIMIT: i64 = 100;
pub const MAX_RESOURCE_LIMIT: i64 = 1000;
pub const DEFAULT_ENDPOINT_LIMIT: i64 = 200;
pub const MAX_ENDPOINT_LIMIT: i64 = 2000;
pub const MAX_RESOURCE_BYTES: usize = 1_048_576;
/// How long the server must have been idle before the C4 warm-up builds a graph.
pub const C4_WARM_QUIET: std::time::Duration = std::time::Duration::from_secs(2);
const C4_WARM_POLL: std::time::Duration = std::time::Duration::from_millis(200);

#[cfg(test)]
pub(crate) type CypherExecutionHook = Arc<dyn Fn(&mut Arc<CancelToken>, u64) + Send + Sync>;

pub struct AppState {
    // Test-only execution boundary: no hook or tuning surface exists in production.
    #[cfg(test)]
    pub(crate) cypher_before_execute: Option<CypherExecutionHook>,
    /// Test-only: runs before a hierarchy walk with its cancellation token, as the Cypher hook does.
    #[cfg(test)]
    pub(crate) hierarchy_before_walk: Option<CypherExecutionHook>,
    /// Test-only: the visit budget of one hierarchy request, [`MAX_HIERARCHY_VISITS`] by default.
    #[cfg(test)]
    pub(crate) hierarchy_visit_budget: usize,
    /// The wiring view's visit budget; a test lowers it.
    #[cfg(test)]
    pub(crate) wiring_visit_budget: usize,
    pub registry: Arc<GraphRegistry>,
    pub guard: Arc<CypherGuard>,
    pub version: String,
    pub metrics_enabled: bool,
    /// HTTP request histograms, filled by `metrics::record_http` when enabled.
    pub http_metrics: crate::metrics::HttpMetrics,
    /// MCP request and tool-call metrics, filled by `mcp::McpServer` when enabled.
    pub mcp_metrics: Arc<crate::metrics::McpMetrics>,
    pub started: Instant,
    /// Wall-clock start, for `process_start_time_seconds`. `Instant` is monotonic and
    /// carries no epoch, so the epoch reading is taken once here.
    pub start_time_epoch_seconds: f64,
    /// C4 inference per loaded graph, built once and shared by every level, format and
    /// caller (see `crate::c4::cache`). Filled ahead of the first request by `warm_c4`.
    c4: crate::c4::cache::C4Cache,
    /// Permits for C4 builds in flight, one per core: a fleet-wide request fans out
    /// over every graph, and unbounded builds would time-slice each other so that even
    /// one graph's request waits for the whole fleet. A permit is owned by the blocking
    /// job that builds, not by the request awaiting it, since the job outlives a
    /// request whose client gave up.
    c4_builds: Arc<tokio::sync::Semaphore>,
    /// When a request last arrived or finished, in milliseconds since `started`, and
    /// how many are in flight; kept by the router for every request, MCP over stdio
    /// included. The C4 warm-up only builds while nothing is in flight and the server
    /// has been idle for `C4_WARM_QUIET`, so it never takes cores from a query.
    last_request_millis: std::sync::atomic::AtomicU64,
    requests_in_flight: std::sync::atomic::AtomicUsize,
    /// A test-held clock for idleness, in milliseconds since `started`: while set, time
    /// moves only when a test advances it, so idleness assertions do not depend on how
    /// quickly a loaded runner schedules the test.
    #[cfg(test)]
    manual_clock_millis: parking_lot::Mutex<Option<u64>>,
    /// Graph ids waiting to be warmed, and whether the one worker that drains them
    /// is alive (see `warm_c4_graphs`).
    c4_warm: parking_lot::Mutex<C4WarmQueue>,
    /// Actual worker lifetimes for this state, isolated from other tests' servers.
    #[cfg(test)]
    c4_warm_workers: parking_lot::Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// How long the server must be idle before the worker builds; `C4_WARM_QUIET`
    /// unless a test shortens it.
    c4_warm_quiet: std::time::Duration,
    /// The topology rules from `--topology`, and the graph built from them, with the
    /// registry catalog it was built against so a later load or unload marks it stale
    /// until the rebuild that follows it lands.
    pub topology_queries: Vec<crate::topology::TopologyQuery>,
    pub(crate) topology: parking_lot::RwLock<Option<ServedTopology>>,
    pub(crate) graph_updates: Arc<tokio::sync::Semaphore>,
    pub(crate) topology_work_limit: u64,
    #[cfg(test)]
    pub(crate) graph_update_hook: Option<crate::graph_updates::UpdateHook>,
}

impl AppState {
    pub fn new(
        registry: Arc<GraphRegistry>,
        guard: Arc<CypherGuard>,
        version: String,
        metrics_enabled: bool,
    ) -> AppState {
        AppState {
            #[cfg(test)]
            cypher_before_execute: None,
            #[cfg(test)]
            hierarchy_before_walk: None,
            #[cfg(test)]
            hierarchy_visit_budget: MAX_HIERARCHY_VISITS,
            #[cfg(test)]
            wiring_visit_budget: MAX_WIRING_VISITS,
            registry,
            guard,
            version,
            metrics_enabled,
            http_metrics: crate::metrics::HttpMetrics::default(),
            mcp_metrics: Arc::new(crate::metrics::McpMetrics::default()),
            started: Instant::now(),
            start_time_epoch_seconds: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0),
            c4: crate::c4::cache::C4Cache::default(),
            c4_builds: Arc::new(tokio::sync::Semaphore::new(
                std::thread::available_parallelism().map_or(1, |n| n.get()),
            )),
            last_request_millis: std::sync::atomic::AtomicU64::new(0),
            requests_in_flight: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            manual_clock_millis: parking_lot::Mutex::new(None),
            c4_warm: parking_lot::Mutex::new(C4WarmQueue::default()),
            #[cfg(test)]
            c4_warm_workers: parking_lot::Mutex::new(Vec::new()),
            c4_warm_quiet: C4_WARM_QUIET,
            topology_queries: Vec::new(),
            topology: parking_lot::RwLock::new(None),
            graph_updates: Arc::new(tokio::sync::Semaphore::new(
                std::thread::available_parallelism()
                    .map_or(1, |n| n.get())
                    .min(4),
            )),
            topology_work_limit: crate::graph_updates::DEFAULT_TOPOLOGY_WORK_LIMIT,
            #[cfg(test)]
            graph_update_hook: None,
        }
    }

    /// The C4 workspace of a leased graph at `level`.
    ///
    /// Inference runs on the blocking pool, never on a runtime worker: it walks the
    /// whole graph and can take seconds on a large one, and the MCP transport must keep
    /// answering pings and other tools meanwhile. Once built it is cached for the
    /// graph's generation, so only the first request (or `warm_c4`) pays for it, and
    /// concurrent requests for the same graph wait for that one build.
    async fn c4_model(self: &Arc<Self>, lease: &GraphLease, level: &str) -> Result<Arc<J>, String> {
        let generation = lease.generation;
        let failed = |e: tokio::task::JoinError| {
            format!("C4 inference failed for graph '{}': {e}", lease.id)
        };
        if graphite_cypher::engine::optimizations_disabled() {
            // The parity path builds every time, still one build per core.
            let permit = self
                .c4_builds
                .clone()
                .acquire_owned()
                .await
                .map_err(|e| e.to_string())?;
            let (graph, level) = (lease.graph.clone(), level.to_string());
            return tokio::task::spawn_blocking(move || {
                let _permit = permit;
                Arc::new(crate::c4::build_model(&graph, &level))
            })
            .await
            .map_err(failed);
        }
        // A lease may already be retired when it first claims a slot. Prune
        // even if the request is dropped while the blocking job holds its ticket.
        struct PruneOnDrop<'a>(&'a AppState);
        impl Drop for PruneOnDrop<'_> {
            fn drop(&mut self) {
                self.0.prune_c4();
            }
        }
        let _cleanup = PruneOnDrop(self);

        // The inference first. The cache elects exactly one builder per generation
        // (see `crate::c4::cache::C4Cache::claim`), and only that caller takes a build
        // permit: a warm graph answers at once, and a request for a graph whose build
        // is in flight only waits for it, holding no permit. The permit moves into the
        // blocking job: `spawn_blocking` runs to completion even after the request
        // that awaited it is dropped, and the bound is on builds running, not on
        // clients still waiting. A build that fails frees its slot, and its waiters
        // claim again, so the retry goes through the same election.
        let inference = loop {
            match self.c4.claim(generation) {
                crate::c4::cache::Claim::Ready(inference) => break inference,
                crate::c4::cache::Claim::Build(ticket) => {
                    let permit = self
                        .c4_builds
                        .clone()
                        .acquire_owned()
                        .await
                        .map_err(|e| e.to_string())?;
                    let graph = lease.graph.clone();
                    break tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        ticket.build(|| crate::c4::Inference::of(&graph))
                    })
                    .await
                    .map_err(failed)?;
                }
                crate::c4::cache::Claim::Wait(waiter) => {
                    // Parked on the slot, not on a blocking-pool thread: those are
                    // for builds, and the builder must find one free.
                    if let Some(inference) = waiter.wait_async().await {
                        break inference;
                    }
                }
            }
        };
        // Assembled from the inference this request claimed, so nothing is ever
        // built again here, whatever happened to the cache entry meanwhile.
        let state = self.clone();
        let level = level.to_string();
        tokio::task::spawn_blocking(move || {
            state.c4.model(generation, &level, &inference, |inference| {
                inference.assemble(&level)
            })
        })
        .await
        .map_err(failed)
    }

    /// The time since `started` on the clock idleness is read from.
    fn clock(&self) -> std::time::Duration {
        #[cfg(test)]
        if let Some(millis) = *self.manual_clock_millis.lock() {
            return std::time::Duration::from_millis(millis);
        }
        self.started.elapsed()
    }

    /// Stops the idleness clock where it is; it then moves only by [`Self::advance_clock`].
    #[cfg(test)]
    pub(crate) fn freeze_clock(&self) {
        let now = self.started.elapsed().as_millis() as u64;
        self.manual_clock_millis.lock().get_or_insert(now);
    }

    #[cfg(test)]
    pub(crate) fn advance_clock(&self, by: std::time::Duration) {
        let mut clock = self.manual_clock_millis.lock();
        let now = clock.expect("freeze_clock first");
        *clock = Some(now + by.as_millis() as u64);
    }

    /// Record request activity now: the clock the warm-up's idleness is read from.
    fn note_request(&self) {
        let millis = self.clock().as_millis() as u64;
        self.last_request_millis
            .store(millis, std::sync::atomic::Ordering::Relaxed);
    }

    /// How long the server has gone without a request: zero while one is in flight,
    /// otherwise the time since the last one arrived or finished.
    pub fn idle_for(&self) -> std::time::Duration {
        if self
            .requests_in_flight
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
        {
            return std::time::Duration::ZERO;
        }
        let last = self
            .last_request_millis
            .load(std::sync::atomic::Ordering::Relaxed);
        self.clock()
            .saturating_sub(std::time::Duration::from_millis(last))
    }

    /// Queue every loaded graph for the C4 warm-up (see `warm_c4_graphs`) and return
    /// how many were queued.
    pub fn warm_c4(self: &Arc<Self>) -> usize {
        let ids = self.registry.ids();
        let count = ids.len();
        self.warm_c4_graphs(ids);
        count
    }

    /// Queue graphs, by id, for inference on one background worker, so the first
    /// request for any level or format finds it built. Each build starts only once
    /// the server has been idle for `c4_warm_quiet`, so the warm-up yields to traffic
    /// rather than competing with it; a request that arrives first builds (or waits
    /// for) its own graph, and the worker then finds it cached.
    ///
    /// There is at most one worker, started when the queue goes from empty to
    /// non-empty and gone once it has drained. The queue holds ids, not leases, and
    /// an id already queued is not queued twice: however often a graph is loaded or
    /// replaced under traffic, nothing accumulates but one entry per id, and the
    /// worker leases only the generation current when its turn comes, so an unloaded
    /// graph is dropped and a replaced one is built once, in its final form.
    pub(crate) fn warm_c4_graphs(self: &Arc<Self>, ids: impl IntoIterator<Item = String>) {
        if graphite_cypher::engine::optimizations_disabled() {
            return;
        }
        let mut queue = self.c4_warm.lock();
        queue.pending.extend(ids);
        if queue.pending.is_empty() || queue.running {
            return;
        }
        queue.running = true;
        drop(queue);
        let state = self.clone();
        match std::thread::Builder::new()
            .name("c4-warm".into())
            .spawn(move || state.run_c4_warm())
        {
            Ok(worker) => {
                #[cfg(test)]
                self.c4_warm_workers.lock().push(worker);
                #[cfg(not(test))]
                drop(worker);
            }
            Err(_) => self.c4_warm.lock().running = false,
        }
    }

    /// The warm-up worker: drain the queue in id order, one idle wait and one build
    /// per id, and exit once it is empty.
    fn run_c4_warm(self: Arc<Self>) {
        loop {
            let next = {
                let mut queue = self.c4_warm.lock();
                match queue.pending.pop_first() {
                    Some(id) => id,
                    None => {
                        // Under the same lock `warm_c4_graphs` pushes and reads
                        // `running` with, so no push slips between empty and gone.
                        queue.running = false;
                        return;
                    }
                }
            };
            while self.idle_for() < self.c4_warm_quiet {
                std::thread::sleep(C4_WARM_POLL);
            }
            // Leased only now: whatever the id serves at this point is what gets
            // built, and an id unloaded meanwhile has nothing to build.
            let Ok(Some(lease)) = self.registry.acquire(&next) else {
                continue;
            };
            // Built already, or being built for a request: nothing to add.
            let crate::c4::cache::Claim::Build(ticket) = self.c4.claim(lease.generation) else {
                continue;
            };
            // The warm build counts against the same per-core budget as a request's,
            // so traffic arriving mid-warm never exceeds it; a plain thread, so it
            // polls for a permit rather than awaiting one.
            let permit = loop {
                match self.c4_builds.clone().try_acquire_owned() {
                    Ok(permit) => break permit,
                    Err(_) => std::thread::sleep(C4_WARM_POLL),
                }
            };
            ticket.build(|| crate::c4::Inference::of(&lease.graph));
            drop(permit);
            // Replaced or unloaded during the build: keep nothing for it.
            self.prune_c4();
        }
    }

    /// Drop C4 state for generations the registry no longer serves.
    pub(crate) fn prune_c4(&self) {
        self.c4.prune(|| {
            self.registry
                .read_catalog(|graphs| graphs.values().map(|graph| graph.generation).collect())
        });
    }
}

/// What the C4 warm-up worker still has to do.
#[derive(Default)]
struct C4WarmQueue {
    pending: std::collections::BTreeSet<String>,
    running: bool,
}

pub type St = State<Arc<AppState>>;
type Params = HashMap<String, String>;

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

/// Pretty-printed JSON, matching Gson's `setPrettyPrinting()`.
fn pretty(value: &J) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into())
}

fn json_response(status: StatusCode, value: J) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        pretty(&value),
    )
        .into_response()
}

fn ok_json(value: J) -> Response {
    json_response(StatusCode::OK, value)
}

fn text(status: StatusCode, body: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain")],
        body.to_string(),
    )
        .into_response()
}

fn error_json(status: StatusCode, message: &str) -> Response {
    json_response(status, json!({ "error": message }))
}

fn grouped(graph_id: &str, data: J) -> J {
    json!({ "graphId": graph_id, "data": data })
}

fn grouped_envelope(selected: usize, results: Vec<J>) -> J {
    json!({
        "graphCount": selected,
        "resultGraphCount": results.len(),
        "results": results,
    })
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router(state: Arc<AppState>) -> Router {
    let mut app = Router::new()
        // registry
        .route("/api/graphs", get(list_graphs))
        .route(
            "/api/graphs/{graphId}",
            get(describe_graph)
                .put(load_graph)
                .post(load_graph)
                .delete(unload_graph),
        )
        .route("/api/topology", get(topology))
        .route("/api/capabilities", get(capabilities))
        .route("/api/hierarchy", get(all_hierarchy))
        .route("/api/graphs/{graphId}/hierarchy", get(graph_hierarchy))
        // all-graph (grouped) routes
        .route("/api/annotations", get(all_annotations))
        .route("/api/resources", get(all_resources))
        .route("/api/resources/{*path}", get(all_resource_content))
        .route("/api/endpoints", get(all_endpoints))
        .route("/api/injections", get(all_injections))
        .route("/api/architecture/c4", get(all_c4))
        .route("/api/overview", get(all_overview))
        .route("/api/schema", get(all_schema))
        .route("/api/cypher", get(cypher_all).post(cypher_all))
        .route("/api/cypher/graphs", get(cypher_graphs).post(cypher_graphs))
        // graph-scoped routes
        .route("/api/graphs/{graphId}/annotations", get(graph_annotations))
        .route("/api/graphs/{graphId}/resources", get(graph_resources))
        .route(
            "/api/graphs/{graphId}/resources/{*path}",
            get(graph_resource_content),
        )
        .route("/api/graphs/{graphId}/endpoints", get(graph_endpoints))
        .route("/api/graphs/{graphId}/injections", get(graph_injections))
        .route("/api/graphs/{graphId}/architecture/c4", get(graph_c4))
        .route("/api/graphs/{graphId}/overview", get(graph_overview))
        .route("/api/graphs/{graphId}/schema", get(graph_schema))
        .route(
            "/api/graphs/{graphId}/cypher",
            get(cypher_one).post(cypher_one),
        )
        .route("/api/graphs/{graphId}/node/{id}", get(node))
        .route(
            "/api/graphs/{graphId}/node/{id}/outgoing",
            get(node_outgoing),
        )
        .route(
            "/api/graphs/{graphId}/node/{id}/incoming",
            get(node_incoming),
        )
        .route("/api/graphs/{graphId}/subgraph", get(subgraph))
        // spec + static
        .route("/openapi.json", get(openapi))
        .route("/swagger.json", get(openapi))
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/app.js", get(app_js))
        .route("/ui-state.js", get(ui_state_js))
        .route("/style.css", get(style_css));
    if state.metrics_enabled {
        app = app.route("/metrics", get(metrics));
    }
    app.with_state(state.clone())
        .layer(axum::middleware::from_fn_with_state(state, note_request))
}

/// Count the request in flight and stamp its arrival and completion on the state, for
/// the C4 warm-up's idle detection. Applied to the whole router, so MCP over stdio
/// counts too. Completion is stamped by a guard's `Drop`, so a request whose future is
/// dropped before it answers (the client timed out or went away) releases its count
/// exactly as one that finished.
pub async fn note_request(
    State(s): St,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let _in_flight = InFlight::enter(s);
    next.run(request).await
}

/// One request counted in flight on the state until this is dropped.
pub struct InFlight(Arc<AppState>);

impl InFlight {
    /// Count one request in flight on `state` until the guard drops. The router's
    /// middleware uses it for every route; the MCP server uses it for every message
    /// it handles, which the router never sees (a `ping`, `initialize` or `tools/list`
    /// over stdio or `/mcp` is a request too).
    pub fn enter(state: Arc<AppState>) -> InFlight {
        state
            .requests_in_flight
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.note_request();
        InFlight(state)
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.note_request();
        self.0
            .requests_in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The finished router with HTTP request metrics recorded on every request, `/mcp`
/// and unmatched paths included, when the server started with `--metrics`. Applied
/// last so the `uri` label sees the matched route template of any route.
pub fn instrumented(app: Router, state: Arc<AppState>) -> Router {
    if !state.metrics_enabled {
        return app;
    }
    app.layer(axum::middleware::from_fn_with_state(
        state,
        crate::metrics::record_http,
    ))
}

// ---------------------------------------------------------------------------
// Registry routes
// ---------------------------------------------------------------------------

async fn list_graphs(State(s): St) -> Response {
    ok_json(graph_listing(&s.registry, &s.registry.list()))
}

fn graph_listing(registry: &GraphRegistry, snapshot: &[Arc<ServedGraph>]) -> J {
    let graphs: Vec<J> = snapshot.iter().map(|g| g.to_api_map()).collect();
    json!({
        "data": registry.data_dir().display().to_string(),
        "loadMode": registry.default_mode().name(),
        "count": graphs.len(),
        "totals": GraphStats::sum(snapshot.iter()).to_api_map(),
        "graphs": graphs,
    })
}

/// The optional files a graph may hold, as the facts a client can rely on: a client asks
/// here instead of probing with queries and reading an empty answer as "none".
const RECORDED_FACTS: [(&str, &str); 8] = [
    ("completeness", "graph.completeness"),
    ("declaredTypes", "graph.types"),
    ("callSiteOrdinals", "graph.callsite-ordinals"),
    ("branchDefinitions", "graph.branchdefs"),
    ("comparisons", "graph.comparisons"),
    ("resources", "graph.resources"),
    ("callSiteStringIndex", "graph.callsite-string-index"),
    ("classOverview", "graph.classoverview"),
];

/// `GET /api/capabilities`: what this server answers and what each loaded graph records.
async fn capabilities(State(s): St) -> Response {
    let graphs: Vec<J> = s
        .registry
        .acquire_all()
        .iter()
        .map(|lease| {
            let files = lease.graph.recorded_files();
            let manifest = lease.graph.manifest();
            let facts: Map<String, J> = RECORDED_FACTS
                .iter()
                .map(|(fact, file)| (fact.to_string(), J::Bool(files.iter().any(|f| f == file))))
                .collect();
            json!({
                "id": lease.id,
                "sealed": manifest.is_some(),
                "producer": manifest.and_then(|m| m.producer()),
                "storageFormat": manifest.and_then(|m| m.attributes.get(graphite_storage::manifest::STORAGE_FORMAT)),
                "facts": facts,
            })
        })
        .collect();
    ok_json(json!({
        "server": {"name": "graphite", "version": env!("CARGO_PKG_VERSION")},
        "storageFormat": graphite_storage::manifest::CURRENT_STORAGE_FORMAT,
        "cypher": {
            "dialects": ["graphite", "opencypher-m23"],
            "modes": ["cross-graph", "fanout"],
            "readOnly": true,
            "pagination": {
                "parameters": ["limit", "offset"],
                "defaultLimit": DEFAULT_CYPHER_ROW_LIMIT,
                "maxLimit": MAX_CYPHER_ROW_LIMIT,
                "maxOffset": MAX_CYPHER_PAGE_WINDOW,
                "maxWindow": MAX_CYPHER_PAGE_WINDOW,
                "continuation": "nextOffset",
                "fanout": false,
            },
            "graphiteFunctions": ["analysisStatus", "dispatchGap", "graphId", "qualifiedId", "facts", "factKey"],
        },
        "hierarchy": {
            "directions": ["subtypes", "supertypes"],
            "maxDepth": MAX_HIERARCHY_DEPTH,
            "maxLimit": MAX_HIERARCHY_LIMIT,
            "maxVisits": MAX_HIERARCHY_VISITS,
            "continuation": "nextOffset",
        },
        "frameworks": {
            "views": ["endpoints", "injections"],
            "containers": crate::wiring::FRAMEWORKS.iter().map(|f| f.name).collect::<Vec<_>>(),
            "maxVisits": MAX_WIRING_VISITS,
        },
        "graphs": graphs,
    }))
}

const DEFAULT_HIERARCHY_DEPTH: usize = 1;
const MAX_HIERARCHY_DEPTH: usize = 64;
const DEFAULT_HIERARCHY_LIMIT: usize = 200;
const MAX_HIERARCHY_LIMIT: usize = 5000;
/// Hierarchy entries one request may examine, across every graph it walks. A level is
/// ordered whole before a page is cut from it, so the page size alone does not bound a
/// walk through a wide level; this does, next to the guard's deadline and work budget.
const MAX_HIERARCHY_VISITS: usize = 100_000;

struct HierarchyRequest {
    root: String,
    subtypes: bool,
    depth: usize,
    limit: usize,
    offset: usize,
}

#[allow(clippy::result_large_err)]
fn hierarchy_request(q: &Params) -> Result<HierarchyRequest, Response> {
    let root = match q.get("type") {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => {
            return Err(error_json(
                StatusCode::BAD_REQUEST,
                "Missing 'type' parameter",
            ))
        }
    };
    let subtypes = match q.get("direction").map(|d| d.as_str()) {
        None | Some("subtypes") | Some("down") => true,
        Some("supertypes") | Some("up") => false,
        Some(other) => {
            return Err(error_json(
                StatusCode::BAD_REQUEST,
                &format!("Invalid 'direction' '{other}'. Expected 'subtypes' or 'supertypes'"),
            ))
        }
    };
    #[allow(clippy::result_large_err)]
    let number = |key: &str, default: usize, max: usize| -> Result<usize, Response> {
        match q.get(key) {
            None => Ok(default),
            Some(raw) => match raw.parse::<usize>() {
                Ok(v) => Ok(v.min(max)),
                Err(_) => Err(error_json(
                    StatusCode::BAD_REQUEST,
                    &format!("'{key}' must be a non-negative integer"),
                )),
            },
        }
    };
    Ok(HierarchyRequest {
        root,
        subtypes,
        depth: number("depth", DEFAULT_HIERARCHY_DEPTH, MAX_HIERARCHY_DEPTH)?,
        limit: number("limit", DEFAULT_HIERARCHY_LIMIT, MAX_HIERARCHY_LIMIT)?,
        offset: number("offset", 0, MAX_HIERARCHY_VISITS)?,
    })
}

/// One walk's visit budget: the guard's cancellation, deadline and work charge per entry,
/// and at most [`MAX_HIERARCHY_VISITS`] entries for the whole request.
struct HierarchyBudget<'a> {
    cancel: &'a graphite_cypher::engine::CancelToken,
    visits: usize,
    max: usize,
}

impl HierarchyBudget<'_> {
    fn visit(&mut self) -> graphite_cypher::CypherResult<()> {
        self.visits += 1;
        if self.visits > self.max {
            return Err(graphite_cypher::CypherError::Runtime(format!(
                "The hierarchy walk examined {} types without completing the page; \
                 lower 'depth' or start from a narrower type",
                self.max
            )));
        }
        self.cancel.check()
    }
}

fn hierarchy_payload(
    lease: &GraphLease,
    r: &HierarchyRequest,
    budget: &mut HierarchyBudget,
) -> graphite_cypher::CypherResult<J> {
    let walk =
        lease
            .graph
            .type_hierarchy(&r.root, r.subtypes, r.depth, r.offset, r.limit, &mut || {
                budget.visit()
            })?;
    let known = walk.is_some();
    let (types, more) = walk.unwrap_or_default();
    Ok(json!({
        "graphId": lease.id,
        "type": r.root,
        "direction": if r.subtypes { "subtypes" } else { "supertypes" },
        "depth": r.depth,
        "known": known,
        "types": types
            .iter()
            .map(|(name, depth, parent)| json!({"type": name, "depth": depth, "parent": parent}))
            .collect::<Vec<_>>(),
        "offset": r.offset,
        "truncated": more,
        "nextOffset": if more { json!(r.offset + types.len()) } else { J::Null },
    }))
}

/// Runs a hierarchy request as a Cypher request runs: under a guard permit, on the
/// blocking pool, with the permit's deadline and cancellation, so concurrent walks
/// share the service's concurrency limit instead of occupying its async workers.
async fn run_hierarchy(
    s: &AppState,
    leases: Vec<GraphLease>,
    r: HierarchyRequest,
    single: bool,
) -> Response {
    let permit = match s.guard.try_acquire(None) {
        Ok(p) => p,
        Err(limit) => return concurrency_limit_response(limit),
    };
    let timeout_millis = permit.timeout_millis;
    #[cfg(test)]
    let (before_walk, max) = (s.hierarchy_before_walk.clone(), s.hierarchy_visit_budget);
    #[cfg(not(test))]
    let max = MAX_HIERARCHY_VISITS;
    let result = crate::query_job::run(permit, move |permit| {
        let cancel = permit.cancel.clone();
        #[cfg(test)]
        let cancel = {
            let mut cancel = cancel;
            if let Some(hook) = before_walk {
                hook(&mut cancel, timeout_millis);
            }
            cancel
        };
        let mut budget = HierarchyBudget {
            cancel: &cancel,
            visits: 0,
            max,
        };
        let payloads = leases
            .iter()
            .map(|lease| hierarchy_payload(lease, &r, &mut budget))
            .collect::<graphite_cypher::CypherResult<Vec<J>>>()?;
        let body = if single {
            payloads.into_iter().next().unwrap_or(J::Null)
        } else {
            json!({ "graphs": payloads })
        };
        Ok(ok_json(body))
    })
    .await;
    query_job_response(result, timeout_millis)
}

/// `GET /api/graphs/{graphId}/hierarchy?type=T&direction=subtypes&depth=N&limit=M&offset=K`:
/// the type hierarchy as a bounded, resumable walk. A wide hierarchy (every subtype of
/// `java.lang.Object`) answers its first page instead of running a path query into the
/// timeout.
async fn graph_hierarchy(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    match hierarchy_request(&q) {
        Ok(r) => run_hierarchy(&s, vec![l], r, true).await,
        Err(response) => response,
    }
}

/// `GET /api/hierarchy`: the same walk in every loaded graph, each graph paged on its own
/// and the visit budget shared by all of them.
async fn all_hierarchy(State(s): St, Query(q): Query<Params>) -> Response {
    match hierarchy_request(&q) {
        Ok(r) => run_hierarchy(&s, s.registry.acquire_all(), r, false).await,
        Err(response) => response,
    }
}

async fn describe_graph(State(s): St, AxPath(id): AxPath<String>) -> Response {
    match s.registry.describe(&id) {
        Ok(Some(g)) => ok_json(json!({ "graph": g.to_api_map() })),
        Ok(None) => error_json(StatusCode::NOT_FOUND, &format!("Graph not loaded: {id}")),
        Err(e) => error_json(StatusCode::BAD_REQUEST, &e),
    }
}

async fn load_graph(
    State(s): St,
    AxPath(id): AxPath<String>,
    Query(q): Query<Params>,
    body: String,
) -> Response {
    let parsed: Option<J> = if body.trim().is_empty() {
        None
    } else {
        serde_json::from_str(&body).ok()
    };
    let field = |name: &str| -> Option<String> {
        parsed
            .as_ref()
            .and_then(|j| j.get(name))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| q.get(name).cloned())
    };
    let path = match field("path") {
        Some(p) if !p.trim().is_empty() => p,
        _ => return error_json(StatusCode::BAD_REQUEST, "Missing 'path' field"),
    };
    let mode = match field("loadMode") {
        Some(m) => match LoadMode::parse(&m) {
            Ok(m) => Some(m),
            Err(e) => return error_json(StatusCode::BAD_REQUEST, &e),
        },
        None => None,
    };
    match s
        .clone()
        .update_graph(GraphUpdate::Load {
            id,
            path: path.into(),
            mode,
        })
        .await
    {
        Ok(Some(graph)) => ok_json(json!({ "graph": graph.to_api_map() })),
        Ok(None) => error_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Graph load produced no graph",
        ),
        Err(error) => error_json(StatusCode::BAD_REQUEST, &error),
    }
}

async fn unload_graph(State(s): St, AxPath(id): AxPath<String>) -> Response {
    match s.update_graph(GraphUpdate::Unload { id: id.clone() }).await {
        Ok(Some(_)) => (
            StatusCode::NO_CONTENT,
            [(header::CONTENT_TYPE, "text/plain")],
        )
            .into_response(),
        Ok(None) => error_json(StatusCode::NOT_FOUND, &format!("Graph not loaded: {id}")),
        Err(error) => error_json(StatusCode::BAD_REQUEST, &error),
    }
}

async fn topology(State(s): St) -> Response {
    // `application/json; charset=utf-8`, not `ok_json`'s bare `application/json`. The
    // baseline serves this route from its persisted `TopologyStore` snapshot, and that
    // branch writes the stream with `ctx.result()`, so the charset it sets survives.
    // This server keeps the built topology in memory rather than in a snapshot file --
    // the snapshot format is still unported -- but what a client sees on this route
    // should match, down to the missing space after the semicolon, which is how
    // Javalin re-emits it.
    let body = s.topology_api_map();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json;charset=utf-8")],
        pretty(&body),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Graph-scoped lookups
// ---------------------------------------------------------------------------

/// Resolve `{graphId}` to a lease, or produce the matching error response.
#[allow(clippy::result_large_err)]
fn lease(s: &AppState, id: &str) -> Result<GraphLease, Response> {
    match s.registry.acquire(id) {
        Ok(Some(l)) => Ok(l),
        Ok(None) => Err(error_json(
            StatusCode::NOT_FOUND,
            &format!("Graph not loaded: {id}"),
        )),
        Err(e) => Err(error_json(StatusCode::BAD_REQUEST, &e)),
    }
}

async fn node(State(s): St, AxPath((gid, id)): AxPath<(String, String)>) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let node_id: u32 = match id.parse() {
        Ok(v) => v,
        Err(_) => return text(StatusCode::BAD_REQUEST, "Invalid node ID"),
    };
    match l.graph.node(node_id) {
        Some(n) => ok_json(node_to_map(&l.graph, &n)),
        None => text(StatusCode::NOT_FOUND, "Node not found"),
    }
}

async fn node_outgoing(
    State(s): St,
    AxPath((gid, id)): AxPath<(String, String)>,
    Query(q): Query<Params>,
) -> Response {
    node_edges(&s, &gid, &id, &q, true)
}

async fn node_incoming(
    State(s): St,
    AxPath((gid, id)): AxPath<(String, String)>,
    Query(q): Query<Params>,
) -> Response {
    node_edges(&s, &gid, &id, &q, false)
}

fn node_edges(s: &AppState, gid: &str, id: &str, q: &Params, outgoing: bool) -> Response {
    let l = match lease(s, gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let node_id: u32 = match id.parse() {
        Ok(v) => v,
        Err(_) => return text(StatusCode::BAD_REQUEST, "Invalid node ID"),
    };
    let limit = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_EDGE_LIMIT,
        MAX_EDGE_LIMIT,
    )
    .max(0) as usize;
    let edges: Vec<J> = if outgoing {
        l.graph
            .outgoing(node_id)
            .take(limit)
            .map(|e| edge_to_map(&e))
            .collect()
    } else {
        l.graph
            .incoming(node_id)
            .take(limit)
            .map(|e| edge_to_map(&e))
            .collect()
    };
    ok_json(J::Array(edges))
}

async fn subgraph(State(s): St, AxPath(gid): AxPath<String>, Query(q): Query<Params>) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let center: u32 = match q.get("center").and_then(|c| c.parse().ok()) {
        Some(c) => c,
        None => return text(StatusCode::BAD_REQUEST, "Missing 'center' parameter"),
    };
    let depth = q
        .get("depth")
        .and_then(|d| d.parse::<i64>().ok())
        .unwrap_or(DEFAULT_SUBGRAPH_DEPTH)
        .min(MAX_SUBGRAPH_DEPTH);
    let direction = match Direction::parse(q.get("direction").map(|s| s.as_str())) {
        Some(d) => d,
        None => return text(StatusCode::BAD_REQUEST, "Invalid 'direction' parameter"),
    };
    ok_json(build_subgraph(&l.graph, center, depth, direction))
}

async fn graph_overview(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let limit = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_OVERVIEW_LIMIT,
        MAX_OVERVIEW_LIMIT,
    );
    ok_json(build_class_overview(&l.graph, limit))
}

async fn all_overview(State(s): St, Query(q): Query<Params>) -> Response {
    let leases = s.registry.acquire_all();
    let total = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_OVERVIEW_LIMIT,
        MAX_OVERVIEW_LIMIT,
    );
    let limits = distributed_limits(leases.len(), total);
    let results: Vec<J> = leases
        .iter()
        .zip(limits)
        .map(|(l, lim)| grouped(&l.id, build_class_overview(&l.graph, lim)))
        .collect();
    ok_json(grouped_envelope(leases.len(), results))
}

async fn graph_annotations(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    match annotations_payload(&l, &q) {
        Ok(v) => ok_json(v),
        Err(r) => r,
    }
}

async fn all_annotations(State(s): St, Query(q): Query<Params>) -> Response {
    let leases = s.registry.acquire_all();
    let mut results = Vec::with_capacity(leases.len());
    for l in &leases {
        match annotations_payload(l, &q) {
            Ok(v) => results.push(grouped(&l.id, v)),
            Err(r) => return r,
        }
    }
    ok_json(grouped_envelope(leases.len(), results))
}

#[allow(clippy::result_large_err)]
fn annotations_payload(l: &GraphLease, q: &Params) -> Result<J, Response> {
    let class = match q.get("class") {
        Some(c) => c,
        None => return Err(text(StatusCode::BAD_REQUEST, "Missing 'class' parameter")),
    };
    let member = match q.get("member") {
        Some(m) => m,
        None => return Err(text(StatusCode::BAD_REQUEST, "Missing 'member' parameter")),
    };
    let mut out = Map::new();
    for (fqn, attrs) in l.graph.member_annotations(class, member) {
        let mut inner = Map::new();
        for (k, v) in attrs {
            inner.insert(
                l.graph.str(*k).to_string(),
                crate::c4::any_value_json(&l.graph, v),
            );
        }
        out.insert(l.graph.str(*fqn).to_string(), J::Object(inner));
    }
    Ok(J::Object(out))
}

async fn graph_endpoints(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let limit = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_ENDPOINT_LIMIT,
        MAX_ENDPOINT_LIMIT,
    );
    run_view(
        &s,
        vec![l],
        q.get("class").cloned(),
        vec![limit],
        true,
        View::Endpoints,
    )
    .await
}

async fn all_endpoints(State(s): St, Query(q): Query<Params>) -> Response {
    let leases = s.registry.acquire_all();
    let total = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_ENDPOINT_LIMIT,
        MAX_ENDPOINT_LIMIT,
    );
    let limits = distributed_limits(leases.len(), total);
    run_view(
        &s,
        leases,
        q.get("class").cloned(),
        limits,
        false,
        View::Endpoints,
    )
    .await
}

#[derive(Clone, Copy)]
enum View {
    Endpoints,
    Injections,
}

/// Shared across all graphs in a request. The output limit alone cannot bound
/// the number of annotated members, methods or combinations examined.
const MAX_WIRING_VISITS: usize = 10_000_000;

struct WiringBudget<'a> {
    view: View,
    cancel: &'a graphite_cypher::engine::CancelToken,
    visits: usize,
    max: usize,
}

impl WiringBudget<'_> {
    fn visit(&mut self) -> graphite_cypher::CypherResult<()> {
        self.visits += 1;
        if self.visits > self.max {
            let (name, route) = match self.view {
                View::Endpoints => ("endpoint", "endpoints"),
                View::Injections => ("wiring", "injections"),
            };
            return Err(graphite_cypher::CypherError::Runtime(format!(
                "The {name} view examined {} members without completing; ask for one graph \
                 (/api/graphs/{{graphId}}/{route})",
                self.max
            )));
        }
        self.cancel.check()
    }
}

/// Runs the framework view as a query runs: one of the guard's permits or 429, off the async
/// executor, under the permit's deadline and cancellation, and within a visit budget shared
/// by every graph of the request.
async fn run_view(
    s: &AppState,
    leases: Vec<GraphLease>,
    class: Option<String>,
    limits: Vec<i64>,
    single: bool,
    view: View,
) -> Response {
    let permit = match s.guard.try_acquire(None) {
        Ok(p) => p,
        Err(limit) => return concurrency_limit_response(limit),
    };
    let timeout_millis = permit.timeout_millis;
    #[cfg(test)]
    let (before_walk, max) = (s.hierarchy_before_walk.clone(), s.wiring_visit_budget);
    #[cfg(not(test))]
    let max = MAX_WIRING_VISITS;
    let result = crate::query_job::run(permit, move |permit| {
        let cancel = permit.cancel.clone();
        #[cfg(test)]
        let cancel = {
            let mut cancel = cancel;
            if let Some(hook) = before_walk {
                hook(&mut cancel, timeout_millis);
            }
            cancel
        };
        let mut budget = WiringBudget {
            view,
            cancel: &cancel,
            visits: 0,
            max,
        };
        let mut payloads = Vec::with_capacity(leases.len());
        for (lease, limit) in leases.iter().zip(limits) {
            cancel.check()?;
            let limit = limit.max(0) as usize;
            let mut visit = || budget.visit();
            let payload = match view {
                View::Injections => crate::wiring::payload(&lease.graph, class.as_deref(), limit, &mut visit)?,
                View::Endpoints => {
                    let endpoints = if limit == 0 {
                        Vec::new()
                    } else {
                        crate::endpoints::page(&lease.graph, class.as_deref(), limit, &mut visit)?
                    };
                    json!({"framework": "spring-web", "count": endpoints.len(), "endpoints": endpoints})
                }
            };
            payloads.push((lease.id.clone(), payload));
        }
        let body = if single {
            payloads.into_iter().next().map_or(J::Null, |(_, p)| p)
        } else {
            let results: Vec<J> = payloads
                .into_iter()
                .map(|(id, payload)| grouped(&id, payload))
                .collect();
            grouped_envelope(results.len(), results)
        };
        Ok(ok_json(body))
    })
    .await;
    query_job_response(result, timeout_millis)
}

/// `GET /api/graphs/{graphId}/injections`: the dependency-injection wiring one graph declares.
async fn graph_injections(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let limit = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_ENDPOINT_LIMIT,
        MAX_ENDPOINT_LIMIT,
    );
    run_view(
        &s,
        vec![l],
        q.get("class").cloned(),
        vec![limit],
        true,
        View::Injections,
    )
    .await
}

/// `GET /api/injections`: the same, for every loaded graph, grouped by graph. Beans of one
/// graph fill the injection points of that graph only.
async fn all_injections(State(s): St, Query(q): Query<Params>) -> Response {
    let leases = s.registry.acquire_all();
    let total = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_ENDPOINT_LIMIT,
        MAX_ENDPOINT_LIMIT,
    );
    let limits = distributed_limits(leases.len(), total);
    run_view(
        &s,
        leases,
        q.get("class").cloned(),
        limits,
        false,
        View::Injections,
    )
    .await
}

async fn graph_resources(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    match resources_payload(&l, &q, None) {
        Ok(v) => ok_json(v),
        Err(r) => r,
    }
}

// ---------------------------------------------------------------------------
// Schema
// ---------------------------------------------------------------------------

/// What a graph holds, for an agent about to write Cypher against it: every label
/// set with its node count and property keys, every relationship type with its
/// count, and the most frequent `(labels)-[type]->(labels)` patterns. Each part is
/// one Cypher aggregation the engine answers per type rather than per node, so the
/// whole description costs milliseconds on any graph.
fn schema_payload(
    l: &GraphLease,
    patterns: i64,
    cancel: &Arc<CancelToken>,
) -> Result<J, CypherError> {
    let ex = Executor::new(
        vec![Source {
            id: Arc::from(l.id.as_str()),
            graph: l.graph.clone(),
        }],
        false,
    )
    .with_cancel(cancel.clone());
    let run = |query: &str| -> Result<Vec<Vec<J>>, CypherError> {
        let r = ex.execute(query, None)?;
        Ok(r.rows
            .iter()
            .map(|row| {
                r.columns
                    .iter()
                    .map(|c| materialize(&row[c], &ex))
                    .collect()
            })
            .collect())
    };
    let mut keys_by_labels: HashMap<String, J> = HashMap::new();
    for row in run(
        "MATCH (n) UNWIND keys(n) AS k RETURN labels(n) AS labels, collect(DISTINCT k) AS keys",
    )? {
        keys_by_labels.insert(row[0].to_string(), row[1].clone());
    }
    let nodes: Vec<J> = run(
        "MATCH (n) RETURN labels(n) AS labels, count(*) AS count ORDER BY count DESC, labels ASC",
    )?
    .into_iter()
    .map(|row| {
        let keys = keys_by_labels
            .get(&row[0].to_string())
            .cloned()
            .unwrap_or_else(|| json!([]));
        let declared = row[0].as_array().is_some_and(|labels| labels.iter().any(|label| matches!(label.as_str(), Some("FieldNode" | "ParameterNode" | "ReturnNode"))));
        let mut node = json!({ "labels": row[0], "count": row[1], "keys": keys });
        if declared {
            node["properties"] = json!({ "generic_type": { "type": "String", "nullable": true }, "type_info": { "type": "Map", "nullable": true } });
        }
        node
    })
    .collect();
    let relationships: Vec<J> = run(
        "MATCH ()-[r]->() RETURN type(r) AS type, count(*) AS count ORDER BY count DESC, type ASC",
    )?
    .into_iter()
    .map(|row| json!({ "type": row[0], "count": row[1] }))
    .collect();
    let patterns: Vec<J> = run(&format!(
        "MATCH (a)-[r]->(b) RETURN labels(a) AS from, type(r) AS type, labels(b) AS to, count(*) AS count \
         ORDER BY count DESC, from ASC, type ASC, to ASC LIMIT {patterns}"
    ))?
    .into_iter()
    .map(|row| json!({ "from": row[0], "type": row[1], "to": row[2], "count": row[3] }))
    .collect();
    Ok(json!({
        "nodes": nodes,
        "virtual_nodes": [{
            "labels": ["Method"],
            // The one statement of what a query sees of a method declaration (`schema/projection.txt`).
            "keys": graphite_cypher::engine::props::METHOD_KEYS,
            "properties": {
                "generic_return_type": { "type": "String", "nullable": true },
                "generic_parameter_types": { "type": "List<String>", "nullable": true },
                "return_type_info": { "type": "Map", "nullable": true },
                "parameter_type_info": { "type": "List<Map>", "nullable": true },
                "type_parameters": { "type": "List<Map>", "nullable": true }
            }
        }],
        "relationships": relationships,
        "patterns": patterns,
    }))
}

fn schema_pattern_limit(q: &Params) -> i64 {
    bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_SCHEMA_PATTERN_LIMIT,
        MAX_SCHEMA_PATTERN_LIMIT,
    )
}

async fn graph_schema(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    schema_response(s, vec![l], &q, false).await
}

async fn all_schema(State(s): St, Query(q): Query<Params>) -> Response {
    let leases = s.registry.acquire_all();
    schema_response(s, leases, &q, true).await
}

/// A schema description is a handful of whole-graph aggregations, so it runs as one
/// query under the Cypher guard: it takes a concurrency permit, or answers 429 like
/// any query when the server is at capacity, and every aggregation of every graph
/// runs on the permit's cancel token, so the configured (or `timeoutMs`) deadline
/// bounds the whole request and cancels it on timeout.
async fn schema_response(
    s: Arc<AppState>,
    leases: Vec<GraphLease>,
    q: &Params,
    grouped_output: bool,
) -> Response {
    let limit = schema_pattern_limit(q);
    let timeout = match read_timeout(&BodyFields::none(), q) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let permit = match s.guard.try_acquire(timeout) {
        Ok(p) => p,
        Err(limit) => return concurrency_limit_response(limit),
    };
    let timeout_millis = permit.timeout_millis;
    let graph_count = leases.len();
    let result = crate::query_job::run(permit, move |permit| {
        let mut results: Vec<J> = leases
            .iter()
            .map(|lease| {
                schema_payload(lease, limit, &permit.cancel).map(|value| grouped(&lease.id, value))
            })
            .collect::<Result<_, _>>()?;
        Ok(if grouped_output {
            ok_json(grouped_envelope(graph_count, results))
        } else {
            ok_json(results.remove(0)["data"].take())
        })
    })
    .await;
    query_job_response(result, timeout_millis)
}

/// The 429 a query gets when the guard has no permit to spare.
fn concurrency_limit_response(limit: ConcurrencyLimit) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::RETRY_AFTER, "1"),
        ],
        pretty(&json!({
            "error": limit.message(),
            "code": "cypher_concurrency_limit",
        })),
    )
        .into_response()
}

fn missing_resource_stores(leases: &[GraphLease]) -> Option<Response> {
    // Store availability is checked for every graph before any payload is produced.
    let mut unavailable = Vec::new();
    for l in leases {
        if l.graph.resources.is_none() {
            unavailable.push(json!({ "graphId": l.id, "error": RESOURCE_STORE_MISSING }));
        }
    }
    (!unavailable.is_empty()).then(|| {
        json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "Persisted resources are unavailable for one or more graphs",
                "results": unavailable,
            }),
        )
    })
}

async fn all_resources(State(s): St, Query(q): Query<Params>) -> Response {
    let leases = s.registry.acquire_all();
    if let Some(conflict) = missing_resource_stores(&leases) {
        return conflict;
    }
    let total = bounded_limit(
        q.get("limit").map(|s| s.as_str()),
        DEFAULT_RESOURCE_LIMIT,
        MAX_RESOURCE_LIMIT,
    );
    let limits = distributed_limits(leases.len(), total);
    let mut results = Vec::with_capacity(leases.len());
    for (l, lim) in leases.iter().zip(limits) {
        match resources_payload(l, &q, Some(lim)) {
            Ok(v) => results.push(grouped(&l.id, v)),
            Err(r) => return r,
        }
    }
    ok_json(grouped_envelope(leases.len(), results))
}

const RESOURCE_STORE_MISSING: &str =
    "Persisted resources are unavailable because graph.resources is missing; rebuild this graph with the current Graphite CLI";

#[allow(clippy::result_large_err)]
fn resources_payload(
    l: &GraphLease,
    q: &Params,
    limit_override: Option<i64>,
) -> Result<J, Response> {
    let store = match l.graph.resources.as_ref() {
        Some(r) => r,
        None => return Err(error_json(StatusCode::CONFLICT, RESOURCE_STORE_MISSING)),
    };
    let pattern = q.get("pattern").map(|s| s.as_str()).unwrap_or("**");
    let limit = limit_override.unwrap_or_else(|| {
        bounded_limit(
            q.get("limit").map(|s| s.as_str()),
            DEFAULT_RESOURCE_LIMIT,
            MAX_RESOURCE_LIMIT,
        )
    });
    let matched: Vec<J> = store
        .entries
        .iter()
        .filter(|r| crate::endpoints::glob_match(pattern, &r.path))
        .take(limit.max(0) as usize)
        .map(|r| json!({ "path": r.path, "source": r.source, "derived": false }))
        .collect();
    Ok(json!({
        "pattern": pattern,
        "limit": limit,
        "count": matched.len(),
        "resources": matched,
    }))
}

async fn graph_resource_content(
    State(s): St,
    AxPath((gid, path)): AxPath<(String, String)>,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let path = path.trim_start_matches('/').to_string();
    if path.is_empty() {
        return text(StatusCode::NOT_FOUND, "Resource not found");
    }
    let store = match l.graph.resources.as_ref() {
        Some(r) => r,
        None => return error_json(StatusCode::CONFLICT, RESOURCE_STORE_MISSING),
    };
    match store.get(&path) {
        Some(r) if r.content.len() > MAX_RESOURCE_BYTES => text(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!("Resource exceeds maximum response size: {path}"),
        ),
        Some(r) => ok_json(json!({
            "path": r.path,
            "source": r.source,
            "derived": false,
            "size": r.content.len(),
            "content": String::from_utf8_lossy(&r.content),
        })),
        None => text(
            StatusCode::NOT_FOUND,
            &format!("Resource not found: {path}"),
        ),
    }
}

async fn all_resource_content(State(s): St, AxPath(path): AxPath<String>) -> Response {
    let leases = s.registry.acquire_all();
    let path = path.trim_start_matches('/').to_string();
    if path.is_empty() {
        return text(StatusCode::NOT_FOUND, "Resource not found");
    }
    if let Some(conflict) = missing_resource_stores(&leases) {
        return conflict;
    }
    let mut remaining: i64 = MAX_RESOURCE_BYTES as i64;
    let mut results = Vec::new();
    for l in &leases {
        if let Some(r) = l
            .graph
            .resources
            .as_ref()
            .and_then(|store| store.get(&path))
        {
            if r.content.len() as i64 > remaining {
                return text(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    &format!("Resource exceeds maximum response size: {path}"),
                );
            }
            remaining -= r.content.len() as i64;
            results.push(grouped(
                &l.id,
                json!({
                    "path": r.path,
                    "source": r.source,
                    "derived": false,
                    "size": r.content.len(),
                    "content": String::from_utf8_lossy(&r.content),
                }),
            ));
        }
    }
    if results.is_empty() {
        return text(
            StatusCode::NOT_FOUND,
            &format!("Resource not found: {path}"),
        );
    }
    ok_json(grouped_envelope(leases.len(), results))
}

// ---------------------------------------------------------------------------
// C4
// ---------------------------------------------------------------------------

const C4_LEVELS: [&str; 4] = ["context", "container", "component", "all"];
const C4_FORMATS: [&str; 4] = ["json", "mermaid", "plantuml", "dsl"];

/// `Accept` wins over `?format=`.
fn resolve_c4_format(accept: Option<&str>, query_format: Option<&str>) -> String {
    for raw in accept.unwrap_or("").split(',') {
        let m = raw
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if m.is_empty() || m == "*/*" {
            continue;
        }
        match m.as_str() {
            "text/vnd.plantuml" | "text/x-plantuml" | "application/vnd.plantuml" => {
                return "plantuml".into()
            }
            "text/vnd.mermaid" | "text/x-mermaid" => return "mermaid".into(),
            "text/vnd.structurizr.dsl"
            | "text/x-structurizr"
            | "application/vnd.structurizr.dsl" => return "dsl".into(),
            "application/vnd.structurizr+json" | "application/json" => return "json".into(),
            _ => {}
        }
    }
    match query_format {
        Some(f) if !f.trim().is_empty() => f.to_ascii_lowercase(),
        _ => "json".into(),
    }
}

#[allow(clippy::result_large_err)]
fn c4_params(headers: &HeaderMap, q: &Params) -> Result<(String, String), Response> {
    let level = q
        .get("level")
        .map(|s| s.as_str())
        .unwrap_or("all")
        .to_string();
    if !C4_LEVELS.contains(&level.as_str()) {
        return Err(json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid 'level' parameter", "allowed": C4_LEVELS }),
        ));
    }
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok());
    let format = resolve_c4_format(accept, q.get("format").map(|s| s.as_str()));
    if !C4_FORMATS.contains(&format.as_str()) {
        return Err(json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid 'format' parameter", "allowed": C4_FORMATS }),
        ));
    }
    Ok((level, format))
}

fn c4_content_type(format: &str) -> &'static str {
    match format {
        "mermaid" => "text/vnd.mermaid; charset=utf-8",
        "plantuml" => "text/vnd.plantuml; charset=utf-8",
        "dsl" => "text/vnd.structurizr.dsl; charset=utf-8",
        // Plain `application/json`, not `application/vnd.structurizr+json`, even though
        // the baseline's source names the latter. It sets that type and then serialises
        // through Javalin's `ctx.json()`, which replaces it -- so the structurizr type
        // the code declares never reaches the wire. The other three formats are written
        // with `ctx.result()`, which leaves the type alone, and so do ship as declared.
        _ => "application/json",
    }
}

async fn graph_c4(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
    headers: HeaderMap,
) -> Response {
    let l = match lease(&s, &gid) {
        Ok(l) => l,
        Err(r) => return r,
    };
    let (level, format) = match c4_params(&headers, &q) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match s.c4_model(&l, &level).await {
        Ok(workspace) => render_c4(&workspace, &format),
        Err(e) => error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

fn render_c4(workspace: &J, format: &str) -> Response {
    let body = match format {
        "mermaid" => crate::c4::render_mermaid(workspace),
        "plantuml" => crate::c4::render_plantuml(workspace),
        "dsl" => crate::c4::render_dsl(workspace),
        _ => pretty(workspace),
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, c4_content_type(format))],
        body,
    )
        .into_response()
}

async fn all_c4(State(s): St, Query(q): Query<Params>, headers: HeaderMap) -> Response {
    let (level, format) = match c4_params(&headers, &q) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let leases = s.registry.acquire_all();
    // Every graph at once: each build has its own blocking thread, and the graphs
    // that are already warm answer immediately.
    let mut pending = tokio::task::JoinSet::new();
    for (i, l) in leases.iter().enumerate() {
        let (s, l, level) = (s.clone(), l.clone(), level.clone());
        pending.spawn(async move { (i, s.c4_model(&l, &level).await) });
    }
    let mut built: Vec<Option<Arc<J>>> = vec![None; leases.len()];
    while let Some(next) = pending.join_next().await {
        match next {
            Ok((i, Ok(model))) => built[i] = Some(model),
            Ok((_, Err(e))) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
            Err(e) => return error_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        }
    }
    let models: Vec<(String, Arc<J>)> = leases
        .iter()
        .zip(built)
        .map(|(l, m)| (l.id.clone(), m.expect("every graph was built")))
        .collect();
    if format == "json" {
        let results: Vec<J> = models
            .iter()
            .map(|(id, m)| grouped(id, (**m).clone()))
            .collect();
        return (
            StatusCode::OK,
            // Same as above: the baseline sets a charset here and `ctx.json()` drops it.
            [(header::CONTENT_TYPE, "application/json")],
            pretty(&grouped_envelope(leases.len(), results)),
        )
            .into_response();
    }
    let (prefix, render): (&str, fn(&J) -> String) = match format.as_str() {
        "mermaid" => ("%% graphId: ", crate::c4::render_mermaid),
        "plantuml" => ("' graphId: ", crate::c4::render_plantuml),
        _ => ("// graphId: ", crate::c4::render_dsl),
    };
    let body = models
        .iter()
        .map(|(id, m)| format!("{prefix}{id}\n{}", render(m)))
        .collect::<Vec<_>>()
        .join("\n\n");
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, c4_content_type(&format))],
        body,
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// Cypher
// ---------------------------------------------------------------------------

/// The fields of a JSON request body, parsed once for every reader of them. An empty body,
/// one that is not JSON and one that is not an object have none, and each reader then falls
/// back to the query string. Each reader used to parse the body for itself: four parses of
/// the query text per Cypher request once the page offset joined them (Attempt332).
struct BodyFields(Option<Map<String, J>>);

impl BodyFields {
    fn parse(text: &str) -> serde_json::Result<Self> {
        crate::row_limits::http(text).map(Self)
    }

    /// A request that has no body to read: only the query string speaks.
    fn none() -> Self {
        Self(None)
    }

    fn get(&self, field: &str) -> Option<&J> {
        self.0.as_ref()?.get(field)
    }
}

/// POST prefers a JSON body field, falling back to the query parameter.
fn read_query(body: &BodyFields, q: &Params) -> Option<String> {
    match body.get("query").and_then(|v| v.as_str()) {
        Some(query) => Some(query.to_string()),
        None => q.get("query").cloned(),
    }
}

/// JSON dialect fields take precedence over URL parameters. Invalid values never execute.
#[allow(clippy::result_large_err)]
fn read_dialect(body: &BodyFields, q: &Params) -> Result<CypherDialect, Response> {
    let raw = match body.get("dialect") {
        Some(J::String(s)) => Some(s.as_str()),
        Some(_) => {
            return Err(error_json(
                StatusCode::BAD_REQUEST,
                "'dialect' must be 'graphite' or 'opencypher-m23'",
            ))
        }
        None => q.get("dialect").map(String::as_str),
    };
    raw.map(str::parse)
        .unwrap_or(Ok(CypherDialect::default()))
        .map_err(|e: String| error_json(StatusCode::BAD_REQUEST, &e))
}

#[allow(clippy::result_large_err)]
fn read_timeout(body: &BodyFields, q: &Params) -> Result<Option<u64>, Response> {
    const BAD: &str = "'timeoutMs' must be a positive integer";
    let raw: Option<String> = match body.get("timeoutMs") {
        Some(J::Null) | None => q.get("timeoutMs").cloned(),
        Some(J::Number(n)) => Some(n.to_string()),
        Some(J::String(s)) => Some(s.clone()),
        Some(_) => return Err(error_json(StatusCode::BAD_REQUEST, BAD)),
    };
    match raw {
        None => Ok(None),
        Some(s) => match s.parse::<i64>() {
            Ok(v) if v > 0 => Ok(Some(v as u64)),
            _ => Err(error_json(StatusCode::BAD_REQUEST, BAD)),
        },
    }
}

fn cypher_error_response(e: &CypherError, timeout_millis: u64) -> Response {
    let (status, code) = match e {
        CypherError::Timeout(_) => (StatusCode::GATEWAY_TIMEOUT, "cypher_query_timeout"),
        CypherError::Cancelled => (StatusCode::SERVICE_UNAVAILABLE, "cypher_query_cancelled"),
        CypherError::BudgetExceeded(_) => {
            (StatusCode::TOO_MANY_REQUESTS, "cypher_work_budget_exceeded")
        }
        _ => (StatusCode::BAD_REQUEST, "cypher_query_failed"),
    };
    let mut body = Map::new();
    body.insert("error".into(), J::String(e.to_string()));
    body.insert("code".into(), J::String(code.into()));
    if matches!(e, CypherError::Timeout(_)) {
        body.insert("timeoutMs".into(), json!(timeout_millis));
    }
    json_response(status, J::Object(body))
}

/// Render a result set as `{columns, rows, rowCount}`.
/// A Cypher result serialized straight to JSON, without building a `Value` tree first.
///
/// This replaced a two-pass path that materialised every row into a `serde_json::Map`
/// and then pretty-printed the resulting tree: two walks, a `String` clone of every
/// column name for every row, and a `serde_json::Value` for every field. For a
/// `LIMIT 200` query over five columns that was a thousand map insertions and two
/// thousand allocations to emit sixty-eight kilobytes.
///
/// This writes the same structure in one pass. Scalars go straight to the serializer,
/// which is where the saving is: a string field becomes a `serialize_str` of borrowed
/// bytes rather than a `String` allocated into a tree and dropped after printing.
/// Composite values (nodes, relationships, paths, maps, lists) still go through
/// `materialize`, which is where the shape is defined and where correctness lives.
///
/// The bytes must stay identical, so the emission order is the emission order below:
/// visible values in projection order, then `$metadata` when cross-graph.
struct ResultBody<'a> {
    result: &'a QueryResult,
    ex: &'a Executor,
    extra: &'a [(&'a str, J)],
}

struct RowBody<'a> {
    row: &'a graphite_cypher::engine::Row,
    ex: &'a Executor,
}

struct ValueBody<'a> {
    value: Option<&'a graphite_cypher::value::Value>,
    ex: &'a Executor,
}

impl serde::Serialize for ValueBody<'_> {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        use graphite_cypher::value::Value as V;
        match self.value {
            None | Some(V::Null) => ser.serialize_none(),
            Some(V::Bool(b)) => ser.serialize_bool(*b),
            Some(V::Int(i)) => ser.serialize_i64(*i),
            Some(V::Str(s)) => ser.serialize_str(s),
            // Floats and every composite shape keep the materialiser's definition of
            // themselves: Kotlin's float formatting and the node/edge field order are
            // not worth restating here.
            Some(other) => materialize(other, self.ex).serialize(ser),
        }
    }
}

impl serde::Serialize for RowBody<'_> {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let cross = self.ex.cross;
        let mut m = ser.serialize_map(None)?;
        // Graphite UNION keeps the first branch's header. Each projected IndexMap
        // carries its own aliases, including any introduced by later branches.
        for (name, value) in self.row {
            if graphite_cypher::engine::pipeline::is_internal_key(name)
                || matches!(value, graphite_cypher::value::Value::Null)
            {
                continue;
            }
            m.serialize_entry(
                name,
                &ValueBody {
                    value: Some(value),
                    ex: self.ex,
                },
            )?;
        }
        if cross {
            m.serialize_entry(
                "$metadata",
                &serde_json::json!({ "graphIds": QueryResult::graph_ids(self.row) }),
            )?;
        }
        m.end()
    }
}

/// One compact row: the values in column order, plus its graph for provenance.
struct CompactRowBody<'a> {
    columns: &'a [String],
    values: &'a [graphite_cypher::value::Value],
    graph_id: Option<&'a str>,
    ex: &'a Executor,
}

impl serde::Serialize for CompactRowBody<'_> {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = ser.serialize_map(None)?;
        for (c, v) in self.columns.iter().zip(self.values) {
            if matches!(v, graphite_cypher::value::Value::Null) {
                continue;
            }
            m.serialize_entry(
                c,
                &ValueBody {
                    value: Some(v),
                    ex: self.ex,
                },
            )?;
        }
        if let Some(g) = self.graph_id {
            // A row from one source names exactly that graph, as the row path does.
            m.serialize_entry("$metadata", &CompactMeta { graph_ids: [g] })?;
        }
        m.end()
    }
}

/// `{"graphIds":[g]}` written straight to the output: building it as a
/// `serde_json::Value` first cost a map, a key and a vector per row.
#[derive(serde::Serialize)]
struct CompactMeta<'a> {
    #[serde(rename = "graphIds")]
    graph_ids: [&'a str; 1],
}

impl serde::Serialize for ResultBody<'_> {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = ser.serialize_map(Some(3 + self.extra.len()))?;
        m.serialize_entry("columns", &self.result.columns)?;
        let count = match &self.result.compact {
            Some(c) => {
                let rows: Vec<CompactRowBody> = c
                    .values
                    .iter()
                    .zip(&c.graph_ids)
                    .map(|(values, gid)| CompactRowBody {
                        columns: &self.result.columns,
                        values,
                        graph_id: self.ex.cross.then(|| gid.as_ref()),
                        ex: self.ex,
                    })
                    .collect();
                m.serialize_entry("rows", &rows)?;
                c.values.len()
            }
            None => {
                let rows: Vec<RowBody> = self
                    .result
                    .rows
                    .iter()
                    .map(|row| RowBody { row, ex: self.ex })
                    .collect();
                m.serialize_entry("rows", &rows)?;
                self.result.rows.len()
            }
        };
        m.serialize_entry("rowCount", &count)?;
        for (k, v) in self.extra {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

/// Serialize a result body compactly.
///
/// The baseline pretty-prints every Cypher response (Gson `setPrettyPrinting`), and so
/// did this server until the cost was measured: two hundred rows of five short strings
/// came to 68KB, most of it indentation, and serializing and shipping it was a third
/// of the request. Nothing consumes the whitespace -- the web UI and every client parse
/// the body -- so the wire format is now compact. The differential suite compares JSON
/// responses structurally and is unaffected; the CLI's `json` output keeps its
/// Gson-compatible pretty form, since that is compared byte for byte.
fn result_body(r: &QueryResult, ex: &Executor, extra: &[(&str, J)]) -> String {
    serde_json::to_string(&ResultBody {
        result: r,
        ex,
        extra,
    })
    .unwrap_or_else(|_| "null".into())
}

async fn cypher_one(
    State(s): St,
    AxPath(gid): AxPath<String>,
    Query(q): Query<Params>,
    body: String,
) -> Response {
    let body = match BodyFields::parse(&body) {
        Ok(body) => body,
        Err(_) => return cypher_request_error("Invalid JSON field in Cypher request"),
    };
    let dialect = match read_dialect(&body, &q) {
        Ok(d) => d,
        Err(r) => return r,
    };
    let l = match s.registry.acquire(&gid) {
        Ok(Some(l)) => l,
        Ok(None) => return error_json(StatusCode::NOT_FOUND, "Graph not loaded"),
        Err(e) => return error_json(StatusCode::BAD_REQUEST, &e),
    };
    let query = match read_query(&body, &q) {
        Some(query) => query,
        None => return text(StatusCode::BAD_REQUEST, "Missing 'query' parameter"),
    };
    let timeout = match read_timeout(&body, &q) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let limit = match read_row_limit(&body, &q, "limit", DEFAULT_CYPHER_ROW_LIMIT) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let offset = match read_offset(&body, &q) {
        Ok(o) => o,
        Err(r) => return r,
    };
    run_cypher(
        s,
        CypherSources::Leases(vec![l]),
        false,
        query,
        dialect,
        limit,
        offset,
        timeout,
        vec![],
    )
    .await
}

async fn cypher_all(State(s): St, Query(q): Query<Params>, body: String) -> Response {
    let body = match BodyFields::parse(&body) {
        Ok(body) => body,
        Err(_) => return cypher_request_error("Invalid JSON field in Cypher request"),
    };
    let dialect = match read_dialect(&body, &q) {
        Ok(d) => d,
        Err(r) => return r,
    };
    let query = match read_query(&body, &q) {
        Some(query) if !query.trim().is_empty() => query.trim().to_string(),
        _ => return text(StatusCode::BAD_REQUEST, "Missing 'query' parameter"),
    };
    let timeout = match read_timeout(&body, &q) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let (sources, edges) = s.registry.query_snapshot();
    let count = sources.len();
    let limit = match read_row_limit(&body, &q, "limit", DEFAULT_CYPHER_ROW_LIMIT) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let offset = match read_offset(&body, &q) {
        Ok(o) => o,
        Err(r) => return r,
    };
    run_cypher(
        s,
        CypherSources::Shared(sources, edges),
        true,
        query,
        dialect,
        limit,
        offset,
        timeout,
        vec![("graphCount", json!(count))],
    )
    .await
}

async fn cypher_graphs(State(s): St, Query(q): Query<Params>, body: String) -> Response {
    let body = match BodyFields::parse(&body) {
        Ok(body) => body,
        Err(_) => return cypher_request_error("Invalid JSON field in Cypher request"),
    };
    let dialect = match read_dialect(&body, &q) {
        Ok(d) => d,
        Err(r) => return r,
    };
    let obj = body.0.as_ref();
    let query = match read_query(&body, &q) {
        Some(query) if !query.trim().is_empty() => query.trim().to_string(),
        _ => return cypher_request_error("Missing 'query' parameter"),
    };
    let all_graphs = obj
        .and_then(|o| o.get("allGraphs"))
        .map(json_truthy)
        .unwrap_or_else(|| q.get("allGraphs").map(|s| truthy(s)).unwrap_or(false));
    let mut ids: Vec<String> = Vec::new();
    if let Some(o) = obj {
        match o.get("graphs") {
            Some(J::Array(a)) => {
                for v in a {
                    match v.as_str() {
                        Some(s) => ids.push(s.to_string()),
                        None => return cypher_request_error("Invalid 'graphs' field"),
                    }
                }
            }
            Some(J::String(s)) => ids.extend(split_ids(s)),
            Some(_) => return cypher_request_error("Invalid 'graphs' field"),
            None => {}
        }
        if let Some(J::String(s)) = o.get("graph") {
            ids.push(s.clone());
        }
    }
    if ids.is_empty() {
        for key in ["graph", "graphs"] {
            if let Some(raw) = q.get(key) {
                ids.extend(split_ids(raw));
            }
        }
    }
    let mut dedup = std::collections::HashSet::new();
    if !ids.iter().all(|i| dedup.insert(i.clone())) {
        return cypher_request_error("Graph ids must be unique");
    }
    if all_graphs != ids.is_empty() {
        return cypher_request_error(
            "Specify exactly one of 'allGraphs=true' or a non-empty 'graphs' list",
        );
    }
    let leases = if all_graphs {
        s.registry.acquire_all()
    } else {
        match s.registry.acquire_ids(&ids) {
            Ok(l) => l,
            Err(GraphAcquireError::NotLoaded(id)) => {
                return error_json(StatusCode::NOT_FOUND, &format!("Graph not loaded: {id}"))
            }
            Err(GraphAcquireError::Invalid(e)) => return cypher_request_error(&e),
        }
    };
    let mode = obj
        .and_then(|o| o.get("mode"))
        .and_then(|v| v.as_str())
        .or_else(|| q.get("mode").map(|s| s.as_str()))
        .unwrap_or("cross-graph")
        .to_string();
    let fanout = match mode.as_str() {
        "" | "cross-graph" | "cross_graph" | "crossgraph" => false,
        "fanout" | "fan-out" | "fan_out" => true,
        other => {
            return cypher_request_error(&format!(
                "Invalid query mode '{other}'. Expected 'cross-graph' or 'fanout'"
            ))
        }
    };
    let timeout = match read_timeout(&body, &q) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let limit = match read_row_limit(&body, &q, "limit", DEFAULT_CYPHER_ROW_LIMIT) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let graph_ids: Vec<String> = leases.iter().map(|l| l.id.clone()).collect();
    if !fanout {
        if obj.and_then(|o| o.get("perGraphLimit")).is_some() || q.contains_key("perGraphLimit") {
            return cypher_request_error("perGraphLimit is only valid in fanout mode");
        }
        if obj.and_then(|o| o.get("includeGraphRows")).is_some()
            || q.contains_key("includeGraphRows")
        {
            return cypher_request_error("includeGraphRows is only valid in fanout mode");
        }
        let count = leases.len();
        let offset = match read_offset(&body, &q) {
            Ok(o) => o,
            Err(r) => return r,
        };
        return run_cypher(
            s,
            CypherSources::Leases(leases),
            true,
            query,
            dialect,
            limit,
            offset,
            timeout,
            vec![
                ("mode", json!("cross-graph")),
                ("graphs", json!(graph_ids)),
                ("graphCount", json!(count)),
                ("limit", json!(limit)),
            ],
        )
        .await;
    }
    // Fanout pages are per graph, which one offset cannot name: refuse it rather than
    // answer the first page to a caller asking for a later one.
    if obj.and_then(|o| o.get("offset")).is_some() || q.contains_key("offset") {
        return cypher_request_error("offset is only valid in cross-graph mode");
    }
    let per_graph = match read_row_limit(
        &body,
        &q,
        "perGraphLimit",
        default_per_graph_limit(leases.len(), limit),
    ) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let include_rows = obj
        .and_then(|o| o.get("includeGraphRows"))
        .map(json_truthy)
        .unwrap_or_else(|| {
            q.get("includeGraphRows")
                .map(|s| truthy(s))
                .unwrap_or(false)
        });
    run_fanout(
        s,
        leases,
        query,
        dialect,
        limit,
        per_graph,
        include_rows,
        timeout,
    )
    .await
}

fn cypher_request_error(message: &str) -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({ "error": message, "code": "cypher_query_failed" }),
    )
}

fn truthy(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on"
    )
}

fn json_truthy(v: &J) -> bool {
    match v {
        J::Bool(b) => *b,
        J::String(s) => truthy(s),
        J::Number(n) => n.as_i64() == Some(1),
        _ => false,
    }
}

fn split_ids(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn default_per_graph_limit(graph_count: usize, limit: i64) -> i64 {
    if graph_count == 0 {
        return limit;
    }
    (limit + graph_count as i64 - 1) / graph_count as i64
}

/// Only the all-graphs route already owns its query sources. Other routes keep
/// constructing their sources after acquiring a permit, as before.
enum CypherSources {
    Leases(Vec<GraphLease>),
    Shared(
        Vec<Source>,
        Arc<graphite_cypher::engine::partition::EdgePartitions>,
    ),
}

/// Run a query on the blocking pool under a guard permit.
#[allow(clippy::too_many_arguments)]
async fn run_cypher(
    s: Arc<AppState>,
    sources: CypherSources,
    cross: bool,
    query: String,
    dialect: CypherDialect,
    limit: i64,
    offset: usize,
    timeout: Option<u64>,
    extra: Vec<(&'static str, J)>,
) -> Response {
    // Rows before the page are matched and held to be skipped, so the window, not the
    // page, is what a request costs in memory; it is bounded before any work starts.
    let page = limit.max(0) as usize;
    let window = offset.saturating_add(page);
    if window > MAX_CYPHER_PAGE_WINDOW {
        return error_json(
            StatusCode::BAD_REQUEST,
            &format!(
                "'offset' + 'limit' is {window}; a page must end within the first {MAX_CYPHER_PAGE_WINDOW} rows of a result. \
                 Narrow the query instead, for example ORDER BY a key and WHERE key > the last one seen"
            ),
        );
    }
    let permit = match s.guard.try_acquire(timeout) {
        Ok(p) => p,
        Err(limit) => return concurrency_limit_response(limit),
    };
    let timeout_millis = permit.timeout_millis;
    #[cfg(test)]
    let before_execute = s.cypher_before_execute.clone();
    let result = crate::query_job::run(permit, move |permit| {
        let cancel = permit.cancel.clone();
        #[cfg(test)]
        let cancel = {
            let mut cancel = cancel;
            if let Some(hook) = before_execute {
                hook(&mut cancel, timeout_millis);
            }
            cancel
        };
        let executor = match sources {
            CypherSources::Shared(sources, edges) => {
                Executor::new(sources, cross).with_edge_partitions(edges)
            }
            CypherSources::Leases(leases) => Executor::new(
                leases
                    .into_iter()
                    .map(|lease| Source {
                        id: Arc::from(lease.id.as_str()),
                        graph: lease.graph,
                    })
                    .collect(),
                cross,
            ),
        };
        let executor = executor
            .with_dialect(dialect)
            .with_cancel(cancel)
            .with_compact()
            .with_probe();
        // A page runs the query to `offset + limit` rows and drops the first `offset`. The
        // engine's probe matches one row past that window, the only lookahead: a row it finds
        // is the next page's first when the window cut the rows (`window_cut`), and no page
        // when the query's own LIMIT did. Pages of a query without ORDER BY follow the
        // engine's row order, which is stable for one graph set.
        let mut result = executor.execute(&query, Some(window))?;
        // The rows this request consumed, counted rather than assumed from `offset`: a page
        // past the end has consumed every row there is.
        let consumed = row_count(&result);
        drop_leading_rows(&mut result, offset);
        let returned = row_count(&result);
        let mut extra = extra;
        extra.push(("total", total_json(consumed, result.more)));
        let paged = page > 0 && executor.window_cut();
        if offset > 0 || paged {
            extra.push(("offset", json!(offset)));
            extra.push((
                "nextOffset",
                if paged {
                    json!(offset + returned)
                } else {
                    J::Null
                },
            ));
        }
        Ok((
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            result_body(&result, &executor, &extra),
        )
            .into_response())
    })
    .await;
    query_job_response(result, timeout_millis)
}

fn row_count(result: &graphite_cypher::engine::QueryResult) -> usize {
    result
        .compact
        .as_ref()
        .map_or(result.rows.len(), |compact| compact.values.len())
}

/// Removes the first `offset` rows of a result, in whichever representation it holds them.
fn drop_leading_rows(result: &mut graphite_cypher::engine::QueryResult, offset: usize) {
    if offset == 0 {
        return;
    }
    if let Some(compact) = result.compact.as_mut() {
        let n = offset.min(compact.values.len());
        compact.values.drain(..n);
        let m = offset.min(compact.graph_ids.len());
        compact.graph_ids.drain(..m);
    }
    let n = offset.min(result.rows.len());
    result.rows.drain(..n);
}

/// Only omitted limits use the quota. Invalid counts must never expand a request.
#[allow(clippy::result_large_err)]
fn read_row_limit(body: &BodyFields, q: &Params, key: &str, default: i64) -> Result<i64, Response> {
    let value = match body.get(key) {
        Some(J::Number(n)) => json_integer(n),
        Some(J::Null) | None => match q.get(key) {
            None => return Ok(default),
            Some(s) => s.parse().ok(),
        },
        Some(_) => None,
    };
    value
        .filter(|n| (0..=MAX_CYPHER_ROW_LIMIT).contains(n))
        .ok_or_else(|| {
            cypher_request_error(&format!(
                "{key} must be an integer between 0 and {MAX_CYPHER_ROW_LIMIT}"
            ))
        })
}

/// `offset`: the number of leading rows a page skips, from the JSON body or the query
/// string; absent means the first page.
#[allow(clippy::result_large_err)]
fn read_offset(body: &BodyFields, q: &Params) -> Result<usize, Response> {
    const BAD: &str = "'offset' must be a non-negative integer";
    let raw = match body.get("offset") {
        None | Some(J::Null) => q.get("offset").cloned(),
        Some(J::Number(n)) => Some(n.to_string()),
        Some(J::String(s)) => Some(s.clone()),
        Some(_) => return Err(error_json(StatusCode::BAD_REQUEST, BAD)),
    };
    match raw {
        None => Ok(0),
        Some(s) => match s.parse::<u64>() {
            Ok(v) if v <= MAX_CYPHER_PAGE_WINDOW as u64 => Ok(v as usize),
            Ok(v) => Err(error_json(
                StatusCode::BAD_REQUEST,
                &format!(
                    "'offset' is {v}; a page must end within the first {MAX_CYPHER_PAGE_WINDOW} rows of a result"
                ),
            )),
            _ => Err(error_json(StatusCode::BAD_REQUEST, BAD)),
        },
    }
}

/// The last row a Cypher page may reach: ten times the largest page. Paging past it
/// would hold every earlier row in memory to skip it.
pub(crate) const MAX_CYPHER_PAGE_WINDOW: usize = 50_000;

/// The `total` of a Cypher response, in the shape Elasticsearch gives `hits.total`:
/// `{"value": n, "relation": "eq"}` when `returned` is every row, and
/// `{"value": returned + 1, "relation": "gte"}` when the engine's probe saw a row past
/// the limit, so `value` is a lower bound. The engine matches one row past each
/// trailing literal LIMIT to know; nothing is counted.
pub fn total_json(returned: usize, more: bool) -> J {
    if more {
        json!({ "value": returned + 1, "relation": "gte" })
    } else {
        json!({ "value": returned, "relation": "eq" })
    }
}

/// Fanout: run the query once per graph and concatenate, injecting a `graphId` column.
#[allow(clippy::too_many_arguments)]
async fn run_fanout(
    s: Arc<AppState>,
    leases: Vec<GraphLease>,
    query: String,
    dialect: CypherDialect,
    limit: i64,
    per_graph: i64,
    include_rows: bool,
    timeout: Option<u64>,
) -> Response {
    let permit = match s.guard.try_acquire(timeout) {
        Ok(p) => p,
        Err(l) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::RETRY_AFTER, "1"),
                ],
                pretty(&json!({ "error": l.message(), "code": "cypher_concurrency_limit" })),
            )
                .into_response();
        }
    };
    let timeout_millis = permit.timeout_millis;
    let graph_count = leases.len();
    let outcome = crate::query_job::run(permit, move |permit| {
        let mut remaining = limit;
        // Whether any graph had rows past its limit, or a graph was not queried at all.
        let mut more = false;
        let mut total_value = 0usize;
        let mut per_graph_out: Vec<J> = Vec::new();
        let mut all_rows: Vec<J> = Vec::new();
        let mut columns: Vec<String> = vec!["graphId".to_string()];
        let mut queried = 0usize;
        for l in leases {
            if remaining <= 0 {
                more = true;
                break;
            }
            let ex = Executor::single(l.id.as_str(), l.graph.clone())
                .with_dialect(dialect)
                .with_cancel(permit.cancel.clone())
                .with_union_columns()
                .with_probe();
            let take = per_graph.min(remaining).max(0) as usize;
            let r = ex.execute(&query, Some(take))?;
            queried += 1;
            more |= r.more;
            total_value += r.rows.len() + usize::from(r.more);
            for c in &r.columns {
                if c == "graphId" {
                    return Ok(cypher_request_error(
                        "Fanout reserves 'graphId' for the source graph. Use a different projection alias.",
                    ));
                }
                if !columns.contains(c) {
                    columns.push(c.clone());
                }
            }
            let rows: Vec<J> = r
                .rows
                .iter()
                .map(|row| {
                    // `graphId` is always the first column and always the group's id.
                    let mut obj = Map::new();
                    obj.insert("graphId".into(), J::String(l.id.clone()));
                    for c in &r.columns {
                        if let Some(value) = row.get(c) {
                            obj.insert(c.clone(), materialize(value, &ex));
                        }
                    }
                    J::Object(obj)
                })
                .collect();
            remaining -= rows.len() as i64;
            let mut entry = Map::new();
            entry.insert("graphId".into(), J::String(l.id.clone()));
            entry.insert("columns".into(), json!(r.columns));
            entry.insert("rowCount".into(), json!(rows.len()));
            entry.insert("total".into(), total_json(rows.len(), r.more));
            if include_rows {
                entry.insert("rows".into(), J::Array(rows.clone()));
            }
            per_graph_out.push(J::Object(entry));
            all_rows.extend(rows);
        }
        Ok(ok_json(json!({
            "columns": columns,
            "rows": all_rows,
            "rowCount": all_rows.len(),
            "graphCount": graph_count,
            "queriedGraphCount": queried,
            "perGraphLimit": per_graph,
            "limit": limit,
            "truncated": more,
            "total": json!({
                "value": total_value,
                "relation": if more { "gte" } else { "eq" },
            }),
            "graphs": per_graph_out,
            "mode": "fanout",
        })))
    })
    .await;
    query_job_response(outcome, timeout_millis)
}

fn query_job_response(
    result: Result<Response, crate::query_job::QueryJobError>,
    timeout_millis: u64,
) -> Response {
    match result {
        Ok(response) => response,
        Err(crate::query_job::QueryJobError::Query(error)) => {
            cypher_error_response(&error, timeout_millis)
        }
        Err(crate::query_job::QueryJobError::Failed) => {
            error_json(StatusCode::INTERNAL_SERVER_ERROR, "Query execution failed")
        }
    }
}

// ---------------------------------------------------------------------------
// Spec, metrics, static assets
// ---------------------------------------------------------------------------

async fn openapi(State(s): St) -> Response {
    ok_json(crate::openapi::build_openapi(&s.version))
}

/// Render a double the way Micrometer's Prometheus exposition does.
///
/// The client library formats through Java's `Double.toString`, whose visible habit is
/// that an integral value still carries a fractional part: a bucket count is `3.0`, not
/// `3`, and a boundary is `0.01` and `120.0`. Prometheus parses either, but a scrape
/// diffed against the Kotlin server's should not differ on punctuation.
///
/// Java switches to scientific notation outside `[1e-3, 1e7)` where this stays decimal.
/// That range is only reachable by the value columns — a sum, a max — which are
/// wall-clock dependent and cannot be compared between two servers in any case; every
/// constant this emits, bucket boundaries included, renders identically.
fn prometheus_double(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_string();
    }
    if v.is_infinite() {
        return if v > 0.0 { "+Inf" } else { "-Inf" }.to_string();
    }
    let s = format!("{v}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

async fn metrics(State(s): St) -> Response {
    let m = &s.guard.metrics;
    let mut out = String::new();
    // Families in Micrometer's own order, which is by meter name: `graphite.cypher.
    // queries.active`, `.limit`, `.rejected`, then `graphite.cypher.query.duration`.
    // Ordering is not semantically meaningful to Prometheus, but it makes a scrape
    // diffable against the Kotlin server's line for line.
    out.push_str(
        "# HELP graphite_cypher_queries_active Accepted Cypher queries that have not completed\n",
    );
    out.push_str("# TYPE graphite_cypher_queries_active gauge\n");
    out.push_str(&format!(
        "graphite_cypher_queries_active {}\n",
        prometheus_double(m.active.load(std::sync::atomic::Ordering::Relaxed) as f64)
    ));
    out.push_str("# HELP graphite_cypher_queries_limit Maximum concurrent Cypher queries\n");
    out.push_str("# TYPE graphite_cypher_queries_limit gauge\n");
    out.push_str(&format!(
        "graphite_cypher_queries_limit {}\n",
        prometheus_double(s.guard.max_concurrent as f64)
    ));
    out.push_str("# HELP graphite_cypher_queries_rejected_total Cypher queries rejected by the concurrency guard\n");
    out.push_str("# TYPE graphite_cypher_queries_rejected_total counter\n");
    out.push_str(&format!(
        "graphite_cypher_queries_rejected_total {}\n",
        prometheus_double(m.rejected.load(std::sync::atomic::Ordering::Relaxed) as f64)
    ));
    // A Micrometer `Timer` carrying service level objectives scrapes as a histogram: one
    // cumulative `_bucket` series per boundary plus `+Inf`, then `_count` and `_sum`, and
    // a separate `_max` gauge family. Emitting it as a summary left every latency panel
    // bound to `_bucket` empty against this server.
    //
    // Counts are written as integers and everything else as a double, which looks
    // inconsistent but is exactly what the client library does: bucket and `_count` go
    // through `writeLong`, sums and gauges through `Double.toString`.
    out.push_str("# HELP graphite_cypher_query_duration_seconds Cypher query execution time\n");
    out.push_str("# TYPE graphite_cypher_query_duration_seconds histogram\n");
    for (outcome, count, nanos) in m.snapshot() {
        let (buckets, _) = m.histogram(outcome);
        for (slo, at_or_below) in crate::guard::DURATION_SLO_NANOS.iter().zip(buckets) {
            out.push_str(&format!(
                "graphite_cypher_query_duration_seconds_bucket{{outcome=\"{}\",le=\"{}\"}} {}\n",
                outcome.tag(),
                prometheus_double(*slo as f64 / 1e9),
                at_or_below
            ));
        }
        out.push_str(&format!(
            "graphite_cypher_query_duration_seconds_bucket{{outcome=\"{}\",le=\"+Inf\"}} {}\n",
            outcome.tag(),
            count
        ));
        out.push_str(&format!(
            "graphite_cypher_query_duration_seconds_count{{outcome=\"{}\"}} {}\n",
            outcome.tag(),
            count
        ));
        out.push_str(&format!(
            "graphite_cypher_query_duration_seconds_sum{{outcome=\"{}\"}} {}\n",
            outcome.tag(),
            prometheus_double(nanos as f64 / 1e9)
        ));
    }
    out.push_str("# HELP graphite_cypher_query_duration_seconds_max Cypher query execution time\n");
    out.push_str("# TYPE graphite_cypher_query_duration_seconds_max gauge\n");
    for (outcome, _, _) in m.snapshot() {
        let (_, max_nanos) = m.histogram(outcome);
        out.push_str(&format!(
            "graphite_cypher_query_duration_seconds_max{{outcome=\"{}\"}} {}\n",
            outcome.tag(),
            prometheus_double(max_nanos as f64 / 1e9)
        ));
    }
    // The Kotlin server gets these from Micrometer's JVM and system binders, most of
    // which describe a JVM and have no counterpart here. These two do: they describe the
    // process, and a dashboard panel bound to either one works against both. Their HELP
    // text is this server's own -- Micrometer's says "the Java virtual machine", which
    // would be a false statement on this binary.
    out.push_str("# HELP process_start_time_seconds Start time of the process since unix epoch.\n");
    out.push_str("# TYPE process_start_time_seconds gauge\n");
    out.push_str(&format!(
        "process_start_time_seconds {}\n",
        prometheus_double(s.start_time_epoch_seconds)
    ));
    out.push_str("# HELP process_uptime_seconds The uptime of the process\n");
    out.push_str("# TYPE process_uptime_seconds gauge\n");
    out.push_str(&format!(
        "process_uptime_seconds {}\n",
        prometheus_double(s.started.elapsed().as_secs_f64())
    ));
    out.push_str(&crate::metrics::render(&s, &prometheus_double));
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        out,
    )
        .into_response()
}

/// The web UI is compiled into the binary so the server is a single file.
const INDEX_HTML: &str = include_str!("../web/index.html");
const APP_JS: &str = include_str!("../web/app.js");
const UI_STATE_JS: &str = include_str!("../web/ui-state.js");
const STYLE_CSS: &str = include_str!("../web/style.css");

/// A weak validator for an embedded asset, derived from its bytes.
///
/// Ktor serves these from the jar with an ETag and `Cache-Control: max-age=0`, so a
/// browser revalidates on every load and gets a 304 rather than the body. Without one
/// the same reload re-downloads all four assets, about 58 KB. The value is opaque, so
/// it need not — and cannot — match Ktor's; only the revalidation behaviour matters.
fn asset_etag(body: &'static str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    body.hash(&mut h);
    format!("W/\"{:x}-{:x}\"", body.len(), h.finish())
}

fn asset(headers: &HeaderMap, content_type: &'static str, body: &'static str) -> Response {
    let etag = asset_etag(body);
    // `If-None-Match` may carry a list; a match on any entry means unchanged.
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|c| c.trim() == etag));
    let builder = Response::builder()
        // No charset: Ktor sends a bare `text/html`, `text/javascript`, `text/css`.
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "max-age=0")
        .header(header::ETAG, &etag);
    if unchanged {
        return builder
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .unwrap();
    }
    builder
        .status(StatusCode::OK)
        .body(Body::from(body))
        .unwrap()
}

async fn index(headers: HeaderMap) -> Response {
    asset(&headers, "text/html", INDEX_HTML)
}
async fn app_js(headers: HeaderMap) -> Response {
    asset(&headers, "text/javascript", APP_JS)
}
async fn ui_state_js(headers: HeaderMap) -> Response {
    asset(&headers, "text/javascript", UI_STATE_JS)
}
async fn style_css(headers: HeaderMap) -> Response {
    asset(&headers, "text/css", STYLE_CSS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sealed graph with eight string constants and a hierarchy
    /// `Base <- {Mid, Other}`, `Mid <- {LeafA, LeafB}`, `LeafA` also `implements Api`.
    fn service_fixture() -> (Router, Arc<AppState>, std::path::PathBuf) {
        let (app, state) = metrics_app();
        let dir = std::env::temp_dir().join(format!("graphite-service-{}", uuid::Uuid::new_v4()));
        let nodes: Vec<J> = (0..8)
            .map(|i| json!({"id": i, "kind": "StringConstant", "value": format!("v{i}")}))
            .collect();
        let graph = json!({
            "version": 1, "methods": [], "nodes": nodes, "edges": [],
            "supertypes": [
                {"type": "app.Mid", "supertypes": ["app.Base"]},
                {"type": "app.Other", "supertypes": ["app.Base"]},
                {"type": "app.LeafB", "supertypes": ["app.Mid"]},
                {"type": "app.LeafA", "supertypes": ["app.Mid", "app.Api"]}
            ]
        });
        graphite_storage::interchange::import_json(graph.to_string().as_bytes(), &dir).unwrap();
        state.registry.load("g", &dir, None).unwrap();
        (app, state, dir)
    }

    #[tokio::test]
    async fn graph_listing_keeps_snapshot_totals_across_unload_and_replacement() {
        let (app, state, dir) = service_fixture();
        let registry = &state.registry;
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../storage/fixtures/importer-graph");
        registry.load("h", &fixture, None).unwrap();
        let (status, before) = get_json(&app, "/api/graphs").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(before["count"], 2);
        // Pause between taking the list and rendering it, without relying on thread timing.
        let snapshot = registry.list();
        registry.unload("g").unwrap();
        registry.load("h", &dir, None).unwrap();
        let retained = graph_listing(registry, &snapshot);
        let (_, current) = get_json(&app, "/api/graphs").await;
        assert_eq!(current["count"], 1);
        assert_eq!(current["graphs"][0]["id"], "h");
        assert_eq!(
            current["totals"],
            json!({"nodes":8, "edges":0, "methods":0, "callSites":0})
        );
        for key in ["nodes", "edges", "methods", "callSites"] {
            let sum: i64 = retained["graphs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry[key].as_i64().unwrap())
                .sum();
            assert!(sum > 0, "{key}");
            assert_eq!(retained["totals"][key], sum, "{key}");
        }
        assert_eq!(retained, before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    async fn get_json(app: &Router, uri: &str) -> (StatusCode, J) {
        use tower::ServiceExt;
        let response = app
            .clone()
            .oneshot(axum::http::Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(J::Null))
    }

    async fn union_page(
        app: &Router,
        query: &str,
        dialect: &str,
        limit: usize,
        offset: usize,
    ) -> (StatusCode, J) {
        use tower::ServiceExt;
        let request =
            axum::http::Request::post(format!("/api/cypher?limit={limit}&offset={offset}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"query":query,"dialect":dialect}).to_string(),
                ))
                .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn assert_union_pages(
        app: &Router,
        query: &str,
        dialect: &str,
        column: &str,
        expected: [J; 2],
    ) {
        let mut joined = Vec::new();
        for (limit, offset) in [(10, 0), (1, 0), (1, 1)] {
            let (status, body) = union_page(app, query, dialect, limit, offset).await;
            assert_eq!(status, StatusCode::OK, "{query} {body}");
            assert_eq!(body["columns"], json!([column]));
            let rows = body["rows"].as_array().unwrap();
            assert_eq!(body["rowCount"], rows.len());
            if limit == 10 {
                assert_eq!(rows, &expected, "{query}");
            } else {
                assert_eq!(
                    rows,
                    &expected[offset..offset + 1],
                    "{query} offset {offset}"
                );
                joined.extend_from_slice(rows);
            }
            assert_eq!(
                body["nextOffset"],
                if offset + limit < 2 {
                    json!(1)
                } else {
                    J::Null
                }
            );
        }
        assert_eq!(joined, expected);
    }

    #[tokio::test]
    async fn union_pages_keep_dynamic_aliases_without_null_or_internal_keys() {
        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        for op in ["UNION ALL", "UNION"] {
            let query = format!("MATCH (n:StringConstant) WHERE n.graphId='g' RETURN n.graphId AS a LIMIT 1 {op} MATCH (n:StringConstant) WHERE n.graphId='h' RETURN n.graphId AS b LIMIT 1");
            let (status, body) = union_page(&app, &query, "opencypher-m23", 10, 0).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert!(body["error"]
                .as_str()
                .unwrap()
                .contains("same column names"));
            assert_union_pages(
                &app,
                &query,
                "graphite",
                "a",
                [
                    json!({"a":"g","$metadata":{"graphIds":["g"]}}),
                    json!({"b":"h","$metadata":{"graphIds":["h"]}}),
                ],
            )
            .await;
        }
        assert_union_pages(
            &app,
            "RETURN 1 AS a UNION ALL RETURN 2 AS b, null AS missing",
            "graphite",
            "a",
            [
                json!({"a":1,"$metadata":{"graphIds":[]}}),
                json!({"b":2,"$metadata":{"graphIds":[]}}),
            ],
        )
        .await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn union_pages_never_clamp_an_intermediate_with_limit() {
        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        for dialect in ["graphite", "opencypher-m23"] {
            for trailing in ["", " LIMIT 1"] {
                let query = format!("UNWIND [1,2] AS i WITH i LIMIT 2 WITH i WHERE i=2 RETURN 'first' AS v{trailing} UNION ALL MATCH (n:StringConstant) WHERE n.graphId='h' RETURN n.graphId AS v LIMIT 1");
                assert_union_pages(
                    &app,
                    &query,
                    dialect,
                    "v",
                    [
                        json!({"v":"first","$metadata":{"graphIds":[]}}),
                        json!({"v":"h","$metadata":{"graphIds":["h"]}}),
                    ],
                )
                .await;
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn compact_union_preserves_rows_provenance_and_pages() {
        use tower::ServiceExt;

        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        let branch = |id: &str, order: &str| {
            format!("MATCH (n:StringConstant) WHERE n.graphId = '{id}' RETURN n.graphId AS graphId {order} LIMIT 2")
        };
        let g = branch("g", "");
        let h = branch("h", "");
        let compact = Executor::new(state.registry.acquire_all_sources(), true).with_compact();
        for q in [&g, &h] {
            assert!(compact.execute(q, Some(10)).unwrap().compact.is_some());
        }
        let ordinary = Executor::new(state.registry.acquire_all_sources(), true).with_probe();
        let row = |id: &str| json!({"graphId":id, "$metadata":{"graphIds":[id]}});
        let rows = [row("g"), row("g"), row("h"), row("h")];
        for (query, expected) in [
            (format!("{g} UNION ALL {h}"), rows.to_vec()),
            (
                format!("{g} UNION ALL {}", branch("h", "ORDER BY graphId")),
                rows.to_vec(),
            ),
            (
                format!("{} UNION ALL {h}", branch("g", "ORDER BY graphId")),
                rows.to_vec(),
            ),
            (format!("{g} UNION {h}"), vec![row("g"), row("h")]),
        ] {
            let result = ordinary.execute(&query, Some(10)).unwrap();
            let reference: J = serde_json::from_str(&result_body(&result, &ordinary, &[])).unwrap();
            assert_eq!(reference["rows"], json!(expected), "{query}");
            for (offset, limit) in [(0, 10), (0, 1), (1, 2), (3, 1)] {
                let request =
                    axum::http::Request::post(format!("/api/cypher?limit={limit}&offset={offset}"))
                        .header("content-type", "application/json")
                        .body(Body::from(json!({"query":query}).to_string()))
                        .unwrap();
                let response = app.clone().oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{query}");
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                let body: J = serde_json::from_slice(&bytes).unwrap();
                let end = expected.len().min(offset + limit);
                let page = &expected[offset.min(end)..end];
                assert_eq!(body["rows"], json!(page), "{query} offset {offset}");
                assert_eq!(body["columns"], reference["columns"]);
                assert_eq!(body["rowCount"], page.len());
                let window = ordinary.execute(&query, Some(offset + limit)).unwrap();
                assert_eq!(body["total"], total_json(end, window.more));
                assert_eq!(body["graphCount"], 2);
                assert_eq!(
                    body["nextOffset"].as_u64(),
                    (end < expected.len()).then_some(end as u64),
                    "{query} {body}"
                );
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn resource_content_requires_every_store_before_returning_matches() {
        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        let uri = "/api/resources/application.yml";
        let conflict = |ids: &[&str]| {
            json!({
                "error": "Persisted resources are unavailable for one or more graphs",
                "results": ids.iter().map(|id| json!({"graphId":id, "error":RESOURCE_STORE_MISSING})).collect::<Vec<_>>()
            })
        };
        // Each reload captures the store as it exists then. Other leases retain their previous contents.
        let add_store = |id: &str, path: &str| {
            let mut bytes = (graphite_storage::io::MAGIC_RESOURCES | 1)
                .to_be_bytes()
                .to_vec();
            bytes.extend(1i32.to_be_bytes());
            for field in [path, "fixture", id] {
                bytes.extend((field.len() as i32).to_be_bytes());
                bytes.extend(field.as_bytes());
            }
            std::fs::write(dir.join("graph.resources"), bytes).unwrap();
            graphite_storage::manifest::GraphManifest::write_dir(&dir).unwrap();
            state.registry.load(id, &dir, None).unwrap();
        };
        assert_eq!(
            get_json(&app, uri).await,
            (StatusCode::CONFLICT, conflict(&["g", "h"]))
        );
        add_store("g", "application.yml");
        for path in ["/api/resources", uri, "/api/resources/absent.yml"] {
            assert_eq!(
                get_json(&app, path).await,
                (StatusCode::CONFLICT, conflict(&["h"])),
                "{path}"
            );
        }
        add_store("h", "config/only-one.yml");
        assert_eq!(
            get_json(&app, "/api/resources/config/only-one.yml").await,
            (
                StatusCode::OK,
                json!({
                    "graphCount":2, "resultGraphCount":1,
                    "results":[{"graphId":"h","data":{"path":"config/only-one.yml",
                        "content":"h","size":1,"source":"fixture","derived":false}}]
                })
            )
        );
        // Listing retains a group for every selected graph, even if its match set is empty.
        let pattern = "config/only-one.yml";
        assert_eq!(
            get_json(&app, "/api/resources?pattern=config/only-one.yml&limit=2").await,
            (
                StatusCode::OK,
                json!({
                    "graphCount":2,"resultGraphCount":2,"results":[
                        {"graphId":"g","data":{"pattern":pattern,"limit":1,"count":0,"resources":[]}},
                        {"graphId":"h","data":{"pattern":pattern,"limit":1,"count":1,
                            "resources":[{"path":pattern,"source":"fixture","derived":false}]}}
                    ]
                })
            )
        );
        add_store("h", "application.yml");
        assert_eq!(
            get_json(&app, "/api/resources/absent.yml").await.0,
            StatusCode::NOT_FOUND
        );
        let (status, body) = get_json(&app, uri).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["graphCount"], 2);
        assert_eq!(body["resultGraphCount"], 2);
        let expected = ["g", "h"].map(|id| {
            json!({"graphId":id, "data":{
                "path":"application.yml","content":id,"size":1,"source":"fixture","derived":false
            }})
        });
        assert_eq!(body["results"], json!(expected));
        std::fs::remove_dir_all(dir).unwrap();
    }

    async fn fanout_response(app: &Router, body: J) -> (StatusCode, J) {
        use tower::ServiceExt;
        let request = axum::http::Request::post("/api/cypher/graphs")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn fanout_checks_every_union_projection_even_without_values() {
        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        for grouped in [false, true] {
            for query in [
                "RETURN 1 AS a UNION ALL RETURN 2 AS graphId",
                "RETURN 1 AS a UNION RETURN null AS graphId",
                "RETURN 1 AS a LIMIT 0 UNION ALL RETURN 2 AS graphId",
                "RETURN 1 AS a UNION ALL RETURN 2 AS graphId LIMIT 0",
                "RETURN 1 AS a UNION ALL RETURN 2 AS graphId UNION ALL RETURN 3 AS a",
            ] {
                for dialect in ["graphite", "opencypher-m23"] {
                    let (status, body) = fanout_response(
                        &app,
                        json!({"graphs":["g","h"],"mode":"fanout",
                        "query":query,"dialect":dialect,"includeGraphRows":grouped}),
                    )
                    .await;
                    assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
                    let reason = if dialect == "graphite" {
                        "graphId"
                    } else {
                        "same column names"
                    };
                    assert!(body["error"].as_str().unwrap().contains(reason), "{body}");
                    assert!(body.get("rows").is_none() && body.get("graphs").is_none());
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn fanout_keeps_safe_branch_aliases_and_renamed_bindings() {
        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        for grouped in [false, true] {
            for op in ["UNION", "UNION ALL"] {
                let query =
                    format!("RETURN 1 AS a {op} WITH 2 AS graphId RETURN graphId AS businessId");
                let (status, body) = fanout_response(
                    &app,
                    json!({"graphs":["g","h"],"mode":"fanout",
                    "query":query,"includeGraphRows":grouped}),
                )
                .await;
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(body["columns"], json!(["graphId", "a", "businessId"]));
                let mut rows = Vec::new();
                for (i, id) in ["g", "h"].iter().enumerate() {
                    let page = [
                        json!({"graphId":id,"a":1}),
                        json!({"graphId":id,"businessId":2}),
                    ];
                    assert_eq!(body["graphs"][i]["columns"], json!(["a", "businessId"]));
                    if grouped {
                        assert_eq!(body["graphs"][i]["rows"], json!(page));
                    } else {
                        assert!(body["graphs"][i].get("rows").is_none());
                    }
                    rows.extend(page);
                }
                assert_eq!(body["rows"], json!(rows));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn fanout_with_no_executed_graphs_returns_no_user_rows() {
        let (app, _state, dir) = service_fixture();
        let (empty, _) = metrics_app();
        for (router, limit, count) in [(&app, 0, 1), (&empty, 10, 0)] {
            let (status, body) = fanout_response(
                router,
                json!({"allGraphs":true,"mode":"fanout",
                "limit":limit,"query":"RETURN 1 AS graphId","includeGraphRows":true}),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["graphCount"], count);
            assert_eq!(body["queriedGraphCount"], 0);
            assert_eq!(body["rowCount"], 0);
            assert_eq!(body["rows"], json!([]));
            assert_eq!(body["graphs"], json!([]));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn fanout_reserves_graph_id_only_for_provenance() {
        use tower::ServiceExt;

        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        for (query, include_rows) in [
            ("RETURN 'business-value' AS graphId", true),
            ("RETURN null AS `graphId`", false),
            ("RETURN 1 AS graphId LIMIT 0", true),
            ("RETURN 'business-value' AS businessId", true),
        ] {
            let request = axum::http::Request::post("/api/cypher/graphs")
                .header("content-type", "application/json")
                .body(Body::from(json!({
                    "graphs":["g","h"], "mode":"fanout", "includeGraphRows":include_rows, "query":query
                }).to_string())).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: J = serde_json::from_slice(&bytes).unwrap();
            if query.contains("businessId") {
                assert_eq!(status, StatusCode::OK, "{body}");
                assert_eq!(body["columns"], json!(["graphId", "businessId"]));
                let rows =
                    ["g", "h"].map(|id| json!({"graphId":id, "businessId":"business-value"}));
                assert_eq!(body["rows"], json!(rows));
                for (i, row) in rows.iter().enumerate() {
                    assert_eq!(body["graphs"][i]["rows"], json!([row]));
                }
            } else {
                assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
                assert_eq!(body["code"], "cypher_query_failed");
                assert!(body["error"].as_str().unwrap().contains("graphId"));
                assert!(body.get("rows").is_none() && body.get("graphs").is_none());
            }
        }
        let (status, body) = get_json(&app, "/api/cypher?query=RETURN%207%20AS%20graphId").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["rows"][0]["graphId"], 7);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn globstar_slash_filters_before_the_resource_limit() {
        let (app, state, dir) = service_fixture();
        let paths = [
            "myconfig.yml",
            "app/myconfig.yml",
            "config.yml",
            "app/config.yml",
            "other/config.yml",
        ];
        let mut bytes = (graphite_storage::io::MAGIC_RESOURCES | 1)
            .to_be_bytes()
            .to_vec();
        bytes.extend((paths.len() as i32).to_be_bytes());
        for path in paths {
            for field in [path, "fixture", ""] {
                bytes.extend((field.len() as i32).to_be_bytes());
                bytes.extend(field.as_bytes());
            }
        }
        std::fs::write(dir.join("graph.resources"), bytes).unwrap();
        graphite_storage::manifest::GraphManifest::write_dir(&dir).unwrap();
        state.registry.load("g", &dir, None).unwrap();
        let (status, body) = get_json(&app, "/api/resources?pattern=**%2Fconfig.yml&limit=2").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let result = &body["results"][0];
        assert_eq!(result["graphId"], "g");
        assert_eq!(
            result["data"]["resources"],
            json!([
                {"path":"config.yml", "source":"fixture", "derived":false},
                {"path":"app/config.yml", "source":"fixture", "derived":false}
            ])
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_fact_request_times_out_while_another_reader_initializes_the_inventory() {
        use graphite_storage::facts::{wire::FactIdentity, FactReadStep};
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let (app, state) = metrics_app();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../storage/fixtures/facts-graph");
        let graph = state
            .registry
            .load("g", &fixture, None)
            .unwrap()
            .graph
            .clone();
        let (entered, initializing) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let initializer = tokio::task::spawn_blocking(move || {
            let identity = FactIdentity {
                namespace: "acme.http".into(),
                name: "request".into(),
                version: 1,
            };
            let mut entered = Some(entered);
            graph.prepare_fact_inventory(&identity, &mut |step| {
                if let FactReadStep::Work = step {
                    if let Some(entered) = entered.take() {
                        entered.send(()).unwrap();
                        let _ = released.recv();
                    }
                }
                Ok(())
            })
        });
        initializing.await.unwrap();

        let path = concat!(
            "/api/graphs/g/cypher?query=UNWIND%20facts('acme.http','request',1)%20AS%20f",
            "%20RETURN%20f.coverage%20AS%20coverage,size(f.records)%20AS%20records"
        );
        let short_request = format!("{path}&timeoutMs=25");
        let timed =
            tokio::time::timeout(Duration::from_millis(500), get_json(&app, &short_request)).await;
        let active_after_wait = state.guard.metrics.active.load(Ordering::Relaxed);
        release.send(()).unwrap();
        initializer.await.unwrap().unwrap();

        let (status, body) =
            timed.expect("the HTTP request must time out before initialization is released");
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
        assert_eq!(body["code"], "cypher_query_timeout");
        assert_eq!(body["timeoutMs"], 25);
        assert_eq!(active_after_wait, 0);

        let (status, body) = get_json(&app, path).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["rowCount"], 1);
        assert_eq!(body["rows"][0]["coverage"], "COMPLETE");
        assert_eq!(body["rows"][0]["records"], 2);
    }

    #[tokio::test]
    async fn fanout_truncation_tracks_probes_and_unqueried_graphs() {
        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        let two = "UNWIND%20%5B1,2%5D%20AS%20x%20RETURN%20x";
        let one = "RETURN%201%20AS%20x";
        let exact = |value: usize| json!({"value": value, "relation":"eq"});
        let lower = |value: usize| json!({"value": value, "relation":"gte"});
        let mut flags = Vec::new();
        for (query, limit, queried, per_total, total) in [
            (two, 10, 2, lower(2), lower(4)),
            (one, 2, 2, exact(1), exact(2)),
            (one, 1, 1, exact(1), lower(1)),
            (one, 0, 0, J::Null, lower(0)),
        ] {
            let uri = format!("/api/cypher/graphs?allGraphs=true&mode=fanout&perGraphLimit=1&limit={limit}&query={query}");
            let (status, body) = get_json(&app, &uri).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["graphCount"], 2);
            assert_eq!(body["queriedGraphCount"], queried);
            assert_eq!(body["total"], total);
            let groups = body["graphs"].as_array().unwrap();
            assert_eq!(groups.len(), queried);
            let expected: Vec<_> = ["g", "h"]
                .into_iter()
                .take(queried)
                .map(|id| json!({"graphId":id, "x":1}))
                .collect();
            assert_eq!(body["rows"], json!(expected));
            for (group, row) in groups.iter().zip(expected) {
                assert_eq!(group["graphId"], row["graphId"]);
                assert_eq!(group["total"], per_total);
            }
            flags.push(body["truncated"].as_bool().unwrap());
        }
        assert_eq!(flags, [true, false, true, true]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cypher_pages_concatenate_to_the_whole_result_and_say_where_the_next_starts() {
        let (app, _state, dir) = service_fixture();
        let query = "MATCH%20(n:StringConstant)%20RETURN%20n.value%20AS%20v%20ORDER%20BY%20v";
        let values = |body: &J| -> Vec<String> {
            body["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["v"].as_str().unwrap().to_string())
                .collect()
        };
        let mut pages = Vec::new();
        let mut offset = Some(0u64);
        while let Some(at) = offset {
            let (status, body) = get_json(
                &app,
                &format!("/api/graphs/g/cypher?query={query}&limit=3&offset={at}"),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            pages.push(values(&body));
            offset = body["nextOffset"].as_u64();
            if offset.is_some() {
                assert_eq!(body["total"]["relation"], "gte");
            } else {
                assert_eq!(body["total"], json!({"value": 8, "relation": "eq"}));
            }
        }
        assert_eq!(
            pages,
            vec![
                vec!["v0", "v1", "v2"],
                vec!["v3", "v4", "v5"],
                vec!["v6", "v7"]
            ]
        );
        // A row past the query's own LIMIT is no page: the same query at a later offset is empty.
        let limited =
            "MATCH%20(n:StringConstant)%20RETURN%20n.value%20AS%20v%20ORDER%20BY%20v%20LIMIT%202";
        for page in [5, 2] {
            let (_, own) =
                get_json(&app, &format!("/api/cypher?query={limited}&limit={page}")).await;
            assert_eq!(values(&own), ["v0", "v1"], "limit={page}");
            assert_eq!(own["total"]["relation"], "gte");
            assert!(own.get("nextOffset").is_none(), "limit={page}: {own}");
            let (_, replay) = get_json(
                &app,
                &format!("/api/cypher?query={limited}&limit={page}&offset=2"),
            )
            .await;
            assert_eq!(replay["rows"], json!([]), "limit={page}: {replay}");
        }
        // One lookahead only: the row past the page is matched (it is the probe), the one
        // after it is not, so an error there cannot fail a page that ends before it. v7 is
        // the eighth row and divides by zero. (With ORDER BY every row is projected first.)
        let divide = "MATCH%20(n:StringConstant)%20RETURN%201%20/%20(7%20-%20toInteger(substring(n.value,%201)))%20AS%20v";
        let (status, six) = get_json(&app, &format!("/api/cypher?query={divide}&limit=6")).await;
        assert_eq!(status, StatusCode::OK, "{six}");
        assert_eq!(six["rows"].as_array().unwrap().len(), 6);
        assert_eq!(six["nextOffset"], 6);
        assert_eq!(six["total"], json!({"value": 7, "relation": "gte"}));
        // A LIMIT computed from literals pages as the literal would (review of #229: it read
        // as the query's own limit, `total` said eq 2 and no next page was named).
        let pages_of = |query: &'static str, limit: usize| {
            let app = app.clone();
            async move {
                let mut all = Vec::new();
                let mut offset = Some(0u64);
                let mut last = J::Null;
                while let Some(at) = offset {
                    let (status, body) = get_json(
                        &app,
                        &format!("/api/cypher?query={query}&limit={limit}&offset={at}"),
                    )
                    .await;
                    assert_eq!(status, StatusCode::OK, "{query} at {at}: {body}");
                    all.extend(
                        body["rows"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|r| r["v"].clone()),
                    );
                    offset = body["nextOffset"].as_u64();
                    last = body;
                }
                (all, last)
            }
        };
        let computed =
            "MATCH%20(n:StringConstant)%20RETURN%20n.value%20AS%20v%20ORDER%20BY%20v%20LIMIT%202%2B6";
        let (_, first) = get_json(&app, &format!("/api/cypher?query={computed}&limit=2")).await;
        assert_eq!(values(&first), ["v0", "v1"]);
        assert_eq!(first["nextOffset"], 2);
        assert_eq!(first["total"]["relation"], "gte");
        let (all, _) = pages_of(computed, 2).await;
        assert_eq!(all.len(), 8, "{all:?}");
        let short =
            "MATCH%20(n:StringConstant)%20RETURN%20n.value%20AS%20v%20ORDER%20BY%20v%20LIMIT%202%2B1";
        let (_, own) = get_json(&app, &format!("/api/cypher?query={short}&limit=3")).await;
        assert_eq!(values(&own), ["v0", "v1", "v2"]);
        assert!(own.get("nextOffset").is_none(), "{own}");
        // The page window applies to a UNION's combined rows, not to each branch.
        let union_all = "RETURN%201%20AS%20v%20UNION%20ALL%20RETURN%202%20AS%20v";
        let (_, one) = get_json(&app, &format!("/api/cypher?query={union_all}&limit=1")).await;
        assert_eq!(one["rows"].as_array().unwrap().len(), 1, "{one}");
        assert_eq!(one["rows"][0]["v"], 1);
        assert_eq!(one["nextOffset"], 1);
        assert_eq!(one["total"]["relation"], "gte");
        let (all, last) = pages_of(union_all, 1).await;
        assert_eq!(all, [json!(1), json!(2)]);
        assert_eq!(last["total"], json!({"value": 2, "relation": "eq"}));
        // A deduplicating UNION whose first branch repeats rows: its distinct rows, in order,
        // then the second branch's new ones, page for page.
        let union = "UNWIND%20%5B1%2C1%2C1%2C2%2C3%5D%20AS%20x%20RETURN%20x%20AS%20v%20UNION%20UNWIND%20%5B3%2C4%5D%20AS%20x%20RETURN%20x%20AS%20v";
        let (all, last) = pages_of(union, 2).await;
        assert_eq!(all, [json!(1), json!(2), json!(3), json!(4)]);
        assert_eq!(last["total"], json!({"value": 4, "relation": "eq"}));
        let (whole, _) = pages_of(union, 50).await;
        assert_eq!(whole, all, "pages concatenate to the whole result");
        // A branch that repeats one row many times before its second distinct one (review of
        // #229: past an 8x cap the pages lost 2 and repeated 3).
        let repeated = "UNWIND%20%5B1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C1%2C2%5D%20AS%20x%20RETURN%20x%20AS%20v%20UNION%20RETURN%203%20AS%20v";
        let (whole, _) = pages_of(repeated, 50).await;
        assert_eq!(whole, [json!(1), json!(2), json!(3)]);
        for page in [1, 2] {
            let (all, last) = pages_of(repeated, page).await;
            assert_eq!(all, whole, "page size {page}");
            assert_eq!(last["total"], json!({"value": 3, "relation": "eq"}));
        }
        // A duplicate past the page is no next page (review of #229: `nextOffset` 1 and a
        // lower bound of 2, where the whole result is one row).
        let tail =
            "UNWIND%20%5B1%2C1%2C1%5D%20AS%20x%20RETURN%20x%20AS%20v%20UNION%20RETURN%201%20AS%20v";
        let (_, only) = get_json(&app, &format!("/api/cypher?query={tail}&limit=1")).await;
        assert_eq!(only["rows"].as_array().unwrap().len(), 1, "{only}");
        assert!(only.get("nextOffset").is_none(), "{only}");
        assert_eq!(only["total"], json!({"value": 1, "relation": "eq"}));
        let (all, _) = pages_of(tail, 1).await;
        assert_eq!(all, [json!(1)]);
        // The distinct lookahead is the only one: no raw probe row past it (review of #229:
        // v7 divides by zero, and the page of six ends at v5 with v6 proving the next).
        let lookahead = "MATCH%20(n:StringConstant)%20RETURN%201.0%2F(7-toInteger(substring(n.value%2C1)))%20AS%20v%20UNION%20RETURN%2099.0%20AS%20v";
        let (status, six) = get_json(&app, &format!("/api/cypher?query={lookahead}&limit=6")).await;
        assert_eq!(status, StatusCode::OK, "{six}");
        assert_eq!(six["rows"].as_array().unwrap().len(), 6);
        assert_eq!(six["nextOffset"], 6);
        // A branch whose distinct prefix cannot be established within its row cap fails
        // rather than answering a page that lacks rows: `backend/cypher/tests/union_paging.rs`.
        // A query LIMIT one past the page: the next page holds exactly that row.
        let four =
            "MATCH%20(n:StringConstant)%20RETURN%20n.value%20AS%20v%20ORDER%20BY%20v%20LIMIT%204";
        let (_, first) = get_json(&app, &format!("/api/cypher?query={four}&limit=3")).await;
        assert_eq!(values(&first), ["v0", "v1", "v2"]);
        assert_eq!(first["nextOffset"], 3);
        let (_, last) = get_json(&app, &format!("/api/cypher?query={four}&limit=3&offset=3")).await;
        assert_eq!(values(&last), ["v3"]);
        assert_eq!(last["nextOffset"], J::Null);
        let (status, fanout) = get_json(
            &app,
            &format!("/api/cypher/graphs?query={query}&allGraphs=true&mode=fanout&offset=3"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{fanout}");
        assert!(
            fanout
                .to_string()
                .contains("offset is only valid in cross-graph mode"),
            "{fanout}"
        );
        let (_, zero) = get_json(&app, &format!("/api/cypher?query={query}&limit=0")).await;
        assert!(zero.get("nextOffset").is_none(), "{zero}");
        // The first page of a result that fits says nothing about pages.
        let (_, whole) = get_json(&app, &format!("/api/cypher?query={query}")).await;
        assert_eq!(values(&whole).len(), 8);
        assert!(whole.get("nextOffset").is_none() && whole.get("offset").is_none());
        // A page past the end is empty and counts the rows there are, not the offset.
        let (_, past) = get_json(&app, &format!("/api/cypher?query={query}&offset=20")).await;
        assert_eq!(past["rows"], json!([]));
        assert_eq!(past["nextOffset"], J::Null);
        assert_eq!(past["total"], json!({"value": 8, "relation": "eq"}));
        for bad in ["-1", "x"] {
            let (status, body) =
                get_json(&app, &format!("/api/cypher?query={query}&offset={bad}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
            assert_eq!(body["error"], "'offset' must be a non-negative integer");
        }
        // Skipped rows are held to be skipped: a page must end within the window.
        let (status, deep) = get_json(
            &app,
            &format!("/api/cypher?query={query}&offset=10000000&limit=1"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{deep}");
        assert_eq!(
            deep["error"],
            "'offset' is 10000000; a page must end within the first 50000 rows of a result"
        );
        let (status, edge) = get_json(
            &app,
            &format!("/api/cypher?query={query}&offset=49000&limit=2000"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{edge}");
        assert!(
            edge["error"].as_str().unwrap().starts_with(
                "'offset' + 'limit' is 51000; a page must end within the first 50000 rows"
            ),
            "{edge}"
        );
        let (status, inside) = get_json(
            &app,
            &format!("/api/cypher?query={query}&offset=45000&limit=5000"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{inside}");
        assert_eq!(inside["total"], json!({"value": 8, "relation": "eq"}));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hierarchy_walks_share_the_query_guard_and_a_visit_budget() {
        let (app, state, dir) = service_fixture();
        let held: Vec<_> = (0..2)
            .map(|_| match state.guard.try_acquire(None) {
                Ok(permit) => permit,
                Err(_) => panic!("the test guard has two permits"),
            })
            .collect();
        for uri in [
            "/api/graphs/g/hierarchy?type=app.Base",
            "/api/hierarchy?type=app.Base",
        ] {
            let (status, body) = get_json(&app, uri).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}: {body}");
        }
        drop(held);
        let (status, body) = get_json(&app, "/api/hierarchy?type=app.Base").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["graphs"][0]["types"].as_array().unwrap().len(), 2);

        // The budget counts every entry examined, across graphs, and stops at the cap.
        let cancel = graphite_cypher::engine::CancelToken::new();
        let mut budget = HierarchyBudget {
            cancel: &cancel,
            visits: MAX_HIERARCHY_VISITS - 1,
            max: MAX_HIERARCHY_VISITS,
        };
        assert!(budget.visit().is_ok());
        let err = budget.visit().unwrap_err().to_string();
        assert!(
            err.contains("examined 100000 types without completing the page"),
            "{err}"
        );
        // A cancelled request stops at its next visit.
        let cancelled = graphite_cypher::engine::CancelToken::new();
        cancelled.cancel();
        let mut budget = HierarchyBudget {
            cancel: &cancelled,
            visits: 0,
            max: MAX_HIERARCHY_VISITS,
        };
        assert!(matches!(
            budget.visit(),
            Err(graphite_cypher::CypherError::Cancelled)
        ));
        let (_, caps) = get_json(&app, "/api/capabilities").await;
        assert_eq!(caps["hierarchy"]["maxVisits"], 100_000);
        assert_eq!(caps["cypher"]["pagination"]["maxWindow"], 50_000);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A service over one graph whose hierarchy is wide: `app.Root` has `width` subtypes
    /// `app.Kid0000..`, each with one subtype `app.Kid0000Leaf`.
    fn wide_hierarchy_app(
        width: usize,
        configure: impl FnOnce(&mut AppState),
    ) -> (Router, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("graphite-wide-{}", uuid::Uuid::new_v4()));
        let mut supertypes = Vec::new();
        for i in 0..width {
            supertypes.push(json!({"type": format!("app.Kid{i:04}"), "supertypes": ["app.Root"]}));
            supertypes.push(
                json!({"type": format!("app.Kid{i:04}Leaf"), "supertypes": [format!("app.Kid{i:04}")]}),
            );
        }
        let graph = json!({
            "version": 1, "methods": [], "edges": [], "supertypes": supertypes,
            "nodes": [{"id": 0, "kind": "StringConstant", "value": "x"}]
        });
        graphite_storage::interchange::import_json(graph.to_string().as_bytes(), &dir).unwrap();
        let registry = Arc::new(GraphRegistry::new(
            dir.parent().unwrap().to_path_buf(),
            LoadMode::Mapped,
        ));
        registry.load("w", &dir, None).unwrap();
        let mut state = AppState::new(
            registry,
            Arc::new(CypherGuard::new(2, 1_000)),
            "test".into(),
            false,
        );
        configure(&mut state);
        let state = Arc::new(state);
        (instrumented(router(state.clone()), state), dir)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wide_hierarchy_pages_to_completion_and_stops_at_its_budget_or_deadline() {
        let width = 1500;
        let (app, dir) = wide_hierarchy_app(width, |_| {});
        let mut walked = Vec::new();
        let mut offset = Some(0u64);
        let mut pages = 0;
        while let Some(at) = offset {
            let (status, body) = get_json(
                &app,
                &format!("/api/graphs/w/hierarchy?type=app.Root&depth=2&limit=1000&offset={at}"),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            walked.extend(body["types"].as_array().unwrap().iter().cloned());
            offset = body["nextOffset"].as_u64();
            assert_eq!(body["truncated"], offset.is_some());
            pages += 1;
        }
        assert_eq!(pages, 3, "3,000 types in pages of 1,000");
        assert_eq!(walked.len(), 2 * width);
        // Level by level, by name, each type once, with the parent it was reached from.
        assert_eq!(
            walked[0],
            json!({"type": "app.Kid0000", "depth": 1, "parent": "app.Root"})
        );
        assert_eq!(walked[width - 1]["type"], "app.Kid1499");
        assert_eq!(
            walked[width],
            json!({"type": "app.Kid0000Leaf", "depth": 2, "parent": "app.Kid0000"})
        );
        let names: std::collections::HashSet<&str> =
            walked.iter().map(|t| t["type"].as_str().unwrap()).collect();
        assert_eq!(names.len(), 2 * width);
        let _ = std::fs::remove_dir_all(&dir);

        // The same walk under a small visit budget stops instead of walking the wide level.
        let (app, dir) = wide_hierarchy_app(width, |state| state.hierarchy_visit_budget = 500);
        let (status, body) = get_json(&app, "/api/graphs/w/hierarchy?type=app.Root&limit=1").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("examined 500 types without completing the page"),
            "{body}"
        );
        let _ = std::fs::remove_dir_all(&dir);

        // And one whose deadline passed stops with the Cypher timeout response.
        let (app, dir) = wide_hierarchy_app(width, |state| {
            state.hierarchy_before_walk = Some(Arc::new(|cancel, _| {
                *cancel = CancelToken::with_timeout(0);
            }));
        });
        let (status, body) = get_json(&app, "/api/hierarchy?type=app.Root&depth=2").await;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_hierarchy_walk_is_bounded_resumable_and_says_when_a_type_is_unknown() {
        let (app, _state, dir) = service_fixture();
        let (status, body) = get_json(
            &app,
            "/api/graphs/g/hierarchy?type=app.Base&depth=5&limit=2",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["known"], true);
        assert_eq!(
            body["types"],
            json!([
                {"type": "app.Mid", "depth": 1, "parent": "app.Base"},
                {"type": "app.Other", "depth": 1, "parent": "app.Base"}
            ])
        );
        assert_eq!(body["truncated"], true);
        assert_eq!(body["nextOffset"], 2);
        let (_, next) = get_json(
            &app,
            "/api/graphs/g/hierarchy?type=app.Base&depth=5&limit=2&offset=2",
        )
        .await;
        assert_eq!(
            next["types"],
            json!([
                {"type": "app.LeafA", "depth": 2, "parent": "app.Mid"},
                {"type": "app.LeafB", "depth": 2, "parent": "app.Mid"}
            ])
        );
        assert_eq!(next["truncated"], false);
        assert_eq!(next["nextOffset"], J::Null);
        // One level by default, and the other direction.
        let (_, first) = get_json(&app, "/api/graphs/g/hierarchy?type=app.Base").await;
        assert_eq!(first["types"].as_array().unwrap().len(), 2);
        let (_, up) = get_json(
            &app,
            "/api/graphs/g/hierarchy?type=app.LeafA&direction=supertypes&depth=9",
        )
        .await;
        let names: Vec<&str> = up["types"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["type"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["app.Api", "app.Mid", "app.Base"]);
        let (_, unknown) = get_json(&app, "/api/hierarchy?type=app.Nope").await;
        assert_eq!(unknown["graphs"][0]["known"], false);
        assert_eq!(unknown["graphs"][0]["types"], json!([]));
        for (uri, error) in [
            ("/api/hierarchy", "Missing 'type' parameter"),
            (
                "/api/hierarchy?type=a&direction=sideways",
                "Invalid 'direction' 'sideways'. Expected 'subtypes' or 'supertypes'",
            ),
            (
                "/api/hierarchy?type=a&depth=x",
                "'depth' must be a non-negative integer",
            ),
        ] {
            let (status, body) = get_json(&app, uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(body["error"], error);
        }
        let (status, _) = get_json(&app, "/api/graphs/missing/hierarchy?type=a").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn fact_key_resolves_the_imported_wire_key_over_rest_and_mcp() {
        use crate::mcp::{encode_uri_component, McpServer};

        let (app, state) = metrics_app();
        let dir = std::env::temp_dir().join(format!("graphite-fact-key-{}", uuid::Uuid::new_v4()));
        let input = include_bytes!("../../storage/fixtures/fact-key-width.json");
        graphite_storage::interchange::import_json(&input[..], &dir).unwrap();
        state.registry.load("g", &dir, None).unwrap();

        let query = "UNWIND facts('probe','source',1) AS sg UNWIND sg.records AS s \
                     UNWIND facts('probe','target',1) AS tg UNWIND tg.records AS t \
                     WITH sg,tg,factKey(s.link.key) AS rk,factKey(t) AS tk,t.tag AS tag \
                     WHERE sg.graphId=tg.graphId AND rk=tk RETURN tag,tk";
        let uri = format!("/api/graphs/g/cypher?query={}", encode_uri_component(query));
        let (status, body) = get_json(&app, &uri).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let expected = json!([{"tag":"i32","tk":["fk1","probe","target","1","key","i32","1"]}]);
        assert_eq!(body["rows"], expected);

        let server = McpServer::new(app);
        async fn call(server: &McpServer, tool: &str, args: J) -> J {
            let reply = server
                .handle(&json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name":tool,"arguments":args}
                }))
                .await
                .unwrap();
            assert!(reply["result"]["isError"].is_null(), "{reply}");
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        }
        let result = call(&server, "cypher", json!({"graph_id":"g", "query":query})).await;
        assert_eq!(result["rows"], expected);
        let cross = call(&server, "cypher", json!({"query":query})).await;
        let mut cross_expected = expected;
        cross_expected[0]["$metadata"] = json!({"graphIds":[]});
        assert_eq!(cross["rows"], cross_expected);
        let caps = call(&server, "capabilities", json!({})).await;
        assert!(caps["cypher"]["graphiteFunctions"]
            .as_array()
            .unwrap()
            .contains(&json!("factKey")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn capabilities_name_the_server_contract_and_each_graphs_recorded_facts() {
        let (app, _state, dir) = service_fixture();
        let (status, body) = get_json(&app, "/api/capabilities").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["cypher"]["pagination"]["continuation"], "nextOffset");
        let functions = body["cypher"]["graphiteFunctions"].as_array().unwrap();
        for name in ["facts", "factKey"] {
            assert!(
                functions.contains(&json!(name)),
                "{name} missing from {functions:?}"
            );
        }
        assert_eq!(
            body["cypher"]["pagination"]["maxLimit"],
            MAX_CYPHER_ROW_LIMIT
        );
        assert_eq!(body["storageFormat"], 3);
        let graph = &body["graphs"][0];
        assert_eq!(graph["id"], "g");
        assert_eq!(graph["sealed"], true);
        assert_eq!(graph["storageFormat"], "1");
        assert!(graph["producer"]
            .as_str()
            .unwrap()
            .starts_with("graphite-rust "));
        // The JSON importer records no completeness evidence: a client learns it here, not
        // from analysisStatus answering null.
        assert_eq!(graph["facts"]["completeness"], false);
        assert_eq!(graph["facts"]["declaredTypes"], false);
        // The framework views a client may ask for, and the containers the wiring view reads.
        assert_eq!(
            body["frameworks"]["views"],
            json!(["endpoints", "injections"])
        );
        assert_eq!(
            body["frameworks"]["containers"],
            json!(["spring", "jsr-330", "cdi", "guice", "dagger"])
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A graph that carries no container's annotations (the JSON importer writes none) has no
    /// wiring, and says so rather than failing: both shapes of the route, and an unknown graph.
    /// The view over annotated bytecode is `backend/bench/wiring-e2e.py`.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_graph_without_a_container_has_no_wiring() {
        let (app, _state, dir) = service_fixture();
        let empty = json!({
            "frameworks": [], "beanCount": 0, "beans": [], "injectionCount": 0,
            "resolutions": {}, "injections": [],
        });
        let (status, body) = get_json(&app, "/api/graphs/g/injections").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, empty);
        let (status, body) = get_json(&app, "/api/injections?class=app.Orders&limit=5").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["results"][0]["graphId"], "g");
        assert_eq!(body["results"][0]["data"]["injections"], json!([]));
        let (status, _) = get_json(&app, "/api/graphs/missing/injections").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn endpoint_jobs_skip_zero_quotas_and_preserve_groups() {
        let (app, state, dir) = service_fixture();
        state.registry.load("h", &dir, None).unwrap();
        let held: Vec<_> = (0..2)
            .map(|_| state.guard.try_acquire(None).ok().unwrap())
            .collect();
        for uri in ["/api/endpoints?limit=1", "/api/graphs/g/endpoints"] {
            assert_eq!(get_json(&app, uri).await.0, StatusCode::TOO_MANY_REQUESTS);
        }
        drop(held);

        // Each empty graph costs exactly one visit on entry to the extractor.
        // A second extraction would exhaust the request budget.
        for limit in 0..=2 {
            let mut state = AppState::new(
                state.registry.clone(),
                state.guard.clone(),
                "test".into(),
                false,
            );
            state.wiring_visit_budget = limit;
            let app = router(Arc::new(state));
            let (status, body) = get_json(&app, &format!("/api/endpoints?limit={limit}")).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["graphCount"], 2);
            assert_eq!(body["resultGraphCount"], 2);
            for (i, id) in ["g", "h"].iter().enumerate() {
                assert_eq!(body["results"][i]["graphId"], *id);
                assert_eq!(
                    body["results"][i]["data"],
                    json!({"framework":"spring-web","count":0,"endpoints":[]})
                );
            }
            if limit < 2 {
                assert_eq!(
                    get_json(&app, "/api/endpoints?limit=2").await.0,
                    StatusCode::BAD_REQUEST
                );
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn endpoint_jobs_leave_the_runtime_free_and_observe_cancellation() {
        let runtime = std::thread::current().id();
        let entered = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(std::sync::Barrier::new(2));
        let (app, dir) = wide_hierarchy_app(1, |state| {
            let entered = entered.clone();
            let resume = resume.clone();
            state.hierarchy_before_walk = Some(Arc::new(move |cancel, _| {
                assert_ne!(std::thread::current().id(), runtime);
                entered.notify_one();
                resume.wait();
                cancel.cancel();
            }));
        });
        let mut request = tokio::spawn({
            let app = app.clone();
            async move { get_json(&app, "/api/endpoints").await }
        });
        tokio::select! {
            _ = entered.notified() => (),
            _ = &mut request => panic!("endpoint walk did not use the guarded job"),
        }
        let status = get_json(&app, "/api/capabilities").await.0;
        resume.wait();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(request.await.unwrap().0, StatusCode::SERVICE_UNAVAILABLE);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The wiring view runs as a query runs (review of #229: both routes answered 200 with
    /// every permit held, on the async executor, with no budget and no cancellation).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_wiring_view_shares_the_query_guard_a_visit_budget_and_the_deadline() {
        let (app, state, dir) = service_fixture();
        let held: Vec<_> = (0..2)
            .map(|_| match state.guard.try_acquire(None) {
                Ok(permit) => permit,
                Err(_) => panic!("the test guard has two permits"),
            })
            .collect();
        for uri in [
            "/api/graphs/g/injections?limit=1",
            "/api/injections?limit=1",
        ] {
            let (status, body) = get_json(&app, uri).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}: {body}");
        }
        drop(held);
        let (status, body) = get_json(&app, "/api/injections?limit=1").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, caps) = get_json(&app, "/api/capabilities").await;
        assert_eq!(caps["frameworks"]["maxVisits"], 10_000_000);
        let _ = std::fs::remove_dir_all(dir);

        // The budget counts what the view examines, across graphs, and stops at the cap: a
        // request is charged before it reads anything.
        let (app, dir) = wide_hierarchy_app(4, |state| state.wiring_visit_budget = 0);
        for uri in ["/api/graphs/w/injections", "/api/injections"] {
            let (status, body) = get_json(&app, uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert!(
                body["error"]
                    .as_str()
                    .unwrap()
                    .contains("examined 0 members without completing"),
                "{body}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
        let cancel = graphite_cypher::engine::CancelToken::new();
        let mut budget = WiringBudget {
            view: View::Injections,
            cancel: &cancel,
            visits: MAX_WIRING_VISITS - 1,
            max: MAX_WIRING_VISITS,
        };
        assert!(budget.visit().is_ok());
        assert!(budget.visit().is_err());
        // A cancelled request stops at its next visit, and one past its deadline answers as a
        // query past its deadline does.
        let cancelled = graphite_cypher::engine::CancelToken::new();
        cancelled.cancel();
        let mut budget = WiringBudget {
            view: View::Injections,
            cancel: &cancelled,
            visits: 0,
            max: MAX_WIRING_VISITS,
        };
        assert!(matches!(
            budget.visit(),
            Err(graphite_cypher::CypherError::Cancelled)
        ));
        let (app, dir) = wide_hierarchy_app(4, |state| {
            state.hierarchy_before_walk = Some(Arc::new(|cancel, _| {
                *cancel = CancelToken::with_timeout(0);
            }));
        });
        for uri in ["/api/graphs/w/injections", "/api/injections"] {
            let (status, body) = get_json(&app, uri).await;
            assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{uri}: {body}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn public_dialect_selection_and_validation_precede_execution() {
        use tower::ServiceExt;
        let (app, state) = metrics_app();
        for path in [
            "/api/cypher",
            "/api/graphs/missing/cypher",
            "/api/cypher/graphs",
        ] {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(path)
                        .body(Body::from(
                            json!({"query":"RETURN 1", "dialect":"unknown"}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
        }
        for dialect in [json!(false), json!(null), json!(42)] {
            let body = BodyFields::parse(&json!({"dialect":dialect}).to_string()).unwrap();
            assert!(read_dialect(&body, &Params::new()).is_err());
        }
        assert_eq!(
            read_dialect(
                &BodyFields::parse("{}").unwrap(),
                &Params::from([("dialect".into(), "opencypher-m23".into())])
            )
            .unwrap(),
            CypherDialect::OpenCypherM23
        );
        assert_eq!(
            read_dialect(
                &BodyFields::parse("{\"dialect\":\"graphite\"}").unwrap(),
                &Params::from([("dialect".into(), "opencypher-m23".into())])
            )
            .unwrap(),
            CypherDialect::Graphite
        );
        // Neither invalid requests nor parsing helpers acquired an execution permit.
        assert_eq!(
            state
                .guard
                .metrics
                .active
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        for (dialect, expected) in [
            ("graphite", StatusCode::OK),
            ("opencypher-m23", StatusCode::BAD_REQUEST),
        ] {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(format!("/api/cypher?dialect={dialect}"))
                        .body(Body::from(
                            json!({"query":"RETURN toString([1, 2]) AS value"}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{dialect}");
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let result: J = serde_json::from_slice(&bytes).unwrap();
            if dialect == "graphite" {
                assert_eq!(result["rows"][0]["value"], "[1, 2]");
            } else {
                assert!(result["error"].as_str().unwrap().contains("toString"));
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dialect_reaches_single_cross_graph_and_fanout_executors() {
        use tower::ServiceExt;
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            return;
        };
        let (app, state) = metrics_app();
        for id in ["a", "b"] {
            state
                .registry
                .load(id, std::path::Path::new(&dir), None)
                .unwrap();
        }
        for (path, selection) in [
            ("/api/graphs/a/cypher", json!({})),
            ("/api/cypher", json!({})),
            ("/api/cypher/graphs", json!({"graphs":["a","b"]})),
            (
                "/api/cypher/graphs",
                json!({"graphs":["a","b"],"mode":"fanout"}),
            ),
        ] {
            for (dialect, expected) in [
                ("graphite", StatusCode::OK),
                ("opencypher-m23", StatusCode::BAD_REQUEST),
            ] {
                let mut body = selection.clone();
                body["query"] = json!("RETURN toString([1, 2]) AS value");
                body["dialect"] = json!(dialect);
                let response = app
                    .clone()
                    .oneshot(
                        axum::http::Request::builder()
                            .method("POST")
                            .uri(path)
                            .body(Body::from(body.to_string()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), expected, "{path}: {body}");
                let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                let result: J = serde_json::from_slice(&bytes).unwrap();
                if dialect == "graphite" {
                    assert_eq!(result["rows"][0]["value"], "[1, 2]");
                } else {
                    assert!(result["error"].as_str().unwrap().contains("toString"));
                }
            }
        }
    }

    fn metrics_app() -> (Router, Arc<AppState>) {
        let dir = std::env::temp_dir().join(format!(
            "graphite-metrics-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let registry = Arc::new(GraphRegistry::new(dir, LoadMode::Mapped));
        let guard = Arc::new(CypherGuard::new(2, 1_000));
        let state = Arc::new(AppState::new(registry, guard, "test".into(), true));
        let app = instrumented(router(state.clone()), state.clone());
        (app, state)
    }

    async fn get(app: &Router, path: &str) -> (StatusCode, String) {
        use tower::ServiceExt;
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shared_global_sources_preserve_full_rows_and_provenance() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let (_, state) = metrics_app();
        state
            .registry
            .load("z", std::path::Path::new(&dir), None)
            .unwrap();
        state
            .registry
            .load("a", std::path::Path::new(&dir), None)
            .unwrap();
        let query = "MATCH (n) RETURN 1 AS value LIMIT 2";
        let leases = state.registry.acquire_all();
        assert!(
            leases[0].stats.nodes >= 2,
            "Fixture needs at least two nodes"
        );
        let legacy = run_cypher(
            state.clone(),
            CypherSources::Leases(leases),
            true,
            query.into(),
            CypherDialect::Graphite,
            200,
            0,
            None,
            vec![("graphCount", json!(2))],
        )
        .await;
        let shared = cypher_all(
            State(state),
            Query(Params::from([("limit".into(), "200".into())])),
            json!({"query": query}).to_string(),
        )
        .await;
        assert_eq!(legacy.status(), StatusCode::OK);
        assert_eq!(shared.status(), StatusCode::OK);
        let legacy = axum::body::to_bytes(legacy.into_body(), usize::MAX)
            .await
            .unwrap();
        let shared = axum::body::to_bytes(shared.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(
            shared, legacy,
            "Full response serialization must be identical"
        );
        let result: J = serde_json::from_slice(&shared).unwrap();
        assert_eq!(result["columns"], json!(["value"]));
        assert_eq!(
            result["rows"],
            json!([
                {"value": 1, "$metadata": {"graphIds": ["a"]}},
                {"value": 1, "$metadata": {"graphIds": ["a"]}}
            ])
        );
        assert_eq!(result["rowCount"], 2);
        assert_eq!(result["graphCount"], 2);
        assert_eq!(result["total"], json!({"value": 3, "relation": "gte"}));
    }

    /// The route is tested with real guard permits and the real executor, but an
    /// execution barrier replaces any assumption about how long a query takes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 6)]
    async fn capacity_timeout_rejection_and_recovery_do_not_depend_on_query_speed() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Condvar, Mutex,
        };
        use std::time::Duration;
        use tower::ServiceExt;

        let (_, original) = metrics_app();
        let guard = Arc::new(CypherGuard::new(4, 10_000));
        let mut state = AppState::new(
            original.registry.clone(),
            guard.clone(),
            "test".into(),
            true,
        );
        struct ReleaseOnDrop(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for ReleaseOnDrop {
            fn drop(&mut self) {
                *self.0 .0.lock().unwrap_or_else(|error| error.into_inner()) = true;
                self.0 .1.notify_all();
            }
        }
        let released = Arc::new((Mutex::new(false), Condvar::new()));
        // An assertion failure must not leave blocking runtime workers parked.
        let _cleanup = ReleaseOnDrop(released.clone());
        let (entered, entries) = std::sync::mpsc::channel();
        let arrived = AtomicUsize::new(0);
        let release = released.clone();
        state.cypher_before_execute = Some(Arc::new(move |cancel, timeout_millis| {
            if arrived.fetch_add(1, Ordering::SeqCst) >= 4 {
                return;
            }
            assert_eq!(timeout_millis, 10_000, "client timeout must be capped");
            entered.send(()).unwrap();
            let (lock, wake) = &*release;
            let (ready, timeout) = wake
                .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(10), |ready| {
                    !*ready
                })
                .unwrap();
            assert!(
                *ready && !timeout.timed_out(),
                "test did not release query execution"
            );
            // Advance only this request's cancellation input to an expired deadline.
            // The executor, error mapping, configured cap and permit lifecycle stay real.
            *cancel = CancelToken::with_timeout(0);
        }));
        let state = Arc::new(state);
        let app = instrumented(router(state.clone()), state);
        async fn post(app: Router, query: &str, timeout: Option<u64>) -> Response {
            app.oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/cypher")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({"query":query,"timeoutMs":timeout}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
        }
        async fn body(response: Response) -> J {
            serde_json::from_slice(
                &axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap(),
            )
            .unwrap()
        }
        let requests: Vec<_> = (0..4)
            .map(|_| tokio::spawn(post(app.clone(), "RETURN 1 AS ok", Some(20_000))))
            .collect();
        for _ in 0..4 {
            entries
                .recv_timeout(Duration::from_secs(5))
                .expect("four requests acquired permits");
        }
        assert_eq!(guard.metrics.active.load(Ordering::Relaxed), 4);
        let rejected = post(app.clone(), "RETURN 1 AS ok", None).await;
        assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(rejected.headers()[header::RETRY_AFTER], "1");
        let rejection = body(rejected).await;
        assert_eq!(rejection["code"], "cypher_concurrency_limit");
        assert_eq!(
            rejection["error"],
            "Cypher concurrency limit reached (4 active queries); retry later"
        );
        assert_eq!(guard.metrics.rejected.load(Ordering::Relaxed), 1);
        assert_eq!(guard.metrics.active.load(Ordering::Relaxed), 4);
        *released.0.lock().unwrap() = true;
        released.1.notify_all();
        for request in requests {
            let response = request.await.unwrap();
            assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
            let error = body(response).await;
            assert_eq!(error["code"], "cypher_query_timeout");
            assert_eq!(error["timeoutMs"], 10_000);
            assert!(error["error"].as_str().is_some_and(|s| !s.is_empty()));
        }
        assert_eq!(guard.metrics.active.load(Ordering::Relaxed), 0);
        assert_eq!(
            guard
                .metrics
                .snapshot()
                .iter()
                .find(|(o, _, _)| *o == Outcome::Timeout)
                .unwrap()
                .1,
            4
        );
        let recovered = post(app, "RETURN 1 AS ok", None).await;
        assert_eq!(recovered.status(), StatusCode::OK);
        let recovered = body(recovered).await;
        assert_eq!(recovered["columns"], json!(["ok"]));
        assert_eq!(
            recovered["rows"],
            json!([{"ok":1,"$metadata":{"graphIds":[]}}])
        );
        assert_eq!(recovered["rowCount"], 1);
        assert_eq!(guard.metrics.active.load(Ordering::Relaxed), 0);
        assert_eq!(
            guard
                .metrics
                .snapshot()
                .iter()
                .find(|(o, _, _)| *o == Outcome::Success)
                .unwrap()
                .1,
            1
        );
        // Recovery must release its permit too, allowing the full capacity again.
        let permits: Vec<_> = (0..4)
            .map(|_| guard.try_acquire(None).ok().expect("released capacity"))
            .collect();
        drop(permits);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shared_global_sources_still_require_a_guard_permit() {
        let (_, state) = metrics_app();
        let first = state.guard.try_acquire(None).ok().unwrap();
        let second = state.guard.try_acquire(None).ok().unwrap();
        let response = cypher_all(
            State(state.clone()),
            Query(Params::new()),
            json!({"query": "RETURN 1 AS value"}).to_string(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: J = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "cypher_concurrency_limit");
        assert!(state
            .guard
            .metrics
            .snapshot()
            .iter()
            .all(|(_, count, _)| *count == 0));
        drop((first, second));
        assert!(state.guard.try_acquire(None).is_ok());
    }

    /// The schema routes answer an empty registry with an empty envelope and an
    /// unknown graph with 404, and clamp the pattern limit.
    #[tokio::test(flavor = "multi_thread")]
    async fn schema_routes_without_graphs() {
        let (app, _) = metrics_app();
        let (status, body) = get(&app, "/api/schema?limit=abc").await;
        assert_eq!(status, StatusCode::OK);
        let v: J = serde_json::from_str(&body).unwrap();
        assert_eq!(v["graphCount"], 0);
        assert_eq!(v["results"], json!([]));
        let (status, body) = get(&app, "/api/graphs/nope/schema").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.contains("Graph not loaded: nope"), "{body}");
        let (status, _) = get(&app, "/api/graphs/bad%20id/schema").await;
        assert_ne!(status, StatusCode::OK);
        let (status, body) = get(&app, "/api/schema?timeoutMs=soon").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("timeoutMs"), "{body}");
    }

    /// The schema routes run under the Cypher guard: with no permit to spare they
    /// answer the same 429 a query gets, and a description counts as one query.
    #[tokio::test(flavor = "multi_thread")]
    async fn schema_routes_take_a_query_permit() {
        let (_, state) = metrics_app();
        let full = Arc::new(AppState::new(
            state.registry.clone(),
            Arc::new(CypherGuard::new(1, 1_000)),
            "test".into(),
            true,
        ));
        let app = instrumented(router(full.clone()), full.clone());
        let held = full.guard.try_acquire(None).ok().expect("a free permit");
        let (status, body) = get(&app, "/api/schema").await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert!(body.contains("cypher_concurrency_limit"), "{body}");
        // An unknown graph is refused before a permit is sought.
        let (status, _) = get(&app, "/api/graphs/nope/schema").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        drop(held);
        let (status, _) = get(&app, "/api/schema").await;
        assert_eq!(status, StatusCode::OK);
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`, the core jar in CI): the
    /// description carries every type the graph holds with the count the type index
    /// gives, keys for each, every relationship type, and at most `limit` patterns,
    /// per graph under `/api/schema` and alone under the graph's own route.
    #[tokio::test(flavor = "multi_thread")]
    async fn schema_describes_a_loaded_graph() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let (app, state) = metrics_app();
        state
            .registry
            .load("core", std::path::Path::new(&dir), None)
            .unwrap();
        let (status, body) = get(&app, "/api/graphs/core/schema?limit=3").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: J = serde_json::from_str(&body).unwrap();
        let nodes = v["nodes"].as_array().unwrap();
        assert!(!nodes.is_empty());
        assert_eq!(v["virtual_nodes"][0]["labels"], json!(["Method"]));
        assert_eq!(
            v["virtual_nodes"][0]["properties"]["generic_return_type"],
            json!({"type":"String", "nullable":true})
        );
        for node in nodes {
            if node["labels"].as_array().unwrap().iter().any(|label| {
                matches!(
                    label.as_str(),
                    Some("FieldNode" | "ParameterNode" | "ReturnNode")
                )
            }) {
                assert_eq!(node["properties"]["type_info"]["nullable"], json!(true));
            }
        }
        let lease = state.registry.acquire("core").unwrap().unwrap();
        let total: i64 = nodes.iter().map(|n| n["count"].as_i64().unwrap()).sum();
        assert_eq!(total, lease.graph.node_count() as i64);
        let call_sites = nodes
            .iter()
            .find(|n| n["labels"] == json!(["CallSiteNode"]))
            .expect("call sites");
        assert_eq!(
            call_sites["count"].as_i64().unwrap(),
            lease
                .graph
                .count_by_tag(graphite_storage::node::TAG_CALL_SITE_NODE) as i64
        );
        let keys = call_sites["keys"].as_array().unwrap();
        assert!(keys.contains(&json!("callee_class")), "{keys:?}");
        // Counts descend; the keys of every type are listed.
        assert!(nodes
            .windows(2)
            .all(|w| w[0]["count"].as_i64() >= w[1]["count"].as_i64()));
        assert!(nodes
            .iter()
            .all(|n| !n["keys"].as_array().unwrap().is_empty()));
        let rels = v["relationships"].as_array().unwrap();
        assert!(
            rels.iter().any(|r| r["type"] == json!("DATAFLOW")),
            "{rels:?}"
        );
        let rel_total: i64 = rels.iter().map(|r| r["count"].as_i64().unwrap()).sum();
        assert_eq!(rel_total, lease.graph.edge_count() as i64);
        let patterns = v["patterns"].as_array().unwrap();
        assert_eq!(patterns.len(), 3);
        assert!(patterns[0]["count"].as_i64() >= patterns[2]["count"].as_i64());
        for p in patterns {
            assert!(p["from"].is_array() && p["type"].is_string() && p["to"].is_array());
        }

        let (status, body) = get(&app, "/api/schema").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let all: J = serde_json::from_str(&body).unwrap();
        assert_eq!(all["graphCount"], 1);
        assert_eq!(all["results"][0]["graphId"], "core");
        assert_eq!(all["results"][0]["data"]["nodes"], v["nodes"]);
        assert_eq!(
            all["results"][0]["data"]["patterns"]
                .as_array()
                .unwrap()
                .len(),
            (DEFAULT_SCHEMA_PATTERN_LIMIT as usize).min(
                all["results"][0]["data"]["patterns"]
                    .as_array()
                    .unwrap()
                    .len()
            )
        );
    }

    /// The C4 warm-up reads idleness from the request stamp every route applies.
    #[tokio::test]
    async fn every_request_resets_the_idle_clock_the_c4_warm_up_waits_on() {
        let (app, state) = metrics_app();
        let ms = std::time::Duration::from_millis;
        // A frozen clock: idleness is exact, however slowly the runner schedules this test.
        state.freeze_clock();
        let start = state.idle_for();
        state.advance_clock(ms(30));
        assert_eq!(
            state.idle_for(),
            start + ms(30),
            "fresh state is idle since start"
        );
        assert_eq!(get(&app, "/no/such/route").await.0, StatusCode::NOT_FOUND);
        assert_eq!(state.idle_for(), ms(0));
        assert!(state.idle_for() < C4_WARM_QUIET);
        state.advance_clock(ms(30));
        assert_eq!(state.idle_for(), ms(30));
        // A request in flight, however long it runs, keeps the server busy.
        state
            .requests_in_flight
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.advance_clock(ms(30));
        assert_eq!(state.idle_for(), std::time::Duration::ZERO);
        state
            .requests_in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(state.idle_for(), ms(60));
        // An empty registry has nothing to warm, and starts no worker.
        assert_eq!(state.warm_c4(), 0);
        assert!(!state.c4_warm.lock().running);
    }

    /// Loads and replacements queue ids for one worker, never a thread each: under
    /// traffic the queue coalesces, and once the server goes quiet the worker drains
    /// it and exits, leasing nothing it did not build.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn warm_up_loads_share_one_worker_that_drains_and_exits() {
        let (_, state) = metrics_app();
        // Keep the server busy while thirty loads and replacements arrive.
        let busy = InFlight::enter(state.clone());
        // Another server may legitimately have its own worker at the same time.
        let (_, other) = metrics_app();
        let other_busy = InFlight::enter(other.clone());
        other.warm_c4_graphs(["independent".into()]);
        for i in 0..30 {
            state.warm_c4_graphs([format!("g{}", i % 3)]);
        }
        {
            let queue = state.c4_warm.lock();
            assert!(queue.running);
            // Thirty loads of three ids leave at most those three queued (the one the
            // worker took can be queued again behind it), never thirty.
            assert!(queue.pending.len() <= 3, "{:?}", queue.pending);
        }
        // Observe this server's actual spawned thread, not every `c4-warm` thread
        // created by concurrently running tests with independent AppStates.
        {
            let workers = state.c4_warm_workers.lock();
            assert_eq!(workers.len(), 1, "one worker serves the entire burst");
            assert!(
                !workers[0].is_finished(),
                "traffic keeps the worker waiting"
            );
        }
        // Traffic stops: the worker finds no such graphs, drains, and exits.
        assert_eq!(other.c4_warm_workers.lock().len(), 1);
        drop(busy);
        drop(other_busy);
        wait_for_warm_workers(&state).await;
        wait_for_warm_workers(&other).await;
        assert!(!state.c4_warm.lock().running);
        assert!(state.c4_warm.lock().pending.is_empty());
        // A later load starts a fresh worker, and that worker also drains and exits.
        state.warm_c4_graphs(["late".to_string()]);
        assert_eq!(state.c4_warm_workers.lock().len(), 2);
        wait_for_warm_workers(&state).await;
        assert!(!state.c4_warm.lock().running);
        assert!(state.c4_warm.lock().pending.is_empty());
        let workers: Vec<_> = state
            .c4_warm_workers
            .lock()
            .drain(..)
            .chain(other.c4_warm_workers.lock().drain(..))
            .collect();
        for worker in workers {
            worker
                .join()
                .expect("warm-up worker exited without panicking");
        }
    }

    async fn wait_for_warm_workers(state: &AppState) {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while state
                .c4_warm_workers
                .lock()
                .iter()
                .any(|worker| !worker.is_finished())
            {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("warm-up workers must drain and exit");
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`): a C4 request whose client gave
    /// up keeps its build permit until the build it started actually ends, so a run of
    /// timeouts cannot start more builds than there are permits.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_abandoned_c4_request_keeps_its_permit_until_the_build_ends() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let registry = Arc::new(GraphRegistry::new(
            dir.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
            LoadMode::Mapped,
        ));
        registry.load("fixture", &dir, None).unwrap();
        let guard = Arc::new(CypherGuard::new(2, 1_000));
        let mut state = AppState::new(registry, guard, "test".into(), false);
        state.c4_builds = Arc::new(tokio::sync::Semaphore::new(1));
        let state = Arc::new(state);
        let lease = state.registry.acquire("fixture").unwrap().unwrap();
        let generation = lease.generation;
        let request = tokio::spawn({
            let state = state.clone();
            async move { state.c4_model(&lease, "all").await.map(|_| ()) }
        });
        let started = std::time::Instant::now();
        while !state.c4.is_building(generation) {
            if state.c4.is_warm(generation) {
                eprintln!("the fixture built before the request could be abandoned; skipping");
                return;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(30));
            tokio::task::yield_now().await;
        }
        assert_eq!(state.c4_builds.available_permits(), 0);
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        // The build is still running on the blocking pool, and so is its permit.
        assert!(state.c4.is_building(generation));
        assert_eq!(state.c4_builds.available_permits(), 0);
        while !state.c4.is_warm(generation) {
            assert!(started.elapsed() < std::time::Duration::from_secs(60));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        while state.c4_builds.available_permits() == 0 {
            assert!(started.elapsed() < std::time::Duration::from_secs(60));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(state.c4_builds.available_permits(), 1);
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`): a burst of cold requests for
    /// one graph elects one builder, and only that builder holds a permit, so the
    /// burst leaves the build budget to every other graph.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_burst_for_one_cold_graph_holds_one_permit() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let registry = Arc::new(GraphRegistry::new(
            dir.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
            LoadMode::Mapped,
        ));
        registry.load("fixture", &dir, None).unwrap();
        let guard = Arc::new(CypherGuard::new(2, 1_000));
        let mut state = AppState::new(registry, guard, "test".into(), false);
        state.c4_builds = Arc::new(tokio::sync::Semaphore::new(8));
        let state = Arc::new(state);
        let lease = state.registry.acquire("fixture").unwrap().unwrap();
        let generation = lease.generation;
        let gate = Arc::new(tokio::sync::Barrier::new(8));
        let requests: Vec<_> = (0..8)
            .map(|_| {
                let (state, lease, gate) = (state.clone(), lease.clone(), gate.clone());
                tokio::spawn(async move {
                    gate.wait().await;
                    state.c4_model(&lease, "all").await.map(|_| ())
                })
            })
            .collect();
        let started = std::time::Instant::now();
        while !state.c4.is_building(generation) {
            if state.c4.is_warm(generation) {
                eprintln!("the fixture built before the burst could be observed; skipping");
                return;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(30));
            tokio::task::yield_now().await;
        }
        // Let every request in the burst reach its claim.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        if state.c4.is_building(generation) {
            assert_eq!(
                state.c4_builds.available_permits(),
                7,
                "same-generation waiters hold no permit"
            );
        }
        for r in requests {
            r.await.unwrap().unwrap();
        }
        assert_eq!(state.c4_builds.available_permits(), 8);
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`): the warm-up's build takes one
    /// of the request permits, so a request arriving mid-warm for another cold graph
    /// waits for it rather than building alongside.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_warm_up_build_counts_against_the_permits() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let registry = Arc::new(GraphRegistry::new(
            dir.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
            LoadMode::Mapped,
        ));
        registry.load("a", &dir, None).unwrap();
        registry.load("b", &dir, None).unwrap();
        let guard = Arc::new(CypherGuard::new(2, 1_000));
        let mut state = AppState::new(registry, guard, "test".into(), false);
        state.c4_builds = Arc::new(tokio::sync::Semaphore::new(1));
        state.c4_warm_quiet = std::time::Duration::ZERO;
        let state = Arc::new(state);
        let a = state.registry.acquire("a").unwrap().unwrap();
        let b = state.registry.acquire("b").unwrap().unwrap();
        state.warm_c4_graphs(["a".to_string()]);
        let started = std::time::Instant::now();
        while !state.c4.is_building(a.generation) {
            if state.c4.is_warm(a.generation) {
                eprintln!("the fixture warmed before it could be observed; skipping");
                return;
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(30));
            tokio::task::yield_now().await;
        }
        assert_eq!(state.c4_builds.available_permits(), 0);
        let request = tokio::spawn({
            let (state, b) = (state.clone(), b.clone());
            async move { state.c4_model(&b, "all").await.map(|_| ()) }
        });
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        if state.c4.is_building(a.generation) {
            assert!(
                !state.c4.is_building(b.generation),
                "b waits for a's permit"
            );
        }
        request.await.unwrap().unwrap();
        while state.c4_warm.lock().running {
            assert!(started.elapsed() < std::time::Duration::from_secs(60));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(state.c4.is_warm(a.generation) && state.c4.is_warm(b.generation));
        assert_eq!(state.c4_builds.available_permits(), 1);
    }

    #[test]
    fn dropped_c4_request_cannot_retain_a_retired_build() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (_app, state, dir) = service_fixture();
            let old = state.registry.acquire("g").unwrap().unwrap();
            let replacement = state.registry.load("g", &dir, None).unwrap();
            state.prune_c4();
            assert_ne!(old.generation, replacement.generation);
            let current = state.registry.acquire("g").unwrap().unwrap();
            state.c4_model(&current, "context").await.unwrap();
            assert!(state.c4.is_warm(replacement.generation));

            let permits = state.c4_builds.available_permits();
            let (held, waiting) = tokio::sync::oneshot::channel();
            let (resume, signal) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                held.send(()).unwrap();
                let _ = signal.recv();
            });
            waiting.await.unwrap();
            // The old request first polls after replacement and the first prune.
            tokio::select! {
                biased;
                _ = state.c4_model(&old, "context") => panic!("pool was occupied"),
                _ = std::future::ready(()) => {}
            }
            assert_eq!(state.c4_builds.available_permits(), permits - 1);
            resume.send(()).unwrap();
            blocker.await.unwrap();
            tokio::task::spawn_blocking(|| {}).await.unwrap();
            assert_eq!(state.c4_builds.available_permits(), permits);
            assert!(state.c4.is_warm(replacement.generation));
            std::fs::remove_dir_all(dir).unwrap();
            assert!(
                !state.c4.is_warm(old.generation),
                "retired inference still cached"
            );
        });
    }

    #[test]
    fn stale_c4_prune_preserves_the_replacement_builder() {
        use crate::c4::cache::Claim;
        use std::sync::Barrier;

        let (_, state, dir) = service_fixture();
        let old = state.registry.acquire("g").unwrap().unwrap();
        state
            .c4
            .inference(old.generation, || crate::c4::Inference::of(&old.graph));
        let snapshot = Barrier::new(2);
        let resume = Barrier::new(2);
        std::thread::scope(|scope| {
            let prune = scope.spawn(|| {
                state.c4.prune(|| {
                    let live = state.registry.catalog_version().into_values().collect();
                    snapshot.wait();
                    resume.wait();
                    live
                })
            });
            snapshot.wait();
            let new = state.registry.load("g", &dir, None).unwrap();
            let first = state.c4.claim(new.generation);
            resume.wait();
            prune.join().unwrap();
            let Claim::Build(ticket) = first else {
                panic!("first caller builds")
            };
            let Claim::Wait(waiter) = state.c4.claim(new.generation) else {
                panic!("second caller must share the replacement build");
            };
            let lease = state.registry.acquire("g").unwrap().unwrap();
            let built = ticket.build(|| crate::c4::Inference::of(&lease.graph));
            assert!(Arc::ptr_eq(&built, &waiter.wait().unwrap()));
            state.prune_c4();
            assert!(!state.c4.is_warm(old.generation));
            assert!(state.c4.is_warm(new.generation));
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`): a request that leased a
    /// generation, then waited while that graph was replaced, answers from its own
    /// snapshot but leaves nothing for the retired generation in the cache.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_on_a_replaced_generation_does_not_repopulate_the_cache() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let registry = Arc::new(GraphRegistry::new(
            dir.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
            LoadMode::Mapped,
        ));
        registry.load("g", &dir, None).unwrap();
        let guard = Arc::new(CypherGuard::new(2, 1_000));
        let mut state = AppState::new(registry, guard, "test".into(), false);
        // No permit yet: the request claims its slot and waits.
        state.c4_builds = Arc::new(tokio::sync::Semaphore::new(0));
        let state = Arc::new(state);
        let old = state.registry.acquire("g").unwrap().unwrap();
        let request = tokio::spawn({
            let (state, old) = (state.clone(), old.clone());
            async move { state.c4_model(&old, "context").await.map(|_| ()) }
        });
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        // Replaced under it, and pruned as the load route prunes.
        let new = state.registry.load("g", &dir, None).unwrap();
        assert_ne!(new.generation, old.generation);
        state.prune_c4();
        state.c4_builds.add_permits(1);
        request.await.unwrap().unwrap();
        assert!(
            !state.c4.is_warm(old.generation),
            "the retired generation is not kept"
        );
        assert_eq!(state.c4_builds.available_permits(), 1);
    }

    /// Against a real graph (`GRAPHITE_INDEX_FIXTURE`): waiters on a build hold no
    /// blocking-pool thread, so a builder that was waiting for its permit still finds
    /// a thread to build on however many requests wait on it.
    #[test]
    fn waiters_leave_the_blocking_pool_to_the_builder() {
        let Some(dir) = std::env::var_os("GRAPHITE_INDEX_FIXTURE") else {
            eprintln!("GRAPHITE_INDEX_FIXTURE unset; skipping");
            return;
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let dir = std::path::PathBuf::from(dir);
            let registry = Arc::new(GraphRegistry::new(
                dir.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
                LoadMode::Mapped,
            ));
            registry.load("g", &dir, None).unwrap();
            let guard = Arc::new(CypherGuard::new(2, 1_000));
            let mut state = AppState::new(registry, guard, "test".into(), false);
            state.c4_builds = Arc::new(tokio::sync::Semaphore::new(1));
            let state = Arc::new(state);
            let lease = state.registry.acquire("g").unwrap().unwrap();
            // Hold the only permit, so the elected builder waits for it while the
            // waiters queue up behind the slot.
            let held = state.c4_builds.clone().acquire_owned().await.unwrap();
            let requests: Vec<_> = (0..4)
                .map(|_| {
                    let (state, lease) = (state.clone(), lease.clone());
                    tokio::spawn(async move { state.c4_model(&lease, "all").await.map(|_| ()) })
                })
                .collect();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            drop(held);
            for r in requests {
                tokio::time::timeout(std::time::Duration::from_secs(30), r)
                    .await
                    .expect("the builder was starved by its own waiters")
                    .unwrap()
                    .unwrap();
            }
            assert!(state.c4.is_warm(lease.generation));
        });
    }

    /// A request whose future is dropped before it answers, as when the client times
    /// out and goes away, releases its in-flight count like one that finished.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_request_releases_its_in_flight_count() {
        use tower::ServiceExt;
        let (_, state) = metrics_app();
        let app = Router::new()
            .route(
                "/pending",
                axum::routing::get(|| async {
                    std::future::pending::<()>().await;
                    StatusCode::OK
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                note_request,
            ));
        let pending = tokio::spawn(
            app.oneshot(
                axum::http::Request::builder()
                    .uri("/pending")
                    .body(Body::empty())
                    .unwrap(),
            ),
        );
        let started = std::time::Instant::now();
        while state
            .requests_in_flight
            .load(std::sync::atomic::Ordering::Relaxed)
            == 0
        {
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(state.idle_for(), std::time::Duration::ZERO);
        pending.abort();
        assert!(pending.await.unwrap_err().is_cancelled());
        assert_eq!(
            state
                .requests_in_flight
                .load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        // Completion was stamped on the way out, so the idle clock restarts here.
        assert!(state.idle_for() < C4_WARM_QUIET);
    }

    /// `/metrics` carries the process, HTTP and graph families next to the Cypher ones,
    /// and the HTTP histogram is keyed by route template, unmatched paths included.
    #[tokio::test]
    async fn metrics_expose_runtime_http_and_graph_families() {
        let (app, state) = metrics_app();
        assert_eq!(get(&app, "/api/graphs").await.0, StatusCode::OK);
        assert_eq!(get(&app, "/api/graphs/nope").await.0, StatusCode::NOT_FOUND);
        assert_eq!(get(&app, "/no/such/route").await.0, StatusCode::NOT_FOUND);
        let (status, body) = get(&app, "/metrics").await;
        assert_eq!(status, StatusCode::OK);
        for family in [
            "# TYPE graphite_cypher_query_duration_seconds histogram",
            "# TYPE process_uptime_seconds gauge",
            "# TYPE system_cpu_count gauge",
            "# TYPE graphite_graphs_loaded gauge",
            "graphite_graphs_loaded 0.0",
            "graphite_graph_nodes 0.0",
            "graphite_graph_mapped_bytes 0.0",
            "# HELP graphite_graph_mapped_bytes Logical bytes of retained mapped graph entry ranges, not unique mappings or resident memory",
            "# TYPE http_server_requests_active gauge",
            // The scrape itself is in flight while it is answered.
            "http_server_requests_active 1.0",
            "# TYPE http_server_requests_seconds histogram",
            "# TYPE http_server_requests_seconds_max gauge",
        ] {
            assert!(body.contains(family), "missing {family:?} in:\n{body}");
        }
        #[cfg(target_os = "linux")]
        for family in [
            "# TYPE process_cpu_seconds_total gauge",
            "# TYPE process_resident_memory_bytes gauge",
            "# TYPE process_open_fds gauge",
            "# TYPE process_threads gauge",
        ] {
            assert!(body.contains(family), "missing {family:?} in:\n{body}");
        }
        // The route template, never the path that was requested.
        assert!(body.contains(
            "http_server_requests_seconds_count{method=\"GET\",outcome=\"SUCCESS\",status=\"200\",uri=\"/api/graphs\"} 1"
        ), "{body}");
        assert!(body.contains(
            "http_server_requests_seconds_count{method=\"GET\",outcome=\"CLIENT_ERROR\",status=\"404\",uri=\"/api/graphs/{graphId}\"} 1"
        ), "{body}");
        assert!(body.contains(
            "http_server_requests_seconds_count{method=\"GET\",outcome=\"CLIENT_ERROR\",status=\"404\",uri=\"NOT_FOUND\"} 1"
        ), "{body}");
        assert!(!body.contains("/api/graphs/nope"), "{body}");
        assert!(body.contains(
            "http_server_requests_seconds_bucket{method=\"GET\",outcome=\"SUCCESS\",status=\"200\",uri=\"/api/graphs\",le=\"+Inf\"} 1"
        ), "{body}");
        // The scrape itself is recorded once it has been answered.
        let (_, again) = get(&app, "/metrics").await;
        assert!(again.contains(
            "http_server_requests_seconds_count{method=\"GET\",outcome=\"SUCCESS\",status=\"200\",uri=\"/metrics\"} 1"
        ), "{again}");
        assert_eq!(state.http_metrics.snapshot().len(), 4);
        std::fs::remove_dir_all(state.registry.data_dir()).ok();
    }

    /// Without `--metrics` nothing is recorded and `/metrics` does not exist.
    #[tokio::test]
    async fn metrics_off_records_nothing() {
        let dir = std::env::temp_dir().join(format!("graphite-metrics-off-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let registry = Arc::new(GraphRegistry::new(dir.clone(), LoadMode::Mapped));
        let guard = Arc::new(CypherGuard::new(2, 1_000));
        let state = Arc::new(AppState::new(registry, guard, "test".into(), false));
        let app = instrumented(router(state.clone()), state.clone());
        assert_eq!(get(&app, "/api/graphs").await.0, StatusCode::OK);
        assert_eq!(get(&app, "/metrics").await.0, StatusCode::NOT_FOUND);
        assert!(state.http_metrics.snapshot().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn accept_header_beats_the_format_parameter() {
        assert_eq!(
            resolve_c4_format(Some("text/vnd.mermaid"), Some("json")),
            "mermaid"
        );
        assert_eq!(resolve_c4_format(Some("*/*"), Some("dsl")), "dsl");
        assert_eq!(resolve_c4_format(None, None), "json");
        assert_eq!(resolve_c4_format(Some("text/html"), None), "json");
        assert_eq!(
            resolve_c4_format(Some("application/json;q=0.9"), Some("dsl")),
            "json"
        );
    }

    #[test]
    fn truthy_matches_kotlin_parse_boolean() {
        for v in ["true", "TRUE", " 1 ", "yes", "on"] {
            assert!(truthy(v), "{v}");
        }
        for v in ["false", "0", "no", "", "maybe"] {
            assert!(!truthy(v), "{v}");
        }
    }

    #[tokio::test]
    async fn cypher_row_limits_reject_malformed_parameters_before_execution() {
        use tower::ServiceExt;
        let (app, state, dir) = service_fixture();
        let query = "UNWIND%20%5B1,2,3%5D%20AS%20x%20RETURN%20x";
        let before = state.guard.metrics.snapshot();
        for route in ["/api/cypher", "/api/graphs/g/cypher", "/api/cypher/graphs"] {
            for value in ["1.5", "-1", "5001", "bad", ""] {
                let uri = format!("{route}?query={query}&allGraphs=true&limit={value}");
                let (status, body) = get_json(&app, &uri).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
                assert!(body["error"].as_str().unwrap().contains("limit"));
            }
        }
        let fanout = format!("/api/cypher/graphs?query={query}&allGraphs=true&mode=fanout");
        let (status, body) = get_json(&app, &format!("{fanout}&perGraphLimit=1.5")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("perGraphLimit"));
        for key in ["limit", "perGraphLimit"] {
            for value in [json!(1.5), json!(false), json!(5001)] {
                let request = axum::http::Request::post(&fanout)
                    .body(Body::from(json!({(key):value}).to_string()))
                    .unwrap();
                let response = app.clone().oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            }
        }
        for key in ["limit", "perGraphLimit"] {
            for value in [
                "1.99999999999999999",
                "1.00000000000000001",
                "5000.0000000000001",
                "-1e-400",
                "1e-400",
                "1e400",
            ] {
                let request = axum::http::Request::post(&fanout)
                    .body(Body::from(format!(r#"{{"{key}":{value}}}"#)))
                    .unwrap();
                let response = app.clone().oneshot(request).await.unwrap();
                assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{key}={value}");
            }
            for sibling in ["offset", "timeoutMs", "note"] {
                let request = axum::http::Request::post(&fanout)
                    .body(Body::from(format!(r#"{{"{key}":1.5,"{sibling}":1e400}}"#)))
                    .unwrap();
                let response = app.clone().oneshot(request).await.unwrap();
                assert_eq!(
                    response.status(),
                    StatusCode::BAD_REQUEST,
                    "{key} + {sibling}"
                );
            }
        }
        assert_eq!(state.guard.metrics.snapshot(), before);
        for (params, rows) in [
            ("", 3),
            ("&limit=0", 0),
            ("&limit=1", 1),
            ("&perGraphLimit=2", 2),
        ] {
            let (status, body) = get_json(&app, &format!("{fanout}{params}")).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["rowCount"], rows);
            let expected: Vec<_> = (1..=rows).map(|x| json!({"graphId":"g","x":x})).collect();
            assert_eq!(body["rows"], json!(expected));
        }
        for key in ["limit", "perGraphLimit"] {
            let request = axum::http::Request::post(format!("{fanout}&{key}=3"))
                .body(Body::from(json!({(key):2.0}).to_string()))
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 65536)
                .await
                .unwrap();
            assert_eq!(serde_json::from_slice::<J>(&bytes).unwrap()["rowCount"], 2);
        }
        assert_ne!(state.guard.metrics.snapshot(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn per_graph_limit_rounds_up() {
        assert_eq!(default_per_graph_limit(21, 1000), 48);
        assert_eq!(default_per_graph_limit(4, 1000), 250);
        assert_eq!(default_per_graph_limit(0, 1000), 1000);
    }

    #[test]
    fn query_is_read_from_body_then_query_string() {
        let mut q = Params::new();
        q.insert("query".into(), "RETURN 2".into());
        let read = |body: &str, q: &Params| read_query(&BodyFields::parse(body).unwrap(), q);
        assert_eq!(read(r#"{"query":"RETURN 1"}"#, &q).unwrap(), "RETURN 1");
        assert_eq!(read("", &q).unwrap(), "RETURN 2");
        assert_eq!(read("not json", &q).unwrap(), "RETURN 2");
        assert!(read("", &Params::new()).is_none());
    }

    /// The body is parsed once and every reader takes its field from that parse. A body
    /// with no fields (blank, not JSON, JSON that is not an object) leaves each of them to
    /// the query string, as each did when it parsed the body for itself.
    #[test]
    fn every_reader_takes_its_field_from_the_one_parse_or_from_the_query_string() {
        let q = Params::from([
            ("query".into(), "RETURN 2".into()),
            ("timeoutMs".into(), "40".into()),
            ("offset".into(), "7".into()),
            ("dialect".into(), "opencypher-m23".into()),
        ]);
        let body = BodyFields::parse(
            r#"{"query":"RETURN 1","timeoutMs":25,"offset":"3","dialect":"graphite"}"#,
        )
        .unwrap();
        assert_eq!(read_query(&body, &q).unwrap(), "RETURN 1");
        assert_eq!(read_timeout(&body, &q).ok().unwrap(), Some(25));
        assert_eq!(read_offset(&body, &q).ok().unwrap(), 3);
        assert_eq!(read_dialect(&body, &q).unwrap(), CypherDialect::Graphite);
        for fieldless in ["", "   ", "not json", "[1]", "\"text\"", "null", "{}"] {
            let body = BodyFields::parse(fieldless).unwrap();
            assert_eq!(read_query(&body, &q).unwrap(), "RETURN 2", "{fieldless:?}");
            assert_eq!(read_timeout(&body, &q).ok().unwrap(), Some(40));
            assert_eq!(read_offset(&body, &q).ok().unwrap(), 7);
            assert_eq!(
                read_dialect(&body, &q).unwrap(),
                CypherDialect::OpenCypherM23
            );
        }
        // A null field is an absent one for the two that say so; a field of another type is refused.
        let nulls = BodyFields::parse(r#"{"timeoutMs":null,"offset":null}"#).unwrap();
        assert_eq!(read_timeout(&nulls, &q).ok().unwrap(), Some(40));
        assert_eq!(read_offset(&nulls, &q).ok().unwrap(), 7);
        let wrong =
            BodyFields::parse(r#"{"timeoutMs":[1],"offset":{},"dialect":1,"query":2}"#).unwrap();
        assert!(read_timeout(&wrong, &q).is_err());
        assert!(read_offset(&wrong, &q).is_err());
        assert!(read_dialect(&wrong, &q).is_err());
        assert_eq!(read_query(&wrong, &q).unwrap(), "RETURN 2");
        assert_eq!(
            read_timeout(&BodyFields::none(), &q).ok().unwrap(),
            Some(40)
        );
    }

    #[test]
    fn timeout_must_be_a_positive_integer() {
        let q = Params::new();
        let read = |body: &str| read_timeout(&BodyFields::parse(body).unwrap(), &q).ok();
        assert_eq!(read(""), Some(None));
        assert_eq!(read(r#"{"timeoutMs":25}"#), Some(Some(25)));
        assert_eq!(read(r#"{"timeoutMs":0}"#), None);
        assert_eq!(read(r#"{"timeoutMs":"x"}"#), None);
        assert_eq!(read(r#"{"timeoutMs":true}"#), None);
    }

    #[test]
    fn split_ids_trims_and_drops_blanks() {
        assert_eq!(split_ids("a, b ,,c"), vec!["a", "b", "c"]);
    }
}
